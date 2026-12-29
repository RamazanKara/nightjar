//! The refresh range of the window's display on macOS. `NSScreen` reports, since macOS 12, the
//! shortest and the longest interval between two refreshes; on a fixed-refresh screen the two are
//! equal, on ProMotion and Adaptive-Sync displays they differ. SDL's display mode can report 0 Hz
//! for ProMotion, so it is no measure of this.
//!
//! Ported from Nonary's moonlight-qt (GPL-3.0, commit 19758e5e6), app/streaming/
//! macdisplaytiming.{h,mm}: what is read from the screen and the tests for a valid and for a
//! variable range.
//!
//! And the display's own resolution, which SDL's mode cannot give: SDL reports a mode in points
//! with its backing scale, and a scaled mode's backing store is larger than the panel ("looks like
//! 2560x1440" draws 5120x2880 for a 3840x2160 panel and scales it down). It is found as moonlight-qt
//! finds it (moonlight-stream/moonlight-qt, GPL-3.0, Cameron Gutman and contributors, commit
//! 67dbfddb2, app/streaming/streamutils.cpp `StreamUtils::getNativeDesktopMode`): CoreGraphics'
//! modes of the display, without the duplicate low-resolution ones, and the one IOKit flags native.
//!
//! And the rows beside a MacBook's camera notch, from `NSScreen`'s safe area: a fullscreen Space
//! stops below them, so Native leaves them out while Nightjar runs with Own Space.

/// IOKit's `kDisplayModeNativeFlag` (IOGraphicsTypes.h): the mode at the display's own resolution.
pub const NATIVE_FLAG: u32 = 0x0200_0000;

/// A mode CoreGraphics lists for a display: its size in pixels and its IOKit flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub io_flags: u32,
}

/// The display's own resolution in pixels: the largest mode flagged native. None when no mode is,
/// and the caller keeps SDL's size.
pub fn native_pixels(modes: &[Mode]) -> Option<(u32, u32)> {
    modes
        .iter()
        .filter(|mode| mode.io_flags & NATIVE_FLAG != 0 && mode.pixel_width > 0 && mode.pixel_height > 0)
        .map(|mode| (mode.pixel_width, mode.pixel_height))
        .max_by_key(|&(width, height)| u64::from(width) * u64::from(height))
}

/// The rows of a panel `height_pixels` tall that sit beside a camera notch: `top_points` of the
/// screen's `height_points`, both in points as `NSScreen`'s safe area and SDL's display bounds give
/// them, so a scaled desktop mode gives the panel's own rows. 0 without a notch or a usable size.
pub fn notch_rows(top_points: f64, height_points: f64, height_pixels: u32) -> u32 {
    if !(top_points.is_finite() && height_points.is_finite() && top_points > 0.0 && height_points > top_points) {
        return 0;
    }
    (top_points / height_points * f64::from(height_pixels)).round() as u32
}

/// Maximum height in panel pixels of a MacBook's notch + menu-bar strip excluded by a fullscreen
/// Space (64 px on MacBook Air, 74 px on 14-inch and 16-inch MacBook Pro).
const MAX_NOTCH_MODE_CUT: u32 = 128;

/// The rows excluded from a notched built-in display in a macOS fullscreen Space ("Own Space").
///
/// `NSScreen.safeAreaInsets().top` (`safe_rows`) measures only the physical camera cutout (64 px on
/// 14-inch and 16-inch MacBook Pro), while macOS sizes a fullscreen Space to the 16:10 below-notch
/// mode listed by CoreGraphics (74 px excluded: `3024x1890` on 14-inch, `3456x2160` on 16-inch).
/// Only runs when `safe_rows > 0` so non-notched external monitors with alternate aspect modes
/// (such as `1920x1200` + `1920x1080`) are never affected; falls back to `safe_rows` if no matching
/// below-notch mode is listed.
pub fn notch_rows_for_modes(modes: &[Mode], native: (u32, u32), safe_rows: u32) -> u32 {
    let (width, height) = native;
    if safe_rows == 0 || width == 0 || height <= safe_rows {
        return 0;
    }
    let min_cut = safe_rows.saturating_sub(4).max(1);
    modes
        .iter()
        .filter(|mode| mode.pixel_width == width && mode.pixel_height < height)
        .map(|mode| height - mode.pixel_height)
        .filter(|&cut| cut >= min_cut && cut <= MAX_NOTCH_MODE_CUT)
        .min()
        .unwrap_or(safe_rows)
}

