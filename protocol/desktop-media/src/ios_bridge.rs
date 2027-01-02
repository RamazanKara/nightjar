//! Safe Rust wrapper around the native iOS / iPadOS Objective-C bridge (`ios_bridge.m`).
//! Provides display/ProMotion/EDR/safe-area queries, orientation requests, `AVAudioSession`,
//! `CoreHaptics`, `CoreMotion`, `NWPathMonitor`, `UIPasteboard` (changeCount + PNG), battery and
//! thermal state, keyboard occlusion height, Apple Pencil taps, share sheet, file picker, and QR
//! scanning.

use std::ffi::c_void;

use nightjar_policy::hosts::announced_addresses;

#[cfg(target_os = "ios")]
pub mod launcher;
pub mod monitor;

/// Live iOS/iPadOS display capabilities and safe-area geometry in logical points / physical pixels.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayInfo {
    pub native_width: u32,
    pub native_height: u32,
    pub scale: f32,
    pub max_fps: f32,
    pub edr_current: f32,
    pub edr_potential: f32,
    pub safe_top: f32,
    pub safe_bottom: f32,
    pub safe_left: f32,
    pub safe_right: f32,
    pub is_pad: bool,
    pub reduce_motion: bool,
    /// The window asked about covers the device's own screen, to half a point in width and in
    /// height. False on Apple TV, on another screen, for a window beside other apps and without a
    /// window.
    pub fills_screen: bool,
    pub valid: bool,
}

/// Live `NWPathMonitor` network classification.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkInfo {
    pub satisfied: bool,
    pub wifi: bool,
    pub cellular: bool,
    pub wired: bool,
    pub expensive: bool,
    pub constrained: bool,
    pub generation: u64,
    pub adapter: [u8; 16],
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
mod ffi {
    use super::DisplayInfo;
    use std::ffi::{c_char, c_void};

    unsafe extern "C" {
        pub fn nj_ios_text_field_editing(ui_window: *mut c_void) -> bool;
    }

    #[cfg(target_os = "ios")]
    unsafe extern "C" {
        pub fn nj_ios_is_foldable(ui_window: *mut c_void) -> bool;
        pub fn nj_ios_known_foldable() -> bool;
        #[cfg(ios_home_screen)]
        pub fn nj_ios_go_home() -> bool;
        pub fn nj_ios_regain_key(ui_window: *mut c_void) -> bool;
        pub fn nj_ios_match_screen_scale(ui_window: *mut c_void) -> bool;
        pub fn nj_ios_touch_radius(touch: *mut c_void) -> f32;
        pub fn nj_ios_hold_full_rate(hold: bool);
        pub fn nj_ios_finish_in_background(wanted: bool);
        pub fn nj_ios_rest_display(callback_link: *mut c_void, rest: bool);
        pub fn nj_ios_fold_division(ui_window: *mut c_void, out_rect: *mut f32) -> bool;
        pub fn nj_ios_orientations_changed(ui_window: *mut c_void, stay_sideways: bool);
        pub fn nj_ios_window_turned(ui_window: *mut c_void);
        pub fn nj_ios_pick_files(
            extension: *const c_char,
            many: bool,
            done: unsafe extern "C" fn(*mut c_void, *const *const c_char, usize),
            userdata: *mut c_void,
        );
    }

    #[cfg(target_os = "tvos")]
    unsafe extern "C" {
        pub fn nj_tv_top_shelf_show(
            games: *const c_char,
            images: *const *const c_char,
            pictures: *const *const u8,
            lens: *const usize,
            count: usize,
        ) -> bool;
        pub fn nj_tv_top_shelf_clear();
    }

    unsafe extern "C" {
        pub fn nj_ios_on_main(work: extern "C" fn());
        pub fn nj_ios_watch_pads(moved: extern "C" fn());
        #[cfg(target_os = "ios")]
        pub fn nj_ios_exclude_backup(path: *const c_char) -> bool;
        #[cfg(target_os = "tvos")]
        pub fn nj_tv_cover_login(hide: bool);
        pub fn nj_ios_display_info(ui_window: *mut c_void, out: *mut DisplayInfo) -> bool;
        pub fn nj_ios_reduces_motion() -> bool;
        #[cfg(target_os = "ios")]
        pub fn nj_ios_screen_reader_view(ui_window: *mut c_void) -> *mut c_void;
        pub fn nj_ios_set_hdr_brightness(ui_window: *mut c_void, boost: bool);
        pub fn nj_ios_request_orientation(ui_window: *mut c_void, mode: i32);
        pub fn nj_ios_audio_configure(with_mic: bool, allow_bluetooth: bool) -> bool;
        #[cfg(target_os = "ios")]
        pub fn nj_ios_secondary_audio_silenced() -> bool;
        pub fn nj_ios_audio_deactivate();
        pub fn nj_ios_audio_route_generation() -> u64;
        pub fn nj_ios_audio_is_interrupted() -> bool;
        pub fn nj_ios_audio_route() -> i32;
        pub fn nj_ios_request_mic_permission();
        pub fn nj_ios_set_trigger(
            controller: *mut c_void,
            left: bool,
            mode: i32,
            values: *const f32,
            count: usize,
            frequency: f32,
        ) -> bool;
        pub fn nj_ios_haptics_set_rumble(low_freq: f32, high_freq: f32);
        pub fn nj_ios_haptics_stop();
        pub fn nj_ios_haptics_tap(style: i32);
        pub fn nj_ios_motion_set_enabled(enabled: bool);
        pub fn nj_ios_motion_read(
            gx: *mut f32,
            gy: *mut f32,
            gz: *mut f32,
            ax: *mut f32,
            ay: *mut f32,
            az: *mut f32,
            rotation: *mut i32,
        ) -> bool;
        pub fn nj_ios_pasteboard_change_count() -> i64;
        pub fn nj_ios_pasteboard_has_strings() -> bool;
        pub fn nj_ios_pasteboard_has_image() -> bool;
        pub fn nj_ios_pasteboard_read_png(out_data: *mut *mut u8, out_len: *mut usize) -> bool;
        pub fn nj_ios_free_buffer(ptr: *mut u8);
        pub fn nj_ios_defaults_write(key: *const c_char, data: *const u8, len: usize) -> bool;
        pub fn nj_ios_defaults_read(
            key: *const c_char,
            out_data: *mut *mut u8,
            out_len: *mut usize,
        ) -> bool;
        pub fn nj_ios_keychain_write(key: *const c_char, data: *const u8, len: usize) -> bool;
        pub fn nj_ios_keychain_read(
            key: *const c_char,
            out_data: *mut *mut u8,
            out_len: *mut usize,
        ) -> bool;
        pub fn nj_ios_pasteboard_write_png(data: *const u8, len: usize) -> bool;
        pub fn nj_ios_pasteboard_write_text_and_png(
            text: *const c_char,
            png: *const u8,
            png_len: usize,
        ) -> bool;
        pub fn nj_ios_battery_percent() -> i32;
        pub fn nj_ios_on_battery() -> bool;
        pub fn nj_ios_keyboard_height() -> f32;
        pub fn nj_ios_share_file(ui_window: *mut c_void, path: *const c_char) -> bool;
        pub fn nj_ios_install_pencil_interaction(ui_window: *mut c_void);
        #[cfg(target_os = "ios")]
        pub fn nj_ios_pencil_hovering() -> bool;
        #[cfg(target_os = "ios")]
        pub fn nj_ios_take_pencil_event(x: *mut f32, y: *mut f32) -> u32;
        pub fn nj_ios_search_show(games: *const c_char);
        pub fn nj_ios_search_take_press(buf: *mut c_char, cap: usize) -> usize;
        #[cfg(target_os = "ios")]
        pub fn nj_ios_take_shortcut() -> i32;
        pub fn nj_ios_qr_scan_start(cancel: *const c_char) -> bool;
        pub fn nj_ios_qr_scan_problem() -> i32;
        pub fn nj_ios_qr_scan_take(buf: *mut c_char, cap: usize) -> usize;
        pub fn nj_ios_bonjour_start() -> bool;
        pub fn nj_ios_bonjour_stop();
        pub fn nj_ios_bonjour_poll(buf: *mut c_char, cap: usize) -> usize;
    }
}