/// The top of the screen SDL's Cocoa window is on that sits beside a camera notch, in points:
/// `NSScreen`'s top safe-area inset (macOS 12, below Nightjar's 13), 0 on a screen without a
/// notch. None for a window with no screen.
///
/// # Safety
/// `cocoa_window` is null or SDL's live `NSWindow`, and this is the main thread, where the window
/// and its screen live.
#[cfg(target_os = "macos")]
pub unsafe fn notch_points(cocoa_window: *mut std::ffi::c_void) -> Option<f64> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    let window = cocoa_window.cast::<AnyObject>();
    if window.is_null() { return None; }
    // SAFETY: Caller guarantees `cocoa_window` is a live `NSWindow` on the main thread.
    unsafe {
        let screen: *mut objc2_app_kit::NSScreen = msg_send![window, screen];
        Some(screen.as_ref()?.safeAreaInsets().top)
    }
}

#[cfg(target_os = "macos")]
mod cg {
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        pub fn CGGetDisplaysWithPoint(point: CGPoint, max_displays: u32, displays: *mut u32, matching: *mut u32) -> i32;
        pub fn CGDisplayCopyAllDisplayModes(display: u32, options: *const c_void) -> *const c_void;
        pub fn CGDisplayModeGetIOFlags(mode: *const c_void) -> u32;
        pub fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
        pub fn CGDisplayModeGetPixelHeight(mode: *const c_void) -> usize;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub fn CFArrayGetCount(array: *const c_void) -> isize;
        pub fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        pub fn CFRelease(object: *const c_void);
    }
}

/// CoreGraphics' display holding the global point `(x, y)`, in points as SDL's display bounds give
/// them on macOS (`CGDisplayBounds`). None when no display is there.
#[cfg(target_os = "macos")]
pub fn display_at(x: f64, y: f64) -> Option<u32> {
    let (mut display, mut count) = (0u32, 0u32);
    // SAFETY: a CoreGraphics query with valid out-pointers.
    let error = unsafe { cg::CGGetDisplaysWithPoint(cg::CGPoint { x, y }, 1, &mut display, &mut count) };
    (error == 0 && count > 0).then_some(display)
}

/// The modes CoreGraphics lists for the display at `(x, y)` ([`display_at`]). Empty when no display
/// is there.
#[cfg(target_os = "macos")]
pub fn modes_at(x: f64, y: f64) -> Vec<Mode> {
    let Some(display) = display_at(x, y) else {
        return Vec::new();
    };
    // SAFETY: CoreGraphics queries; the mode list is copied for this call, its modes are read while
    // it lives, and it is released once.
    unsafe {
        let list = cg::CGDisplayCopyAllDisplayModes(display, std::ptr::null());
        if list.is_null() {
            return Vec::new();
        }
        let modes = (0..cg::CFArrayGetCount(list).max(0))
            .map(|index| cg::CFArrayGetValueAtIndex(list, index))
            .filter(|mode| !mode.is_null())
            .map(|mode| Mode {
                pixel_width: u32::try_from(cg::CGDisplayModeGetPixelWidth(mode)).unwrap_or(0),
                pixel_height: u32::try_from(cg::CGDisplayModeGetPixelHeight(mode)).unwrap_or(0),
                io_flags: cg::CGDisplayModeGetIOFlags(mode),
            })
            .collect();
        cg::CFRelease(list);
        modes
    }
}

/// Classification of a macOS display's refresh behavior from `NSScreen` timing properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshKind {
    /// Fixed refresh rate (`minimum_refresh_interval == maximum_refresh_interval`).
    Fixed,
    /// Discrete variable refresh steps (Apple ProMotion: `display_update_granularity > 0`).
    ProMotionStepped,
    /// Continuous variable refresh (Adaptive-Sync / FreeSync / HDMI VRR: `display_update_granularity == 0`).
    ContinuousAdaptiveSync,
}

impl RefreshKind {
    /// Concise diagnostic label for logs and telemetry.
    pub fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::ProMotionStepped => "ProMotion (stepped)",
            Self::ContinuousAdaptiveSync => "Adaptive-Sync (continuous)",
        }
    }
}

/// What `NSScreen` says about a display's refreshes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayTiming {
    pub maximum_frames_per_second: i64,
    /// The shortest interval between two refreshes (s).
    pub minimum_refresh_interval: f64,
    /// The longest interval between two refreshes (s).
    pub maximum_refresh_interval: f64,
    pub display_update_granularity: f64,
}

impl DisplayTiming {
    /// Upstream `hasValidTiming`.
    pub fn valid(&self) -> bool {
        self.maximum_frames_per_second > 0
            && self.minimum_refresh_interval.is_finite() && self.minimum_refresh_interval > 0.0
            && self.maximum_refresh_interval.is_finite() && self.maximum_refresh_interval >= self.minimum_refresh_interval
            && self.display_update_granularity.is_finite() && self.display_update_granularity >= 0.0
    }

    /// Upstream `supportsVariableRefresh`: continuous Adaptive-Sync and discrete ProMotion ranges
    /// both qualify; a fixed-refresh screen reports equal intervals.
    pub fn variable_refresh(&self) -> bool {
        self.valid() && self.maximum_refresh_interval - self.minimum_refresh_interval > 0.000_001
    }

    /// Whether the display can refresh at any moment of its range (Adaptive-Sync), not at fixed steps
    /// of it as ProMotion does: Apple's `displayUpdateGranularity` is 0 then.
    pub fn any_moment(&self) -> bool {
        self.variable_refresh() && self.display_update_granularity == 0.0
    }

    /// Classifies a valid timing into fixed refresh, stepped ProMotion, or continuous Adaptive-Sync.
    pub fn refresh_kind(&self) -> Option<RefreshKind> {
        if !self.valid() {
            return None;
        }
        if !self.variable_refresh() {
            Some(RefreshKind::Fixed)
        } else if self.any_moment() {
            Some(RefreshKind::ContinuousAdaptiveSync)
        } else {
            Some(RefreshKind::ProMotionStepped)
        }
    }

    /// The slowest and the fastest refresh rate (Hz), of a valid timing.
    pub fn range_hz(&self) -> (f64, f64) {
        (1.0 / self.maximum_refresh_interval, 1.0 / self.minimum_refresh_interval)
    }

    /// Concise refresh-mode summary for logs.
    pub fn describe(&self) -> Option<String> {
        let kind = self.refresh_kind()?;
        let (slowest, fastest) = self.range_hz();
        Some(match kind {
            RefreshKind::Fixed => format!("{} {fastest:.0} Hz", kind.label()),
            RefreshKind::ContinuousAdaptiveSync => {
                format!("{} {slowest:.0} to {fastest:.0} Hz", kind.label())
            }
            RefreshKind::ProMotionStepped => format!(
                "{} {slowest:.0} to {fastest:.0} Hz ({:.2} ms steps)",
                kind.label(),
                self.display_update_granularity * 1000.0
            ),
        })
    }
}

/// Extended Dynamic Range headroom reported by `NSScreen` on macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdrHeadroom {
    /// Current EDR headroom (`maximumExtendedDynamicRangeColorComponentValue`, >= 1.0).
    pub current: f64,
    /// Maximum potential EDR headroom (`maximumPotentialExtendedDynamicRangeColorComponentValue`, macOS 12+).
    pub potential: f64,
    /// Reference mode EDR headroom (`maximumReferenceExtendedDynamicRangeColorComponentValue`, 0.0 outside reference modes).
    pub reference: f64,
}

impl EdrHeadroom {
    /// Epsilon above SDR white (1.0) required to consider EDR headroom active.
    const ACTIVE_EPSILON: f64 = 1.001;

    /// Whether the EDR values are finite and within valid macOS ranges.
    pub fn valid(&self) -> bool {
        self.current.is_finite()
            && self.current >= 1.0
            && self.potential.is_finite()
            && self.potential >= 1.0
            && self.reference.is_finite()
            && self.reference >= 0.0
    }

    /// Effective potential headroom (never less than `current` on valid snapshots).
    pub fn effective_potential(&self) -> f64 {
        self.potential.max(self.current)
    }

    /// Whether the screen currently offers headroom above SDR white (`1.0`).
    pub fn hdr_active(&self) -> bool {
        self.valid() && self.current > Self::ACTIVE_EPSILON
    }

    /// Whether the screen can display HDR/EDR now or at lower ambient/brightness settings.
    pub fn hdr_capable(&self) -> bool {
        self.valid() && self.effective_potential() > Self::ACTIVE_EPSILON
    }

    /// Concise EDR headroom summary for logs and diagnostics.
    pub fn describe(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let potential = self.effective_potential();
        let mut text = if self.hdr_capable() {
            format!("EDR {:.2}x (potential {:.2}x)", self.current, potential)
        } else {
            format!("EDR {:.2}x (SDR)", self.current)
        };
        if self.reference > Self::ACTIVE_EPSILON {
            text.push_str(&format!(", ref {:.2}x", self.reference));
        }
        Some(text)
    }
}

/// Unified macOS display telemetry snapshot for startup and hotplug/reconfiguration logs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayTelemetry {
    pub timing: Option<DisplayTiming>,
    pub edr: Option<EdrHeadroom>,
    pub notch_rows: u32,
    pub real_vrr_offered: bool,
}

impl DisplayTelemetry {
    /// Concise one-line diagnostic summary covering refresh classification, Real VRR, EDR headroom,
    /// and notch rows when present.
    pub fn summary(&self) -> String {
        let timing = self
            .timing
            .and_then(|t| t.describe())
            .unwrap_or_else(|| "no refresh range".to_owned());
        let edr = self
            .edr
            .and_then(|e| e.describe())
            .unwrap_or_else(|| "EDR unavailable".to_owned());
        let vrr = if self.real_vrr_offered {
            "Real VRR on offer"
        } else {
            "Real VRR off"
        };
        if self.notch_rows > 0 {
            format!("{timing}, {vrr}, {edr}, notch {} px", self.notch_rows)
        } else {
            format!("{timing}, {vrr}, {edr}")
        }
    }
}