/// Keep provider identities local to this installation, including after device migration.
#[cfg(target_os = "ios")]
pub fn exclude_backup(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
        // SAFETY: Foundation consumes this NUL-terminated filesystem path synchronously.
        unsafe { ffi::nj_ios_exclude_backup(path.as_ptr()) }
    })
}

/// Cover the Apple TV launcher for the system snapshot.
#[cfg(target_os = "tvos")]
pub fn cover_login(hide: bool) {
    // SAFETY: Called on the UIKit main thread by the SDL app lifecycle callbacks.
    unsafe { ffi::nj_tv_cover_login(hide) }
}

/// Extracts the native `UIWindow*` from an `SDL_Window*` via `SDL_PROP_WINDOW_UIKIT_WINDOW_POINTER`.
pub fn uikit_window(window: *mut sdl3_sys::video::SDL_Window) -> *mut c_void {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        if window.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `window` is a live SDL window on the main thread.
        unsafe {
            let props = sdl3_sys::video::SDL_GetWindowProperties(window);
            if props.0 == 0 {
                return std::ptr::null_mut();
            }
            sdl3_sys::properties::SDL_GetPointerProperty(
                props,
                sdl3_sys::video::SDL_PROP_WINDOW_UIKIT_WINDOW_POINTER,
                std::ptr::null_mut(),
            )
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = window;
        std::ptr::null_mut()
    }
}

/// Queries the active `UIWindowScene`/`UIScreen` display metrics, EDR headroom, and safe area.
pub fn display_info(ui_window: *mut c_void) -> Option<DisplayInfo> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let mut out = DisplayInfo::default();
        // SAFETY: `out` is a valid stack struct; `ui_window` is null or a live `UIWindow*`.
        if unsafe { ffi::nj_ios_display_info(ui_window, &mut out) } && out.valid {
            Some(out)
        } else {
            None
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = ui_window;
        None
    }
}

/// Whether this is a phone that folds (iPhone Duo): every Duo-only behaviour checks this, so other
/// iPhones and iPads keep theirs.
pub fn is_foldable(ui_window: *mut c_void) -> bool {
    #[cfg(target_os = "ios")]
    {
        // SAFETY: `ui_window` is null or a live `UIWindow*`; main-thread UIKit query.
        unsafe { ffi::nj_ios_is_foldable(ui_window) }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ui_window;
        false
    }
}

/// iPhone Duo: takes the keyboard focus back for a window a fold left in front without it. False
/// while the app is not active or an alert has the focus. Main thread only.
pub fn regain_key(ui_window: *mut c_void) -> bool {
    #[cfg(target_os = "ios")]
    {
        // SAFETY: the app's live window, or null, on the main thread.
        unsafe { ffi::nj_ios_regain_key(ui_window) }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ui_window;
        false
    }
}

/// iPhone Duo: draws at the scale of the screen the window is on, where SDL keeps that of the screen
/// the renderer was made on. True when a fold had left the two apart. Main thread only.
pub fn match_screen_scale(ui_window: *mut c_void) -> bool {
    #[cfg(target_os = "ios")]
    {
        // SAFETY: the app's live window, or null, on the main thread.
        known_foldable() && unsafe { ffi::nj_ios_match_screen_scale(ui_window) }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ui_window;
        false
    }
}