/// Deduplicates macOS display telemetry logs across repeated reconfiguration events while reporting
/// genuine display switches, refresh mode transitions, notch changes, and meaningful EDR shifts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayTelemetryTracker {
    last: Option<TelemetryKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TelemetryKey {
    refresh_kind: Option<RefreshKind>,
    min_hz_tenths: u32,
    max_hz_tenths: u32,
    granularity_us: u32,
    edr_current_hundredths: Option<u32>,
    edr_potential_hundredths: Option<u32>,
    edr_reference_hundredths: Option<u32>,
    notch_rows: u32,
    real_vrr_offered: bool,
}

impl TelemetryKey {
    fn from_telemetry(t: DisplayTelemetry) -> Self {
        let timing = t.timing.filter(DisplayTiming::valid);
        let (min_hz_tenths, max_hz_tenths, granularity_us) = match timing {
            Some(timing) => {
                let (slowest, fastest) = timing.range_hz();
                (
                    (slowest * 10.0).round().clamp(0.0, f64::from(u32::MAX)) as u32,
                    (fastest * 10.0).round().clamp(0.0, f64::from(u32::MAX)) as u32,
                    (timing.display_update_granularity * 1_000_000.0)
                        .round()
                        .clamp(0.0, f64::from(u32::MAX)) as u32,
                )
            }
            None => (0, 0, 0),
        };
        let edr = t.edr.filter(EdrHeadroom::valid);
        let quant = |v: f64| (v * 100.0).round().clamp(0.0, f64::from(u32::MAX)) as u32;
        Self {
            refresh_kind: timing.and_then(|t| t.refresh_kind()),
            min_hz_tenths,
            max_hz_tenths,
            granularity_us,
            edr_current_hundredths: edr.map(|e| quant(e.current)),
            edr_potential_hundredths: edr.map(|e| quant(e.effective_potential())),
            edr_reference_hundredths: edr
                .filter(|e| e.reference > EdrHeadroom::ACTIVE_EPSILON)
                .map(|e| quant(e.reference)),
            notch_rows: t.notch_rows,
            real_vrr_offered: t.real_vrr_offered,
        }
    }
}

impl DisplayTelemetryTracker {
    /// Creates an empty tracker with no logged telemetry yet.
    pub const fn new() -> Self {
        Self { last: None }
    }

    /// Records `next` and returns `true` when the quantized display telemetry changed.
    pub fn update(&mut self, next: DisplayTelemetry) -> bool {
        let key = TelemetryKey::from_telemetry(next);
        if self.last == Some(key) {
            return false;
        }
        self.last = Some(key);
        true
    }
}

/// Invalidatable cache for macOS native panel resolution and camera-notch rows.
///
/// Display reconfiguration, clamshell open/close, mirroring toggles, and external-monitor hotplug
/// can reuse CoreGraphics display IDs or alter a display's mode list and safe-area insets. Calling
/// [`Self::invalidate`] on display reconfiguration ensures stale metrics are never reused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayMetricsCache {
    generation: u64,
    panel: Option<(u32, Option<(u32, u32)>)>,
    notch: Option<(u32, u32, u32, u32)>,
}

impl DisplayMetricsCache {
    pub const fn new() -> Self {
        Self {
            generation: 0,
            panel: None,
            notch: None,
        }
    }

    /// Drops all cached panel and notch metrics and advances the cache generation.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.panel = None;
        self.notch = None;
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn panel_pixels(&self, display_id: u32) -> Option<Option<(u32, u32)>> {
        self.panel
            .and_then(|(known, pixels)| (known == display_id).then_some(pixels))
    }

    pub fn set_panel_pixels(&mut self, display_id: u32, pixels: Option<(u32, u32)>) {
        self.panel = Some((display_id, pixels));
    }

    pub fn notch_rows(&self, display_id: u32, width: u32, height: u32) -> Option<u32> {
        self.notch.and_then(|(known, known_w, known_h, rows)| {
            (known == display_id && known_w == width && known_h == height).then_some(rows)
        })
    }

    pub fn set_notch_rows(&mut self, display_id: u32, width: u32, height: u32, rows: u32) {
        self.notch = Some((display_id, width, height, rows));
    }
}

/// Whether a stream may use Real VRR on this display. `switch` is `NIGHTJAR_MAC_VRR`: off, or on for
/// ProMotion too, whose steps make an even stream uneven.
pub fn real_vrr(timing: Option<DisplayTiming>, switch: Option<bool>) -> bool {
    timing.is_some_and(|timing| match switch {
        Some(false) => false,
        Some(true) => timing.variable_refresh(),
        None => timing.any_moment(),
    })
}

/// One `CADisplayLink` vblank latch sample in `CACurrentMediaTime()` seconds, bridged to
/// `stream::phase::Phase` for macOS and iOS phase lock reports (#116).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayLatch {
    pub timestamp_secs: f64,
    pub target_timestamp_secs: f64,
    /// Interval at the display's maximum rate. ProMotion may currently run slower.
    pub duration_secs: f64,
}

impl DisplayLatch {
    /// Whether the latch carries finite, non-zero refresh timing.
    pub fn valid(&self) -> bool {
        self.timestamp_secs.is_finite()
            && self.target_timestamp_secs.is_finite()
            && self.duration_secs.is_finite()
            && self.timestamp_secs > 0.0
            && self.target_timestamp_secs >= self.timestamp_secs
            && self.duration_secs > 0.001
            && self.duration_secs <= 0.1
    }

    /// Converts this `CADisplayLink` latch to `(latch_us, period_ns)` on the session clock
    /// (`now_session_us`), rejecting stale samples older than 100 ms.
    pub fn to_phase_timing(
        self,
        now_media_secs: f64,
        now_session_us: u64,
    ) -> Option<(i64, i64)> {
        if !self.valid() || !now_media_secs.is_finite() {
            return None;
        }
        let age_secs = now_media_secs - self.timestamp_secs;
        if !age_secs.is_finite() || age_secs.abs() > 0.1 {
            return None;
        }
        let latch_us = now_session_us as i64 - (age_secs * 1_000_000.0).round() as i64;
        // CADisplayLink's target and last display time give the current interval.
        // SlackWindow starts over on a one-nanosecond change, so keep the precise
        // nominal multiple when only timestamp rounding separates the two.
        let actual = if self.target_timestamp_secs == self.timestamp_secs {
            self.duration_secs
        } else {
            self.target_timestamp_secs - self.timestamp_secs
        };
        if actual <= 0.001 || actual > 0.1 {
            return None;
        }
        let multiple = (actual / self.duration_secs).round() * self.duration_secs;
        let period_ns = if (actual - multiple).abs() <= 1e-6 {
            (multiple * 1e9).round() as i64
        } else {
            // Fractional rates (e.g. 80 Hz on a 120 Hz panel).
            (actual * 1e6).round() as i64 * 1000
        };
        Some((latch_us, period_ns))
    }
}

/// Tracks the window's active macOS display timing across screen switches and mode changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayTracker {
    current: Option<DisplayTiming>,
}

impl DisplayTracker {
    /// Updates the tracked timing; returns `true` when the display refresh profile changed.
    pub fn update(&mut self, next: Option<DisplayTiming>) -> bool {
        let next = next.filter(DisplayTiming::valid);
        if self.current == next {
            return false;
        }
        self.current = next;
        true
    }

    /// The last valid timing observed for the stream window.
    pub fn current(&self) -> Option<DisplayTiming> {
        self.current
    }
}

/// The timing of the screen SDL's Cocoa window is on. `None` before macOS 12, for a window with no
/// screen and for a timing that is not valid.
///
/// # Safety
/// `cocoa_window` is null or SDL's live `NSWindow`, and this is the main thread, where the window
/// and its screen live.
#[cfg(target_os = "macos")]
pub unsafe fn of_window(cocoa_window: *mut std::ffi::c_void) -> Option<DisplayTiming> {
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    let window = cocoa_window.cast::<AnyObject>();
    if window.is_null() { return None; }
    // SAFETY: Caller guarantees `cocoa_window` is a live `NSWindow` on the main thread.
    let timing = unsafe {
        let screen: *mut AnyObject = msg_send![window, screen];
        if screen.is_null() { return None; }
        // The four properties came with macOS 12.
        let known: bool = msg_send![screen, respondsToSelector: sel!(minimumRefreshInterval)];
        if !known { return None; }
        let maximum_frames_per_second: isize = msg_send![screen, maximumFramesPerSecond];
        DisplayTiming {
            maximum_frames_per_second: maximum_frames_per_second as i64,
            minimum_refresh_interval: msg_send![screen, minimumRefreshInterval],
            maximum_refresh_interval: msg_send![screen, maximumRefreshInterval],
            display_update_granularity: msg_send![screen, displayUpdateGranularity],
        }
    };
    timing.valid().then_some(timing)
}