/// What [`is_foldable`] has found so far, without a UIKit query: for checks made every frame.
pub fn known_foldable() -> bool {
    #[cfg(target_os = "ios")]
    {
        // SAFETY: reads a flag the bridge keeps.
        unsafe { ffi::nj_ios_known_foldable() }
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

static TRACK_SHORTCUT_CONTACTS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn track_shortcut_contacts(on: bool) {
    TRACK_SHORTCUT_CONTACTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Radii in points of the last fingers on the glass, by SDL finger id, the oldest first.
static FINGERS: std::sync::Mutex<Vec<(u64, f32)>> = std::sync::Mutex::new(Vec::new());

/// Extract the live UIKit touch ID. The event and its tag must come from SDL.
unsafe fn delivered_finger(event: *const sdl3_sys::everything::SDL_Event) -> Option<u64> {
    use sdl3_sys::everything::*;
    // SAFETY: the caller supplies a live event. Read only the tag until it selects a finger.
    let kind = SDL_EventType(unsafe { (*event).r#type });
    if !matches!(kind, SDL_EVENT_FINGER_DOWN | SDL_EVENT_FINGER_MOTION) {
        return None;
    }
    // SAFETY: the event tag selects this member.
    let finger = unsafe { (*event).tfinger };
    // SDL 3.4.20's SDL_uikitview.m uses 1 for direct UIKit touches, 2 for indirect
    // ones. Mouse and pen emulation supply numeric finger IDs instead of UITouch.
    (finger.touchID == SDL_TouchID(1) && finger.fingerID.0 != 0).then_some(finger.fingerID.0)
}

/// Wakes a resting screen as soon as somebody uses the app, and records contact sizes while UIKit
/// still owns the touch. Always lets the event through.
///
/// # Safety
/// Register only as an SDL event watch on iOS. The pinned UIKit backend pushes direct
/// touches synchronously on the main thread with a live UITouch pointer as the finger ID.
pub unsafe extern "C" fn watch_events(
    _: *mut c_void,
    event: *mut sdl3_sys::everything::SDL_Event,
) -> bool {
    #[cfg(target_os = "ios")]
    // SAFETY: a live event; the display link is touched on the main thread only.
    if is_use(unsafe { (*event).r#type }) && unsafe { sdl3_sys::everything::SDL_IsMainThread() } {
        LAST_INPUT.set(Some(std::time::Instant::now()));
        rest_display(false);
    }
    // SAFETY: SDL supplies the live event and the watch runs on the thread pushing it.
    if let Some(id) = unsafe { delivered_finger(event) }
        && unsafe { sdl3_sys::everything::SDL_IsMainThread() }
        && (known_foldable() || TRACK_SHORTCUT_CONTACTS.load(std::sync::atomic::Ordering::Relaxed))
    {
        // SAFETY: UIKit is still delivering this direct touch.
        unsafe { note_finger(id) };
    }
    true
}

/// Keeps the radius of the contact behind SDL's finger `id`, which on iOS is its `UITouch`.
///
/// # Safety
/// Only while UIKit delivers that touch (from an SDL event watch, as SDL pushes the event): later
/// the object may be gone.
unsafe fn note_finger(id: u64) {
    #[cfg(target_os = "ios")]
    if let Ok(mut fingers) = FINGERS.lock() {
        // SAFETY: the caller's: a live UITouch.
        let radius = unsafe { ffi::nj_ios_touch_radius(id as usize as *mut c_void) };
        match fingers.iter_mut().find(|(known, _)| *known == id) {
            Some(finger) => finger.1 = radius,
            None => {
                // Fingers that left are pushed out by new ones: no hand needs more.
                if fingers.len() >= 16 {
                    fingers.remove(0);
                }
                fingers.push((id, radius));
            }
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = id;
}

/// The last radius [`watch_events`] kept for a finger, in points.
pub fn finger_radius(id: u64) -> Option<f32> {
    let fingers = FINGERS.lock().ok()?;
    fingers
        .iter()
        .find(|(known, _)| *known == id)
        .map(|(_, radius)| *radius)
}

/// Keeps the screen at its full refresh rate while `hold`: iOS lowers it in the middle of a scroll
/// otherwise. Call on the main thread; asking again for what already holds costs nothing.
pub fn hold_full_rate(hold: bool) {
    #[cfg(target_os = "ios")]
    // SAFETY: called on the main thread, where the bridge keeps its display link.
    unsafe {
        ffi::nj_ios_hold_full_rate(hold);
    }
    #[cfg(not(target_os = "ios"))]
    let _ = hold;
}

/// Lets a file transfer go on for the seconds iOS grants after the player leaves the app or locks the
/// screen, while `wanted`. Ask before the app leaves the front, on the main thread; asking again for
/// what already holds costs nothing.
pub fn finish_in_background(wanted: bool) {
    #[cfg(target_os = "ios")]
    // SAFETY: called on the main thread, where iOS also calls the end of the time it grants.
    unsafe {
        ffi::nj_ios_finish_in_background(wanted);
    }
    #[cfg(not(target_os = "ios"))]
    let _ = wanted;
}

/// Lets a ProMotion screen rest while the home screen stands still
/// ([`nightjar_policy::power::HomeScreen`]). An input event wakes it by itself. Main thread only.
#[cfg(target_os = "ios")]
pub fn rest_display(rest: bool) {
    // SAFETY: SDL keeps its display link as long as the app lives; null without the SDL patch.
    unsafe {
        let link = sdl3_sys::everything::SDL_GetPointerProperty(
            sdl3_sys::everything::SDL_GetGlobalProperties(),
            c"SDL.ios.main_callbacks.display_link".as_ptr(),
            std::ptr::null_mut(),
        );
        ffi::nj_ios_rest_display(link, rest);
    }
}

#[cfg(target_os = "ios")]
thread_local! {
    /// The last touch, key or pointer event, on the main thread.
    static LAST_INPUT: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// When the last touch, key or pointer event came. Main thread only.
#[cfg(target_os = "ios")]
pub fn last_input() -> Option<std::time::Instant> {
    LAST_INPUT.get()
}

/// Whether an event of this type says that somebody uses the app: SDL numbers its windows' events
/// from 0x200, keys from 0x300, the pointer's from 0x400, fingers from 0x700 and pens from 0x1300.
#[cfg(any(target_os = "ios", test))]
fn is_use(kind: u32) -> bool {
    matches!(kind >> 8, 0x02..=0x04 | 0x07 | 0x13)
}

/// Calls `work` once on the main queue, after what already waits there. From any thread.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn on_main(work: extern "C" fn()) {
    // SAFETY: a function without arguments or captures.
    unsafe { ffi::nj_ios_on_main(work) }
}

/// Calls `moved` on the main thread each time a button or stick of a game controller changes, for
/// the controllers connected now and later. Call on the main thread; only the first call counts.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn watch_pads(moved: extern "C" fn()) {
    // SAFETY: on the main thread, and `moved` lives as long as the app.
    unsafe { ffi::nj_ios_watch_pads(moved) }
}

/// SDL's `UIView` in this window while VoiceOver, Switch Control or Speak Screen runs, else null: a
/// screen reader gets the tree from it (`a11y.rs`). Main thread only.
#[cfg(target_os = "ios")]
pub fn screen_reader_view(ui_window: *mut c_void) -> *mut c_void {
    // SAFETY: SDL's live window or null, on the main thread.
    unsafe { ffi::nj_ios_screen_reader_view(ui_window) }
}

/// iPhone Duo: the active fold across the window (the division reserved region, active only while
/// the phone is partially open) in window points; `None` when flat, closed, or on other devices.
pub fn fold_division(ui_window: *mut c_void) -> Option<nightjar_policy::panel_follow::Rect> {
    #[cfg(target_os = "ios")]
    {
        let mut rect = [0.0f32; 4];
        // SAFETY: `rect` holds the four floats written; `ui_window` is null or a live `UIWindow*`.
        unsafe { ffi::nj_ios_fold_division(ui_window, rect.as_mut_ptr()) }.then(|| {
            nightjar_policy::panel_follow::Rect {
                x: rect[0],
                y: rect[1],
                w: rect[2],
                h: rect[3],
            }
        })
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = ui_window;
        None
    }
}

/// Leaves Nightjar for the Home Screen of an iPhone or iPad. The main thread's. Nothing elsewhere, nor
/// in a build for Apple's App Store (`build.rs`).
pub fn go_home() {
    #[cfg(ios_home_screen)]
    {
        // SAFETY: called on the main thread, as UIKit wants.
        let left = unsafe { ffi::nj_ios_go_home() };
        eprintln!(
            "nightjar: to the Home Screen: {}",
            if left { "asked" } else { "not possible" }
        );
    }
}

/// Returns whether iOS Accessibility Reduce Motion is enabled.
pub fn reduces_motion() -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Thread-safe UIKit accessibility query.
        unsafe { ffi::nj_ios_reduces_motion() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        false
    }
}

/// The patched SDL's window property for forwarding remote Back to tvOS (`vendor/sdl3-src/patches/tvos-back-leaves.patch`).
#[cfg(any(target_os = "tvos", test))]
const BACK_LEAVES: &std::ffi::CStr = c"SDL.window.uikit.back_leaves";

/// Only the remote's Back may leave. Gamepads stay on SDL's gamepad path, including
/// when launcher gamepad navigation is disabled. Main thread only.
#[cfg(target_os = "tvos")]
pub fn back_leaves(window: *mut sdl3_sys::everything::SDL_Window, remote: bool) {
    use sdl3_sys::everything::*;
    // SAFETY: a live window on the main thread and a static property name.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        if SDL_GetBooleanProperty(props, BACK_LEAVES.as_ptr(), false) != remote {
            SDL_SetBooleanProperty(props, BACK_LEAVES.as_ptr(), remote);
        }
    }
}

/// Temporarily boosts screen brightness to 100% during HDR streaming (restoring on `false`).
pub fn set_hdr_brightness(ui_window: *mut c_void, boost: bool) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Main-thread UIKit screen brightness adjustment.
    unsafe {
        ffi::nj_ios_set_hdr_brightness(ui_window, boost);
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (ui_window, boost);
    }
}

/// The orientations the window may take, as SDL's hint names them.
pub const ANY_ORIENTATION: &std::ffi::CStr =
    c"LandscapeLeft LandscapeRight Portrait PortraitUpsideDown";

/// iPhone Duo: the window may turn any way when `free`, else only between the two landscapes, where
/// it turns at once. Main thread only.
pub fn allow_turning(ui_window: *mut c_void, free: bool) {
    #[cfg(target_os = "ios")]
    if known_foldable() {
        let allowed = if free {
            ANY_ORIENTATION
        } else {
            c"LandscapeLeft LandscapeRight"
        };
        crate::sdl::set_hint(sdl3_sys::everything::SDL_HINT_ORIENTATIONS, allowed);
        // SAFETY: the app's live window, or null, on the main thread.
        unsafe { ffi::nj_ios_orientations_changed(ui_window, !free) };
        if !free {
            request_orientation(
                ui_window,
                nightjar_policy::touch_modes::StreamOrientation::LandscapeFlip,
            );
        }
    }
    #[cfg(not(target_os = "ios"))]
    let _ = (ui_window, free);
}

/// iPhone Duo: the window took another size. Main thread only.
pub fn window_turned(ui_window: *mut c_void) {
    #[cfg(target_os = "ios")]
    if known_foldable() {
        // SAFETY: the app's live window, or null, on the main thread.
        unsafe { ffi::nj_ios_window_turned(ui_window) };
    }
    #[cfg(not(target_os = "ios"))]
    let _ = ui_window;
}

/// Requests an interface orientation update matching [`nightjar_policy::touch_modes::StreamOrientation`].
pub fn request_orientation(
    ui_window: *mut c_void,
    orientation: nightjar_policy::touch_modes::StreamOrientation,
) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        use nightjar_policy::touch_modes::StreamOrientation as O;
        let code = match orientation {
            O::Auto => 0,
            O::Landscape => 1,
            O::Portrait => 2,
            O::Rotate => 3,
            O::ReverseLandscape => 4,
            O::LandscapeFlip => 5,
        };
        // SAFETY: Main-thread UIWindowScene geometry update request.
        unsafe { ffi::nj_ios_request_orientation(ui_window, code) };
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (ui_window, orientation);
    }
}

/// Refcounted owner state for iOS/tvOS `AVAudioSession` and SDL's `EXTERNAL_AUDIO_SESSION` latch.
///
/// Multiple `Connecting` attempts (e.g. a cancelled attempt still draining its worker thread while
/// a fresh attempt starts) and `Streaming` sessions can overlap briefly. Tracking active holds
/// guarantees an ending attempt never deactivates a newer attempt's `AVAudioSession` or clears
/// `EXTERNAL_AUDIO_SESSION`, while dropping any cancelled/reaped attempt releases its hold cleanly
/// with zero leaks.
#[derive(Default)]
struct AudioSessionTracker {
    active_holds: usize,
}

impl AudioSessionTracker {
    fn acquire(&mut self) {
        self.active_holds = self.active_holds.saturating_add(1);
    }

    /// Returns `true` when the last active hold was released and `AVAudioSession` should deactivate.
    fn release(&mut self) -> bool {
        if self.active_holds == 0 {
            return false;
        }
        self.active_holds -= 1;
        self.active_holds == 0
    }
}

fn audio_session_tracker() -> &'static std::sync::Mutex<AudioSessionTracker> {
    static TRACKER: std::sync::OnceLock<std::sync::Mutex<AudioSessionTracker>> =
        std::sync::OnceLock::new();
    TRACKER.get_or_init(|| std::sync::Mutex::new(AudioSessionTracker::default()))
}

/// RAII hold on the shared iOS/tvOS `AVAudioSession` configuration.
///
/// Acquired by `Connecting::start`, transferred into `Streaming` on success, and released on
/// background pause, stream end, or drop of any cancelled/failed/reaped attempt. Only deactivates
/// `AVAudioSession` and clears `EXTERNAL_AUDIO_SESSION` when the last live hold releases.
pub struct AudioSessionGuard {
    held: bool,
}

impl AudioSessionGuard {
    /// Acquires a hold and configures `AVAudioSession` for playback (and optional mic capture).
    pub fn acquire(with_mic: bool, allow_bluetooth: bool) -> Self {
        let mut tracker = audio_session_tracker()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        tracker.acquire();
        configure_audio_session(with_mic, allow_bluetooth);
        Self { held: true }
    }

    /// Reconfigures `AVAudioSession` (re-acquiring the hold if previously released for background).
    pub fn reconfigure(&mut self, with_mic: bool, allow_bluetooth: bool) {
        let mut tracker = audio_session_tracker()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !self.held {
            tracker.acquire();
            self.held = true;
        }
        configure_audio_session(with_mic, allow_bluetooth);
    }

    /// Releases this hold; deactivates `AVAudioSession` only when no other live attempt or stream
    /// holds it.
    pub fn release(&mut self) {
        if !self.held {
            return;
        }
        self.held = false;
        let mut tracker = audio_session_tracker()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if tracker.release() {
            deactivate_audio_session();
        }
    }
}

impl Drop for AudioSessionGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Let the user's primary music or video play without menu sounds.
#[cfg(target_os = "ios")]
pub fn secondary_audio_silenced() -> bool {
    // SAFETY: reads a property of the shared session without activating it.
    unsafe { ffi::nj_ios_secondary_audio_silenced() }
}

/// Configures and activates `AVAudioSession` for low-latency playback (and optional mic capture).
pub fn configure_audio_session(with_mic: bool, allow_bluetooth: bool) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // Tell SDL CoreAudio (`ios-audio-session-close.patch`) that `ios_bridge` owns
        // `AVAudioSession` before any stream playback/mic device opens or closes.
        crate::sdl::set_external_audio_session(true);
        // SAFETY: `AVAudioSession` singleton configuration.
        unsafe { ffi::nj_ios_audio_configure(with_mic, allow_bluetooth) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (with_mic, allow_bluetooth);
        true
    }
}

/// Deactivates `AVAudioSession` after a stream ends so background music can resume.
pub fn deactivate_audio_session() {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: `AVAudioSession` singleton deactivation.
        unsafe {
            ffi::nj_ios_audio_deactivate();
        }
        crate::sdl::set_external_audio_session(false);
    }
}

/// Monotonic counter incremented on audio route changes or interruption recovery.
pub fn audio_route_generation() -> u64 {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Lock-free atomic load.
        unsafe { ffi::nj_ios_audio_route_generation() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        0
    }
}

/// What the sound comes out of: 1 headphones, 2 the device's own speakers, 3 other speakers,
/// 4 mono hands-free audio, 5 Bluetooth stereo on iOS, 0 for USB or an unknown route.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn audio_route() -> i32 {
    // SAFETY: reads the shared `AVAudioSession`'s route.
    unsafe { ffi::nj_ios_audio_route() }
}

/// Returns true while an OS audio interruption (call, Siri) is active.
pub fn audio_is_interrupted() -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Lock-free atomic load.
        unsafe { ffi::nj_ios_audio_is_interrupted() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        false
    }
}

/// Prompts for iOS microphone permission asynchronously if not yet granted.
pub fn request_mic_permission() {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Asynchronous AVAudioSession permission prompt.
    unsafe {
        ffi::nj_ios_request_mic_permission();
    }
}

/// Drives continuous Taptic Engine haptics (`0.0..=1.0` low/high rumble intensities).
pub fn set_haptics_rumble(low_freq: f32, high_freq: f32) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Lock-guarded CoreHaptics engine drive.
    unsafe {
        ffi::nj_ios_haptics_set_rumble(low_freq, high_freq);
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (low_freq, high_freq);
    }
}

/// Stops continuous CoreHaptics playback (e.g. on backgrounding or stream exit).
pub fn stop_haptics() {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Lock-guarded CoreHaptics shutdown.
    unsafe {
        ffi::nj_ios_haptics_stop();
    }
}

/// Fires a crisp tactile feedback click (`0` light, `1` medium, `2` rigid, `3` an error, `4` heavy) for
/// on-screen buttons and the launcher.
pub fn tap_haptic(style: i32) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Dispatches `UIImpactFeedbackGenerator` on main queue.
    unsafe {
        ffi::nj_ios_haptics_tap(style);
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = style;
    }
}

/// Starts or stops CoreMotion device gyro/accelerometer sampling for telescopic controller fallback.
pub fn set_device_motion_enabled(enabled: bool) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Manages `CMMotionManager` updates.
    unsafe {
        ffi::nj_ios_motion_set_enabled(enabled);
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = enabled;
    }
}

/// The device's own motion: its gyro (rad/s), its accelerometer (m/s², what holds it up counted as
/// up) and how many quarter turns the picture stands from the device's axes, as Android counts them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DeviceMotion {
    pub gyro: [f32; 3],
    pub accel: [f32; 3],
    pub rotation: i32,
}