/// Extended Dynamic Range headroom of the screen SDL's Cocoa window is on. `None` when the window
/// has no screen or reports no valid EDR values.
///
/// # Safety
/// `cocoa_window` is null or SDL's live `NSWindow`, and this is the main thread, where the window
/// and its screen live.
#[cfg(target_os = "macos")]
pub unsafe fn edr_of_window(cocoa_window: *mut std::ffi::c_void) -> Option<EdrHeadroom> {
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, sel};
    let window = cocoa_window.cast::<AnyObject>();
    if window.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `cocoa_window` is a live `NSWindow` on the main thread.
    let edr = unsafe {
        let screen: *mut AnyObject = msg_send![window, screen];
        if screen.is_null() {
            return None;
        }
        let has_current: bool =
            msg_send![screen, respondsToSelector: sel!(maximumExtendedDynamicRangeColorComponentValue)];
        if !has_current {
            return None;
        }
        let current: f64 = msg_send![screen, maximumExtendedDynamicRangeColorComponentValue];
        let has_potential: bool = msg_send![
            screen,
            respondsToSelector: sel!(maximumPotentialExtendedDynamicRangeColorComponentValue)
        ];
        let potential: f64 = if has_potential {
            msg_send![screen, maximumPotentialExtendedDynamicRangeColorComponentValue]
        } else {
            current
        };
        let has_reference: bool = msg_send![
            screen,
            respondsToSelector: sel!(maximumReferenceExtendedDynamicRangeColorComponentValue)
        ];
        let reference: f64 = if has_reference {
            msg_send![screen, maximumReferenceExtendedDynamicRangeColorComponentValue]
        } else {
            0.0
        };
        EdrHeadroom {
            current,
            potential,
            reference,
        }
    };
    edr.valid().then_some(edr)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(fps: i64, shortest: f64, longest: f64, granularity: f64) -> DisplayTiming {
        DisplayTiming { maximum_frames_per_second: fps, minimum_refresh_interval: shortest, maximum_refresh_interval: longest, display_update_granularity: granularity }
    }

    #[test]
    fn a_range_is_variable_when_its_intervals_differ() {
        let promotion = timing(120, 1.0 / 120.0, 1.0 / 24.0, 1.0 / 240.0);
        assert!(promotion.valid() && promotion.variable_refresh());
        let (slowest, fastest) = promotion.range_hz();
        assert!((slowest - 24.0).abs() < 1e-6 && (fastest - 120.0).abs() < 1e-6);
        let adaptive = timing(144, 1.0 / 144.0, 1.0 / 48.0, 0.0);
        assert!(adaptive.variable_refresh(), "a granularity of zero is a continuous range");
        let fixed = timing(60, 1.0 / 60.0, 1.0 / 60.0, 1.0 / 60.0);
        assert!(fixed.valid() && !fixed.variable_refresh(), "equal intervals are a fixed refresh");
    }

    #[test]
    fn real_vrr_is_for_a_display_that_refreshes_at_any_moment() {
        let adaptive = Some(timing(144, 1.0 / 144.0, 1.0 / 48.0, 0.0));
        let promotion = Some(timing(120, 1.0 / 120.0, 1.0 / 24.0, 1.0 / 240.0));
        let fixed = Some(timing(60, 1.0 / 60.0, 1.0 / 60.0, 0.0));
        let by_itself = [adaptive, promotion, fixed, None].map(|timing| real_vrr(timing, None));
        assert_eq!(by_itself, [true, false, false, false]);
        assert!(!real_vrr(adaptive, Some(false)), "turned off");
        assert!(real_vrr(promotion, Some(true)) && !real_vrr(fixed, Some(true)), "asked for by hand");
    }

    fn mode(pixel_width: u32, pixel_height: u32, native: bool) -> Mode {
        // Valid and safe (IOKit's 0x1 and 0x2 flags), as listed modes are.
        Mode { pixel_width, pixel_height, io_flags: 0x3 | if native { NATIVE_FLAG } else { 0 } }
    }

    // nightjar#118: a Dell U2720Q (3840x2160) in "looks like 2560x1440" gave a native 5120x2880.
    #[test]
    fn the_native_size_is_the_flagged_mode_not_a_larger_scaled_one() {
        let dell = [mode(5120, 2880, false), mode(3840, 2160, true), mode(2560, 1440, false), mode(1920, 1080, false)];
        assert_eq!(native_pixels(&dell), Some((3840, 2160)), "a scaled mode's backing store is larger than the panel");
        // A 14" MacBook Pro's panel, at its default and at a scaled mode alike: the list holds both.
        let built_in = [mode(3600, 2338, false), mode(3024, 1964, true), mode(2560, 1664, false), mode(1512, 982, false)];
        assert_eq!(native_pixels(&built_in), Some((3024, 1964)));
        assert_eq!(native_pixels(&[mode(3024, 1964, true), mode(3024, 1964, true)]), Some((3024, 1964)), "a native mode at several rates");
        assert_eq!(native_pixels(&[mode(1920, 1080, true), mode(3840, 2160, true)]), Some((3840, 2160)), "the largest flagged mode");
    }

    #[test]
    fn without_a_flagged_mode_there_is_no_native_size() {
        assert_eq!(native_pixels(&[]), None);
        assert_eq!(native_pixels(&[mode(5120, 2880, false), mode(3840, 2160, false)]), None, "no guess from sizes");
        assert_eq!(native_pixels(&[mode(0, 2160, true)]), None, "a mode without a size");
    }

    #[test]
    fn the_notch_rows_are_the_safe_area_inset_on_the_panel() {
        // A 14-inch MacBook Pro: 32 of 982 points, at its default "looks like 1512x982".
        assert_eq!(notch_rows(32.0, 982.0, 1964), 64);
        // "More Space" (1800x1169 points) draws the same notch with more points.
        assert_eq!(notch_rows(38.0, 1169.0, 1964), 64);
        assert_eq!(notch_rows(0.0, 982.0, 1964), 0, "a screen without a notch");
        assert_eq!(notch_rows(-1.0, 982.0, 1964), 0);
        assert_eq!(notch_rows(f64::NAN, 982.0, 1964), 0);
        assert_eq!(notch_rows(32.0, 0.0, 1964), 0, "no screen height");
        assert_eq!(notch_rows(982.0, 982.0, 1964), 0, "an inset that leaves nothing");
    }

    #[test]
    fn notch_rows_for_modes_picks_the_16_10_below_notch_mode_on_macbook_pro() {
        // 14-inch MacBook Pro: safeAreaInsets.top is 32 pt (64 px), while Own Space uses 3024x1890 (74 px excluded).
        let mbp14 = [
            mode(3024, 1964, true),
            mode(3024, 1890, false),
            mode(3024, 1701, false),
            mode(1512, 945, false),
        ];
        assert_eq!(notch_rows_for_modes(&mbp14, (3024, 1964), 64), 74);

        // 16-inch MacBook Pro: 3456x2234 panel, 3456x2160 below the notch (74 px excluded).
        let mbp16 = [mode(3456, 2234, true), mode(3456, 2160, false)];
        assert_eq!(notch_rows_for_modes(&mbp16, (3456, 2234), 64), 74);

        // 13-inch MacBook Air: 2560x1664 panel, 2560x1600 below the notch (64 px excluded), even with rounding.
        let air13 = [mode(2560, 1664, true), mode(2560, 1600, false)];
        assert_eq!(notch_rows_for_modes(&air13, (2560, 1664), 64), 64);
        assert_eq!(notch_rows_for_modes(&air13, (2560, 1664), 65), 64);

        // External non-notched 1920x1200 display with an alternate 1920x1080 mode is untouched.
        let external = [mode(1920, 1200, true), mode(1920, 1080, false)];
        assert_eq!(notch_rows_for_modes(&external, (1920, 1200), 0), 0);

        // Without a separate below-notch mode listed, keep the safe-area inset.
        assert_eq!(notch_rows_for_modes(&[mode(3024, 1964, true)], (3024, 1964), 64), 64);
    }

    #[test]
    fn a_timing_that_is_not_valid_is_no_range() {
        assert!(!DisplayTiming::default().valid(), "macOS before 12 reports nothing");
        assert!(!timing(0, 1.0 / 120.0, 1.0 / 24.0, 0.0).variable_refresh(), "no frame rate");
        assert!(!timing(120, 0.0, 1.0 / 24.0, 0.0).variable_refresh(), "no shortest interval");
        assert!(!timing(120, 1.0 / 24.0, 1.0 / 120.0, 0.0).variable_refresh(), "the longest is shorter than the shortest");
        assert!(!timing(120, 1.0 / 120.0, f64::INFINITY, 0.0).variable_refresh());
        assert!(!timing(120, 1.0 / 120.0, 1.0 / 24.0, -1.0).variable_refresh());
        assert!(!timing(120, f64::NAN, 1.0 / 24.0, 0.0).variable_refresh());
    }

    #[test]
    fn refresh_kind_distinguishes_fixed_promotion_stepped_and_continuous_adaptive_sync() {
        let fixed = timing(60, 1.0 / 60.0, 1.0 / 60.0, 1.0 / 60.0);
        assert_eq!(fixed.refresh_kind(), Some(RefreshKind::Fixed));
        assert_eq!(fixed.describe().as_deref(), Some("Fixed 60 Hz"));

        let promotion = timing(120, 1.0 / 120.0, 1.0 / 24.0, 1.0 / 240.0);
        assert_eq!(promotion.refresh_kind(), Some(RefreshKind::ProMotionStepped));
        assert_eq!(
            promotion.describe().as_deref(),
            Some("ProMotion (stepped) 24 to 120 Hz (4.17 ms steps)")
        );

        let adaptive = timing(144, 1.0 / 144.0, 1.0 / 48.0, 0.0);
        assert_eq!(
            adaptive.refresh_kind(),
            Some(RefreshKind::ContinuousAdaptiveSync)
        );
        assert_eq!(
            adaptive.describe().as_deref(),
            Some("Adaptive-Sync (continuous) 48 to 144 Hz")
        );

        assert_eq!(DisplayTiming::default().refresh_kind(), None);
        assert_eq!(DisplayTiming::default().describe(), None);
    }

    #[test]
    fn edr_headroom_validates_and_describes_sdr_hdr_and_reference_modes() {
        let sdr = EdrHeadroom {
            current: 1.0,
            potential: 1.0,
            reference: 0.0,
        };
        assert!(sdr.valid() && !sdr.hdr_active() && !sdr.hdr_capable());
        assert_eq!(sdr.describe().as_deref(), Some("EDR 1.00x (SDR)"));

        let xdr = EdrHeadroom {
            current: 4.0,
            potential: 16.0,
            reference: 0.0,
        };
        assert!(xdr.valid() && xdr.hdr_active() && xdr.hdr_capable());
        assert_eq!(
            xdr.describe().as_deref(),
            Some("EDR 4.00x (potential 16.00x)")
        );

        let dimmed_xdr = EdrHeadroom {
            current: 1.0,
            potential: 8.0,
            reference: 0.0,
        };
        assert!(dimmed_xdr.valid() && !dimmed_xdr.hdr_active() && dimmed_xdr.hdr_capable());
        assert_eq!(
            dimmed_xdr.describe().as_deref(),
            Some("EDR 1.00x (potential 8.00x)")
        );

        let reference_mode = EdrHeadroom {
            current: 10.0,
            potential: 16.0,
            reference: 10.0,
        };
        assert_eq!(
            reference_mode.describe().as_deref(),
            Some("EDR 10.00x (potential 16.00x), ref 10.00x")
        );

        for invalid in [
            EdrHeadroom { current: 0.5, potential: 1.0, reference: 0.0 },
            EdrHeadroom { current: f64::NAN, potential: 1.0, reference: 0.0 },
            EdrHeadroom { current: 1.0, potential: f64::INFINITY, reference: 0.0 },
            EdrHeadroom { current: 1.0, potential: 1.0, reference: -0.1 },
        ] {
            assert!(!invalid.valid() && invalid.describe().is_none());
        }
    }

    #[test]
    fn display_telemetry_tracker_deduplicates_jitter_and_reports_hotplug_switches() {
        let mut tracker = DisplayTelemetryTracker::default();
        let mbp_builtin = DisplayTelemetry {
            timing: Some(timing(120, 1.0 / 120.0, 1.0 / 24.0, 1.0 / 240.0)),
            edr: Some(EdrHeadroom {
                current: 4.001,
                potential: 16.0,
                reference: 0.0,
            }),
            notch_rows: 74,
            real_vrr_offered: false,
        };
        assert!(tracker.update(mbp_builtin));
        assert_eq!(
            mbp_builtin.summary(),
            "ProMotion (stepped) 24 to 120 Hz (4.17 ms steps), Real VRR off, EDR 4.00x (potential 16.00x), notch 74 px"
        );
        // Sub-0.01x ambient headroom jitter does not re-log.
        let minor_jitter = DisplayTelemetry {
            edr: Some(EdrHeadroom {
                current: 4.004,
                potential: 16.0,
                reference: 0.0,
            }),
            ..mbp_builtin
        };
        assert!(!tracker.update(minor_jitter));

        // Hotplug to external 4K 144 Hz Adaptive-Sync monitor (clamshell / external switch).
        let external_vrr = DisplayTelemetry {
            timing: Some(timing(144, 1.0 / 144.0, 1.0 / 48.0, 0.0)),
            edr: Some(EdrHeadroom {
                current: 2.5,
                potential: 4.0,
                reference: 0.0,
            }),
            notch_rows: 0,
            real_vrr_offered: true,
        };
        assert!(tracker.update(external_vrr));
        assert_eq!(
            external_vrr.summary(),
            "Adaptive-Sync (continuous) 48 to 144 Hz, Real VRR on offer, EDR 2.50x (potential 4.00x)"
        );
        assert!(!tracker.update(external_vrr));
    }

    #[test]
    fn display_metrics_cache_clears_stale_panel_and_notch_entries_on_invalidate() {
        let mut cache = DisplayMetricsCache::new();
        assert_eq!(cache.generation(), 0);
        cache.set_panel_pixels(1, Some((3024, 1964)));
        cache.set_notch_rows(1, 3024, 1964, 74);
        assert_eq!(cache.panel_pixels(1), Some(Some((3024, 1964))));
        assert_eq!(cache.notch_rows(1, 3024, 1964), Some(74));
        assert_eq!(cache.panel_pixels(2), None);
        assert_eq!(cache.notch_rows(1, 3840, 2160), None);

        // Display reconfiguration / clamshell / hotplug reuses display ID 1 with new panel.
        cache.invalidate();
        assert_eq!(cache.generation(), 1);
        assert_eq!(cache.panel_pixels(1), None);
        assert_eq!(cache.notch_rows(1, 3024, 1964), None);

        cache.set_panel_pixels(1, Some((3840, 2160)));
        cache.set_notch_rows(1, 3840, 2160, 0);
        assert_eq!(cache.panel_pixels(1), Some(Some((3840, 2160))));
        assert_eq!(cache.notch_rows(1, 3840, 2160), Some(0));
    }
}