/// Reads the latest device motion sample when active.
pub fn read_device_motion() -> Option<DeviceMotion> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let (mut gx, mut gy, mut gz, mut ax, mut ay, mut az) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let mut rotation = 0;
        // SAFETY: All out pointers are valid stack locals.
        let ok = unsafe {
            ffi::nj_ios_motion_read(
                &mut gx,
                &mut gy,
                &mut gz,
                &mut ax,
                &mut ay,
                &mut az,
                &mut rotation,
            )
        };
        ok.then_some(DeviceMotion {
            gyro: [gx, gy, gz],
            accel: [ax, ay, az],
            rotation,
        })
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        None
    }
}

#[cfg(target_vendor = "apple")]
unsafe extern "C" {
    fn nj_ios_network_start();
    fn nj_ios_network_read(out: *mut NetworkInfo) -> bool;
}

/// Starts the background `NWPathMonitor` watcher.
pub fn start_network_monitor() {
    #[cfg(target_vendor = "apple")]
    // SAFETY: Idempotent `NWPathMonitor` startup.
    unsafe {
        nj_ios_network_start();
    }
}

/// Reads the latest `NWPathMonitor` status.
pub fn read_network_info() -> Option<NetworkInfo> {
    #[cfg(target_vendor = "apple")]
    {
        let mut info = NetworkInfo::default();
        // SAFETY: `info` is a valid stack struct.
        let ok = unsafe { nj_ios_network_read(&mut info) };
        ok.then_some(info)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        None
    }
}

/// Returns `UIPasteboard.generalPasteboard.changeCount` (no iOS 16 paste banner).
pub fn pasteboard_change_count() -> i64 {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Non-reading UIPasteboard metadata query.
        unsafe { ffi::nj_ios_pasteboard_change_count() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        0
    }
}

/// Returns `UIPasteboard.generalPasteboard.hasStrings` (no iOS 16 paste banner).
pub fn pasteboard_has_strings() -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Non-reading UIPasteboard metadata query.
        unsafe { ffi::nj_ios_pasteboard_has_strings() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        false
    }
}

/// Returns `UIPasteboard.generalPasteboard.hasImages` (no iOS 16 paste banner).
pub fn pasteboard_has_image() -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Non-reading UIPasteboard metadata query.
        unsafe { ffi::nj_ios_pasteboard_has_image() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        false
    }
}

/// Reads a PNG-encoded image from `UIPasteboard`, if present.
pub fn pasteboard_read_png() -> Option<Vec<u8>> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        // SAFETY: On success `ptr` is a `malloc` buffer of `len` bytes freed by `nj_ios_free_buffer`.
        let ok = unsafe { ffi::nj_ios_pasteboard_read_png(&mut ptr, &mut len) };
        if !ok || ptr.is_null() || len == 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        unsafe { ffi::nj_ios_free_buffer(ptr) };
        Some(bytes)
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        None
    }
}

/// Where [`stored_write`] keeps a copy: the app's preferences, or the Keychain for secrets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    Defaults,
    Keychain,
}

/// Keeps `data` under `key` in NSUserDefaults or the Keychain, which survive tvOS emptying
/// `Library/Caches`. False when it could not be kept.
pub fn stored_write(place: Stored, key: &str, data: &[u8]) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let Ok(key) = std::ffi::CString::new(key) else {
            return false;
        };
        // SAFETY: `key` is NUL-terminated and `data` is valid for `data.len()` bytes; both are copied.
        unsafe {
            match place {
                Stored::Defaults => {
                    ffi::nj_ios_defaults_write(key.as_ptr(), data.as_ptr(), data.len())
                }
                Stored::Keychain => {
                    ffi::nj_ios_keychain_write(key.as_ptr(), data.as_ptr(), data.len())
                }
            }
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (place, key, data);
        false
    }
}

/// What [`stored_write`] kept under `key`, if anything.
pub fn stored_read(place: Stored, key: &str) -> std::io::Result<Option<Vec<u8>>> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let key = std::ffi::CString::new(key).map_err(std::io::Error::other)?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len: usize = 0;
        // SAFETY: On success `ptr` is a `malloc` buffer of `len` bytes freed by `nj_ios_free_buffer`.
        let ok = unsafe {
            match place {
                Stored::Defaults => ffi::nj_ios_defaults_read(key.as_ptr(), &mut ptr, &mut len),
                Stored::Keychain => ffi::nj_ios_keychain_read(key.as_ptr(), &mut ptr, &mut len),
            }
        };
        if !ok && place == Stored::Keychain {
            return Err(std::io::Error::other(
                "could not read the Nightjar Keychain backup",
            ));
        }
        if ptr.is_null() || len == 0 {
            return Ok(None);
        }
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        unsafe { ffi::nj_ios_free_buffer(ptr) };
        Ok(Some(bytes))
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (place, key);
        Ok(None)
    }
}

/// Writes a PNG image onto `UIPasteboard`.
pub fn pasteboard_write_png(png: &[u8]) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        if png.is_empty() {
            return false;
        }
        // SAFETY: `png` pointer is valid for `png.len()` bytes during the call.
        unsafe { ffi::nj_ios_pasteboard_write_png(png.as_ptr(), png.len()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = png;
        false
    }
}

/// Atomically writes both UTF-8 `text` and `png` onto `UIPasteboard`.
pub fn pasteboard_write_text_and_png(text: &str, png: &[u8]) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        if png.is_empty() {
            return false;
        }
        let Ok(c_text) = std::ffi::CString::new(text) else {
            return false;
        };
        // SAFETY: `c_text` is NUL-terminated and `png` is valid for `png.len()` bytes.
        unsafe {
            ffi::nj_ios_pasteboard_write_text_and_png(c_text.as_ptr(), png.as_ptr(), png.len())
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (text, png);
        false
    }
}

/// The battery's charge in percent, `None` when unavailable (the Simulator, an Apple TV), and
/// whether the device runs from it. Main thread only.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn battery() -> (Option<u8>, bool) {
    // SAFETY: `UIDevice` queries on the main thread.
    let (percent, unplugged) = unsafe { (ffi::nj_ios_battery_percent(), ffi::nj_ios_on_battery()) };
    let percent = u8::try_from(percent).ok().filter(|percent| *percent <= 100);
    (percent, unplugged && percent.is_some())
}

/// Current on-screen keyboard occlusion height in logical points (`0.0` when hidden).
pub fn keyboard_height() -> f32 {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Atomic float load.
        unsafe { ffi::nj_ios_keyboard_height() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        0.0
    }
}

/// Whether SDL's text field has the keyboard, also while iOS says that one hid. Main thread only.
pub fn text_field_editing(ui_window: *mut c_void) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: the app's live window, or null, on the main thread.
        unsafe { ffi::nj_ios_text_field_editing(ui_window) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = ui_window;
        false
    }
}

/// Presents the iOS share sheet (`UIActivityViewController`) for a local file path.
pub fn share_file(ui_window: *mut c_void, path: &std::path::Path) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let Ok(c_path) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a valid NUL-terminated C string; `ui_window` is null or live `UIWindow*`.
        unsafe { ffi::nj_ios_share_file(ui_window, c_path.as_ptr()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = (ui_window, path);
        false
    }
}

/// Sets what a DualSense's trigger does. `gamepad` is an open one on the main thread; another
/// controller, or one just unplugged, is left alone: false.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(crate) fn set_trigger(
    gamepad: *mut sdl3_sys::everything::SDL_Gamepad,
    left: bool,
    trigger: crate::gamepad::trigger_modes::Trigger,
) -> bool {
    use crate::gamepad::trigger_modes::Trigger;
    let weapon;
    let (mode, values, frequency): (i32, &[f32], f32) = match &trigger {
        Trigger::Off => (0, &[][..], 0.0),
        Trigger::Feedback(strengths) => (1, &strengths[..], 0.0),
        Trigger::Weapon {
            start,
            end,
            strength,
        } => {
            weapon = [*start, *end, *strength];
            (2, &weapon[..], 0.0)
        }
        Trigger::Vibration {
            amplitudes,
            frequency,
        } => (3, &amplitudes[..], *frequency),
    };
    // SAFETY: the patched SDL keeps the framework's controller in this property while it is
    // connected (patches/ios-dualsense-triggers.patch); the values outlive the call.
    unsafe {
        let controller = sdl3_sys::everything::SDL_GetPointerProperty(
            sdl3_sys::everything::SDL_GetGamepadProperties(gamepad),
            c"SDL.joystick.ios.gc_controller".as_ptr(),
            std::ptr::null_mut(),
        );
        ffi::nj_ios_set_trigger(
            controller,
            left,
            mode,
            values.as_ptr(),
            values.len(),
            frequency,
        )
    }
}

/// Shows the system's file picker (On My iPhone, iCloud Drive and other places the Files app knows),
/// for one file or `many`, only those with `extension` when one is given. `done` gets copies of the
/// chosen files, none when the player closed the picker. Main thread only.
pub fn pick_files(extension: Option<&std::ffi::CStr>, many: bool, done: crate::sdl::FilesChosen) {
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" fn picked(
            userdata: *mut c_void,
            paths: *const *const std::ffi::c_char,
            count: usize,
        ) {
            // SAFETY: the box made below, given back in the picker's one answer.
            let done = unsafe { Box::from_raw(userdata.cast::<crate::sdl::FilesChosen>()) };
            // SAFETY: the bridge's list of `count` strings lives until this returns.
            done(
                unsafe { picked_paths(paths, count) }
                    .map(|files| files.into_iter().map(keep_apart).collect()),
            );
        }
        let userdata = Box::into_raw(Box::new(done)).cast();
        let extension = extension.map_or(std::ptr::null(), std::ffi::CStr::as_ptr);
        // SAFETY: the extension is copied before the call returns; `picked` is called exactly once.
        unsafe { ffi::nj_ios_pick_files(extension, many, picked, userdata) };
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (extension, many);
        done(Err(NO_FILE_PICKER.to_owned()));
    }
}

/// Beside "File dialog unavailable", as SDL's own reasons are.
const NO_FILE_PICKER: &str = "The system's file picker did not open.";

/// The picker's answer: null when it could not open, else `count` paths.
///
/// # Safety
/// `paths` is null or points to `count` NUL-terminated strings.
#[cfg(any(target_os = "ios", test))]
unsafe fn picked_paths(
    paths: *const *const std::ffi::c_char,
    count: usize,
) -> Result<Vec<std::path::PathBuf>, String> {
    if paths.is_null() {
        return Err(NO_FILE_PICKER.to_owned());
    }
    // SAFETY: the caller's.
    let paths = unsafe { std::slice::from_raw_parts(paths, count) };
    Ok(paths
        .iter()
        // SAFETY: the caller's.
        .map(|&path| {
            unsafe { std::ffi::CStr::from_ptr(path) }
                .to_string_lossy()
                .into_owned()
        })
        .map(std::path::PathBuf::from)
        .collect())
}

/// Moves the picker's copy into a folder of its own beside it. An upload opens its file only when
/// its turn comes, and a file of the same name chosen meanwhile must not be sent in its place.
#[cfg(any(target_os = "ios", test))]
fn keep_apart(copy: std::path::PathBuf) -> std::path::PathBuf {
    let (Some(inbox), Some(name)) = (copy.parent(), copy.file_name()) else {
        return copy;
    };
    for n in 1..10_000 {
        let folder = inbox.join(n.to_string());
        match std::fs::create_dir(&folder) {
            Ok(()) => {
                let apart = folder.join(name);
                return match std::fs::rename(&copy, &apart) {
                    Ok(()) => apart,
                    Err(_) => {
                        let _ = std::fs::remove_dir(&folder);
                        copy
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => break,
        }
    }
    copy
}

/// Attaches a `UIPencilInteraction` observer to the root view and clears earlier Pencil actions.
pub fn install_pencil_interaction(ui_window: *mut c_void) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Main-thread UIKit interaction registration.
    unsafe {
        ffi::nj_ios_install_pencil_interaction(ui_window);
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = ui_window;
    }
}

pub(crate) fn pencil_hovering() -> bool {
    #[cfg(target_os = "ios")]
    // SAFETY: only called from the main-thread stream event pump.
    unsafe {
        ffi::nj_ios_pencil_hovering()
    }
    #[cfg(not(target_os = "ios"))]
    false
}

/// The oldest double tap or completed squeeze, with hover in normalized view coordinates.
pub(crate) fn take_pencil_event() -> Option<(bool, Option<[f32; 2]>)> {
    #[cfg(target_os = "ios")]
    {
        let (mut x, mut y) = (0., 0.);
        // SAFETY: the main-thread event pump owns both outputs through this call.
        let kind = unsafe { ffi::nj_ios_take_pencil_event(&mut x, &mut y) };
        let hover = ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some([x, y]);
        (kind != 0).then_some((kind == 2, hover))
    }
    #[cfg(not(target_os = "ios"))]
    None
}

/// Whether this device has a search of its own that shows the app's games: iPhone and iPad.
pub const fn has_device_search() -> bool {
    cfg!(target_os = "ios")
}

/// Puts `games` into the device's own search in place of those of before: a JSON array of
/// `{"link", "title", "pc"}`. The index stays on the device.
pub fn show_in_search(games: &str) {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    if let Ok(games) = std::ffi::CString::new(games) {
        // SAFETY: a NUL-terminated string the call reads before it returns.
        unsafe { ffi::nj_ios_search_show(games.as_ptr()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = games;
    }
}

/// Whether this device has a Top Shelf: Apple TV.
pub const fn has_top_shelf() -> bool {
    cfg!(target_os = "tvos")
}

/// Shows games on the Apple TV's Top Shelf in place of those before: a JSON list of
/// `{"title", "link", "image"}`, where `image` names the file of one of `pictures`, each a name and
/// its bytes. False when the app was signed without the folder it shares with its extension. Any
/// thread, one at a time.
pub fn show_on_top_shelf(games: &str, pictures: &[(String, Vec<u8>)]) -> bool {
    #[cfg(target_os = "tvos")]
    {
        let names: Result<Vec<_>, _> = pictures
            .iter()
            .map(|(name, _)| std::ffi::CString::new(name.as_str()))
            .collect();
        let (Ok(games), Ok(names)) = (std::ffi::CString::new(games), names) else {
            return false;
        };
        let images: Vec<_> = names.iter().map(|name| name.as_ptr()).collect();
        let bytes: Vec<_> = pictures.iter().map(|(_, bytes)| bytes.as_ptr()).collect();
        let lens: Vec<_> = pictures.iter().map(|(_, bytes)| bytes.len()).collect();
        // SAFETY: NUL-terminated strings and three arrays of `count` entries, whose pointers and
        // lengths are those of live slices, all read before the call returns.
        unsafe {
            ffi::nj_tv_top_shelf_show(
                games.as_ptr(),
                images.as_ptr(),
                bytes.as_ptr(),
                lens.as_ptr(),
                pictures.len(),
            )
        }
    }
    #[cfg(not(target_os = "tvos"))]
    {
        let _ = (games, pictures);
        false
    }
}

/// Takes the games off the Top Shelf, also those an earlier run left there.
pub fn clear_top_shelf() {
    #[cfg(target_os = "tvos")]
    // SAFETY: a call without arguments.
    unsafe {
        ffi::nj_tv_top_shelf_clear();
    }
}

/// Takes the link of the game that was pressed in the device's search, if one was since the last call.
pub fn take_search_press() -> Option<String> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // Longer than any link this app makes.
        let mut buf = [0u8; 4096];
        // SAFETY: `buf` is valid writable memory of length `buf.len()`.
        let len = unsafe { ffi::nj_ios_search_take_press(buf.as_mut_ptr().cast(), buf.len()) };
        (len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        None
    }
}

/// What Siri or a shortcut asked for since the last call: 1 to continue the last game, 2 for the
/// games, 3 for the PCs, 0 for nothing. Main thread only.
#[cfg(target_os = "ios")]
pub fn take_shortcut() -> i32 {
    // SAFETY: a call without arguments, on the main thread.
    unsafe { ffi::nj_ios_take_shortcut() }
}

/// Opens the camera to scan a pairing or invite code, with `cancel` on the button that closes it.
/// False where there is none (the simulator, Apple TV). Main thread only.
pub fn start_qr_scanner(cancel: &str) -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let Ok(cancel) = std::ffi::CString::new(cancel) else {
            return false;
        };
        // SAFETY: a NUL-terminated string the call copies.
        unsafe { ffi::nj_ios_qr_scan_start(cancel.as_ptr()) }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        let _ = cancel;
        false
    }
}

/// What the QR scanner closed with. Closed by the player it says nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QrScan {
    /// The code's text, whatever it is.
    Code(String),
    /// The player does not let Nightjar use the camera.
    NotAllowed,
    /// The camera gave no picture.
    NoCamera,
}

/// Takes what the QR scanner found, if it closed with something since the last call.
pub fn take_qr_scan_result() -> Option<QrScan> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // A QR code holds at most 2953 bytes.
        let mut buf = [0u8; 3072];
        // SAFETY: `buf` is valid writable memory of length `buf.len()`.
        let len = unsafe { ffi::nj_ios_qr_scan_take(buf.as_mut_ptr().cast(), buf.len()) };
        // SAFETY: Lock-free atomic exchange.
        qr_scan(&buf[..len], unsafe { ffi::nj_ios_qr_scan_problem() })
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        None
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos", test))]
fn qr_scan(text: &[u8], problem: i32) -> Option<QrScan> {
    match problem {
        _ if !text.is_empty() => Some(QrScan::Code(String::from_utf8_lossy(text).into_owned())),
        0 => None,
        1 => Some(QrScan::NotAllowed),
        _ => Some(QrScan::NoCamera),
    }
}

/// Starts Apple's `NWBrowser` for `_nvstream._tcp` LAN discovery (respects iOS Local Network
/// permissions without requiring Apple's restricted multicast entitlement).
pub fn start_bonjour_browser() -> bool {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // SAFETY: Thread-safe dispatch onto private Network.framework serial queue.
        unsafe { ffi::nj_ios_bonjour_start() }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        false
    }
}

/// Stops the active `NWBrowser` LAN discovery session and cancels in-flight resolves.
pub fn stop_bonjour_browser() {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    // SAFETY: Thread-safe dispatch onto private Network.framework serial queue.
    unsafe {
        ffi::nj_ios_bonjour_stop();
    }
}

/// Drains newly resolved `_nvstream._tcp` hosts as `(name, addresses, port)` tuples.
pub fn poll_bonjour_hosts() -> Vec<(String, Vec<String>, u16)> {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        let mut buf = [0u8; 16_384];
        // SAFETY: `buf` is valid writable memory of length `buf.len()`.
        let len = unsafe { ffi::nj_ios_bonjour_poll(buf.as_mut_ptr().cast(), buf.len()) };
        if len == 0 {
            return Vec::new();
        }
        let raw = String::from_utf8_lossy(&buf[..len]);
        parse_bonjour_poll_lines(&raw)
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    {
        Vec::new()
    }
}

/// Parses tab-separated `name\tip\tport` lines emitted by `nj_ios_bonjour_poll`, grouping
/// addresses by `(name, port)`, without loopback and in the order they are tried. A link-local IPv6
/// address keeps its zone (`fe80::1%en0`): without it nothing can connect there.
pub fn parse_bonjour_poll_lines(raw: &str) -> Vec<(String, Vec<String>, u16)> {
    use std::collections::BTreeMap;

    let mut grouped: BTreeMap<(String, u16), Vec<String>> = BTreeMap::new();
    for line in raw.lines() {
        let mut parts = line.split('\t');
        let Some(name) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(ip_str) = parts.next().map(str::trim) else {
            continue;
        };
        let Some(port_str) = parts.next().map(str::trim) else {
            continue;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            continue;
        };
        if port == 0 {
            continue;
        }
        let addresses = grouped.entry((name.to_owned(), port)).or_default();
        addresses.push(ip_str.to_owned());
    }
    grouped
        .into_iter()
        .map(|((name, port), addresses)| (name, announced_addresses(addresses), port))
        .filter(|(_, addresses, _)| !addresses.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The second file of a name may replace the picker's first copy, which still waits to be sent.
    #[test]
    fn two_picked_files_of_one_name_stay_two_files() {
        let inbox = std::env::temp_dir().join(format!("nightjar-{}-Inbox", std::process::id()));
        std::fs::create_dir_all(&inbox).unwrap();
        let copy = inbox.join("video.mp4");
        let apart = [b"one", b"two"].map(|content| {
            std::fs::write(&copy, content).unwrap();
            let apart = keep_apart(copy.clone());
            assert_eq!(apart.file_name(), copy.file_name());
            assert!(!copy.exists() && apart.starts_with(&inbox));
            apart
        });
        assert_eq!(std::fs::read(&apart[0]).unwrap(), b"one");
        assert_eq!(std::fs::read(&apart[1]).unwrap(), b"two");
        let gone = inbox.join("gone.mp4");
        assert_eq!(
            keep_apart(gone.clone()),
            gone,
            "what cannot be moved stays where it is"
        );
        std::fs::remove_dir_all(inbox).unwrap();
    }

    #[test]
    fn a_touch_a_key_and_a_pointer_wake_the_screen_and_a_sensor_does_not() {
        use sdl3_sys::everything::*;
        for kind in [
            SDL_EVENT_WINDOW_RESIZED,
            SDL_EVENT_WINDOW_FOCUS_GAINED,
            SDL_EVENT_KEY_DOWN,
            SDL_EVENT_TEXT_INPUT,
            SDL_EVENT_MOUSE_MOTION,
            SDL_EVENT_MOUSE_WHEEL,
            SDL_EVENT_FINGER_DOWN,
            SDL_EVENT_FINGER_MOTION,
            SDL_EVENT_PEN_DOWN,
        ] {
            assert!(is_use(kind.0), "{:#x}", kind.0);
        }
        for kind in [
            SDL_EVENT_SENSOR_UPDATE,
            SDL_EVENT_JOYSTICK_BATTERY_UPDATED,
            SDL_EVENT_POLL_SENTINEL,
            SDL_EVENT_USER,
        ] {
            assert!(!is_use(kind.0), "{:#x}", kind.0);
        }
    }

    #[test]
    fn the_scanner_reports_a_code_a_refused_camera_and_nothing_when_closed() {
        assert_eq!(qr_scan(b"", 0), None);
        assert_eq!(qr_scan(b"hello", 0), Some(QrScan::Code("hello".into())));
        assert_eq!(qr_scan(b"", 1), Some(QrScan::NotAllowed));
        assert_eq!(qr_scan(b"", 2), Some(QrScan::NoCamera));
    }

    #[test]
    fn a_picked_file_a_closed_picker_and_no_picker_are_told_apart() {
        let names = [c"/tmp/Inbox/Spielstand \u{e4}.sav", c"/tmp/Inbox/b.txt"];
        let list = names.map(std::ffi::CStr::as_ptr);
        // SAFETY: two live strings, then none of them, then no list.
        unsafe {
            assert_eq!(
                picked_paths(list.as_ptr(), 2),
                Ok(vec![
                    "/tmp/Inbox/Spielstand \u{e4}.sav".into(),
                    "/tmp/Inbox/b.txt".into()
                ])
            );
            assert_eq!(picked_paths(list.as_ptr(), 0), Ok(Vec::new()));
            assert!(picked_paths(std::ptr::null(), 0).is_err());
        }
    }

    #[test]
    fn only_direct_uikit_finger_events_supply_a_live_touch() {
        use sdl3_sys::everything::*;
        let finger = |kind, touch_id, id| {
            let event = SDL_Event {
                tfinger: SDL_TouchFingerEvent {
                    r#type: kind,
                    touchID: touch_id,
                    fingerID: SDL_FingerID(id),
                    ..Default::default()
                },
            };
            // SAFETY: this is a live finger event. Extracting the ID never dereferences it.
            unsafe { delivered_finger(&event) }
        };
        for kind in [SDL_EVENT_FINGER_DOWN, SDL_EVENT_FINGER_MOTION] {
            assert_eq!(finger(kind, SDL_TouchID(1), 123), Some(123));
            assert_eq!(finger(kind, SDL_TouchID(1), 0), None);
            for source in [SDL_TouchID(2), SDL_MOUSE_TOUCHID, SDL_PEN_TOUCHID] {
                assert_eq!(finger(kind, source, 123), None);
            }
        }
        assert_eq!(finger(SDL_EVENT_FINGER_UP, SDL_TouchID(1), 123), None);
        let quit = SDL_Event {
            r#type: SDL_EVENT_QUIT.0,
        };
        // SAFETY: only the tag is read for a non-touch event.
        assert_eq!(unsafe { delivered_finger(&quit) }, None);
    }

    #[test]
    fn the_back_patch_has_the_property_asked_for_and_is_built_for_apple_tv() {
        let patch = include_str!("../../vendor/sdl3-src/patches/tvos-back-leaves.patch");
        assert!(patch.contains(&format!("\"{}\"", BACK_LEAVES.to_str().unwrap())));
        assert!(include_str!("../ios-deps.sh").contains("tvos-back-leaves.patch"));
        assert!(!include_str!("../macos-deps.sh").contains("tvos-back-leaves.patch"));
    }

    #[test]
    fn ios_audio_hint_is_read_without_activating_the_session() {
        let bridge = include_str!("ios_bridge.m");
        let body = bridge
            .split_once("bool nj_ios_secondary_audio_silenced(void) {")
            .unwrap()
            .1
            .split_once('}')
            .unwrap()
            .0;
        assert!(body.contains("AVAudioSession.sharedInstance.secondaryAudioShouldBeSilencedHint"));
        assert!(!body.contains("setActive"));
    }

    #[test]
    fn ios_audio_configure_gates_voice_chat_on_bluetooth_and_pins_builtin_mic() {
        let bridge = include_str!("ios_bridge.m").replace("\r\n", "\n");
        assert!(
            bridge.contains("(with_mic && allow_bluetooth)\n            ? AVAudioSessionModeVoiceChat\n            : AVAudioSessionModeDefault"),
            "ModeVoiceChat implicitly enables Bluetooth HFP and must only be used when allow_bluetooth is true"
        );
        assert!(bridge.contains("AVAudioSessionPortHeadsetMic"));
        assert!(bridge.contains("AVAudioSessionPortUSBAudio"));
        assert!(bridge.contains("AVAudioSessionPortBuiltInMic"));
        assert!(bridge.contains("[session setPreferredInput:builtin_mic error:&err]"));
        assert!(bridge.contains("[session setPreferredInput:nil error:&err]"));
        assert!(bridge.contains("AVAudioSessionRouteChangeNotification"));
        assert!(bridge.contains("AVAudioSessionMediaServicesWereResetNotification"));
        assert!(bridge.contains("g_audio_prefer_builtin_mic"));
        assert!(bridge.contains("UIBackgroundTaskIdentifier expired = my_task;"));
    }

    #[test]
    fn ios_touch_radius_returns_zero_on_simulator_so_palm_rejection_does_not_swallow_touches() {
        let bridge = include_str!("ios_bridge.m").replace("\r\n", "\n");
        let body = bridge
            .split_once("float nj_ios_touch_radius(void *touch) {")
            .expect("nj_ios_touch_radius missing")
            .1
            .split_once("\n}")
            .expect("nj_ios_touch_radius closing brace missing")
            .0;
        assert!(
            body.contains("#if TARGET_OS_SIMULATOR") && body.contains("return 0.0f;"),
            "simulator has no capacitive sensor and reports synthetic majorRadius > 32 pt"
        );
        assert!(
            body.contains("#else") && body.contains("live.majorRadius"),
            "real iOS devices must keep reading UITouch.majorRadius for palm rejection"
        );
    }

    #[test]
    fn bonjour_poll_lines_group_filter_loopback_and_prefer_ipv4() {
        let raw = concat!(
            "Gaming-PC\tfe80::1\t47989\n",
            "Gaming-PC\tfe80::2%en0\t47989\n",
            "Gaming-PC\tfe80::3%5\t47989\n",
            "Gaming-PC\t192.168.1.50\t47989\n",
            "Gaming-PC\t127.0.0.1\t47989\n",
            "Gaming-PC\t::1%lo0\t47989\n",
            "Gaming-PC\t192.168.1.50\t47989\n",
            "EmptyZone\tfe80::4%\t47989\n",
            "Ipv4Zone\t192.168.1.51%en0\t47989\n",
            "BadLine\tnot-an-ip\t47989\n",
            "ZeroPort\t192.168.1.60\t0\n",
        );
        let parsed = parse_bonjour_poll_lines(raw);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "Gaming-PC");
        assert_eq!(parsed[0].2, 47989);
        assert_eq!(
            parsed[0].1,
            ["192.168.1.50", "fe80::1", "fe80::2%en0", "fe80::3%5"]
        );
    }

    #[test]
    fn audio_session_tracker_avoids_overlapping_attempt_deactivation_and_leaks() {
        let mut tracker = AudioSessionTracker::default();
        // Attempt #1 starts.
        tracker.acquire();
        assert_eq!(tracker.active_holds, 1);
        // Attempt #1 is cancelled while worker still runs, and Attempt #2 starts immediately.
        tracker.acquire();
        assert_eq!(tracker.active_holds, 2);
        // Late worker / reaped Attempt #1 drops its hold: MUST NOT deactivate Attempt #2's session.
        assert!(!tracker.release());
        assert_eq!(tracker.active_holds, 1);
        // Attempt #2 finishes or is reaped: last hold drops -> deactivates cleanly.
        assert!(tracker.release());
        assert_eq!(tracker.active_holds, 0);
        // Redundant release never underflows or double-deactivates.
        assert!(!tracker.release());

        // Single cancelled/reaped attempt releases cleanly with no leak.
        tracker.acquire();
        assert_eq!(tracker.active_holds, 1);
        assert!(tracker.release());
        assert_eq!(tracker.active_holds, 0);
    }
}
