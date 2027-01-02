//! Desktop startup helpers: display mode/DPI queries, SDL initialization and hints,
//! GPU renderer selection, window/renderer creation and display tearing configuration.

use super::*;

pub(crate) mod external_display;

#[cfg(target_os = "linux")]
mod steam_overlay;

/// Now on the session clock (`nightjar_core::session::now_us`), in nanoseconds, the clock
/// `stream::phase::timing` reports vblanks on.
pub(crate) fn session_now_ns() -> i64 {
    i64::try_from(nightjar_core::session::now_us())
        .unwrap_or(i64::MAX / 1000)
        .saturating_mul(1000)
}

pub(crate) fn display_of(window: *mut SDL_Window) -> Display {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let ios_info = ios_bridge::display_info(ios_bridge::uikit_window(window));
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    let ios_info = None;
    let display = display_of_with_info(window, ios_info);
    #[cfg(target_os = "tvos")]
    let display = sdl::tv_display(display);
    display
}

/// Like [`display_of`], reusing an already-fetched [`ios_bridge::DisplayInfo`] to avoid redundant
/// per-frame ObjC main-thread queries on iOS.
pub(crate) fn display_of_with_info(
    window: *mut SDL_Window,
    ios_info: Option<ios_bridge::DisplayInfo>,
) -> Display {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        if let Some(info) = ios_info {
            let (mut w, mut h) = (0, 0);
            // SAFETY: live SDL window on the main thread.
            let density = unsafe {
                SDL_GetWindowSize(window, &mut w, &mut h);
                SDL_GetWindowPixelDensity(window)
            };
            let (width, height) = ios_window_pixels(&info, (w, h), density);
            let hz = if info.max_fps.is_finite() && info.max_fps > 0.0 {
                info.max_fps
            } else {
                60.0
            };
            return Display {
                width,
                height,
                refresh_hz: hz,
                refresh_reported: info.max_fps.is_finite() && info.max_fps > 0.0,
            };
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    let _ = ios_info;
    // SAFETY: a live window; the mode pointer is owned by SDL.
    unsafe {
        let id = SDL_GetDisplayForWindow(window);
        let mode = SDL_GetCurrentDisplayMode(id);
        if mode.is_null() {
            return display_from_mode(None, None);
        }
        let m = &*mode;
        let display = display_from_mode(
            Some((m.w, m.h, m.pixel_density, m.refresh_rate)),
            panel_pixels(id),
        );
        stream_types::below_notch(
            display,
            space_notch_rows(window, id, display.width, display.height),
        )
    }
}

/// The screen a stream starts at: the window's own oriented the way the stream will stand on
/// iPhone and full-screen iPad, and on an iPhone Duo always its inner one. With a monitor
/// connected to an iPhone or iPad that the start may use, that monitor.
pub(crate) fn stream_display_of(
    window: *mut SDL_Window,
    orientation: nightjar_policy::touch_modes::StreamOrientation,
) -> Display {
    if let Some(scene) = ios_bridge::monitor::for_next_stream(ios_bridge::uikit_window(window)) {
        return stream::display_of_monitor(&scene.monitor());
    }
    device_stream_display_of(window, orientation)
}

/// The device's own stream display (ignoring any connected monitor), oriented the way the stream
/// will stand on iPhone and full-screen iPad, and on an iPhone Duo always its inner screen.
pub(crate) fn device_stream_display_of(
    window: *mut SDL_Window,
    orientation: nightjar_policy::touch_modes::StreamOrientation,
) -> Display {
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    let ios_info = ios_bridge::display_info(ios_bridge::uikit_window(window));
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    let ios_info = None;
    let display = display_of_with_info(window, ios_info);
    #[cfg(target_os = "tvos")]
    let display = sdl::tv_display(display);
    let display = duo_inner(display);
    #[cfg(target_os = "ios")]
    let display = if ios_bridge::known_foldable() {
        display
    } else if let Some(info) = ios_info {
        let (width, height) = nightjar_policy::panel_follow::oriented_stream_size(
            (display.width, display.height),
            orientation,
            info.is_pad,
            info.fills_screen,
            false,
        );
        Display {
            width,
            height,
            ..display
        }
    } else {
        display
    };
    #[cfg(not(target_os = "ios"))]
    let _ = orientation;
    display
}

/// The pixels of iPhone Duo's inner screen, lying down, as iOS gives them (`nativeBounds`).
const DUO_INNER: (u32, u32) = (2670, 1878);

/// On an iPhone Duo, `display` at the size of the inner screen lying down, whichever screen is lit
/// and however the phone is held. One size for the whole stream lets the picture follow a fold at
/// once, scaled, where another size would take a new start. The outer screen and the pane above the
/// fold have nearly the same shape, so the bars beside the picture are thin. Other devices keep
/// `display`.
pub(crate) fn duo_inner(display: Display) -> Display {
    if ios_bridge::known_foldable() {
        Display {
            width: DUO_INNER.0,
            height: DUO_INNER.1,
            ..display
        }
    } else {
        display
    }
}

/// On an iPhone Duo, the pixel size of the screen the window stands on now (the window's own, as
/// [`display_of`] gives it); `None` on every other iPhone and iPad, which keep their behaviour,
/// and when UIKit has no answer.
#[cfg(target_os = "ios")]
pub(crate) fn ios_phone_panel(window: *mut SDL_Window) -> Option<(u32, u32)> {
    let ui_window = ios_bridge::uikit_window(window);
    if !ios_bridge::is_foldable(ui_window) {
        return None;
    }
    ios_bridge::window_turned(ui_window);
    if ios_bridge::match_screen_scale(ui_window) {
        eprintln!("nightjar: drawing at the scale of the screen now lit");
    }
    let info = ios_bridge::display_info(ui_window)?;
    if info.is_pad {
        return None;
    }
    let display = display_of_with_info(window, Some(info));
    Some((display.width, display.height))
}

/// Marks the HDR event [`follow_headroom`] sends (`data2`): only the renderer needs it, the display
/// is still the same one.
#[cfg(target_os = "ios")]
pub(crate) const HEADROOM_ONLY: i32 = 0x4844;

/// iPhone Duo: tells the renderer how much brighter than white the screen can go now. SDL reads it
/// once, when the app starts and no HDR is on the screen yet (1.2 of a possible 8), and maps every
/// HDR picture into that: white at little more than half its brightness, and flat highlights.
#[cfg(target_os = "ios")]
pub(crate) fn follow_headroom(window: *mut SDL_Window, info: &ios_bridge::DisplayInfo) {
    thread_local!(static LOOKED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) });
    if !ios_bridge::known_foldable()
        || LOOKED
            .get()
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(100))
    {
        return;
    }
    LOOKED.set(Some(std::time::Instant::now()));
    // Use this frame's display sample, including the latest headroom.
    // SAFETY: live SDL window on the main thread.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        let drawn = SDL_GetFloatProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT, 1.0);
        let Some(headroom) =
            nightjar_policy::panel_follow::headroom_to_draw(drawn, info.edr_current)
        else {
            return;
        };
        SDL_SetFloatProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT, headroom);
        SDL_SetBooleanProperty(props, SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN, true);
        sdl::window_hdr_written(window, HEADROOM_ONLY);
        // One line for each clear change: a brightness ramp passes through many small steps.
        thread_local!(static LOGGED: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) });
        if !(0.75..1.33).contains(&(headroom / LOGGED.get())) {
            LOGGED.set(headroom);
            eprintln!(
                "nightjar: HDR headroom {headroom:.2} of {:.2} (drawn for {drawn:.2} before)",
                info.edr_potential
            );
        }
    }
}

/// Captures live safe-area insets, soft keyboard height, and phone/tablet form factor for egui.
/// Only the launcher reserves room for a rail. Use the same window size for it and the form.
pub(crate) fn mobile_context_with_info(
    window: *mut SDL_Window,
    zoom: f32,
    ios_info: Option<ios_bridge::DisplayInfo>,
    launcher_rail_right: Option<bool>,
) -> ui::safe_area::MobileContext {
    if !cfg!(any(target_os = "ios", target_os = "tvos")) {
        let _ = (window, zoom, ios_info);
        return ui::safe_area::MobileContext::default();
    }
    let zoom = zoom.max(0.1);
    let (mut w, mut h) = (0, 0);
    // SAFETY: live SDL window on the main thread.
    unsafe { SDL_GetWindowSize(window, &mut w, &mut h) };
    let safe_pt = match ios_info {
        Some(i) => stream::mobile_runtime::SafeInsets {
            top: i.safe_top.max(0.0),
            bottom: i.safe_bottom.max(0.0),
            left: i.safe_left.max(0.0),
            right: i.safe_right.max(0.0),
        },
        // SAFETY: live SDL window on the main thread.
        None => unsafe { stream::mobile_runtime::SafeInsets::of_window(window) },
    };
    let is_pad = ios_info.is_some_and(|i| i.is_pad);
    let kb_pt = ios_bridge::keyboard_height().max(0.0);
    let width_pt = (w.max(1) as f32) / zoom;
    let height_pt = (h.max(1) as f32) / zoom;
    let mobile = ui::safe_area::MobileContext {
        safe: ui::safe_area::SafeAreaInsets {
            top: safe_pt.top / zoom,
            bottom: safe_pt.bottom / zoom,
            left: safe_pt.left / zoom,
            right: safe_pt.right / zoom,
        },
        keyboard_bottom: kb_pt / zoom,
        // tvOS: a TV at couch distance, driven by the Siri Remote or a controller.
        form: if cfg!(target_os = "tvos") {
            nightjar_policy::viewport_scale::FormFactor::Tv
        } else {
            ui::safe_area::classify_form_factor(true, is_pad, width_pt, height_pt)
        },
        touch_device: !cfg!(target_os = "tvos"),
        // The launcher's own: it knows what the player last used.
        finger: false,
        clicked: false,
        duo: duo_layout(window, zoom),
    };
    match launcher_rail_right {
        Some(right) => mobile.with_rail_room(egui::vec2(width_pt, height_pt), right),
        None => mobile,
    }
}

/// What iPhone Duo's own layouts need, in egui points; `None` on every other device, which keeps its
/// layout.
fn duo_layout(window: *mut SDL_Window, zoom: f32) -> Option<ui::safe_area::Duo> {
    let ui_window = ios_bridge::uikit_window(window);
    ios_bridge::is_foldable(ui_window).then(|| ui::safe_area::Duo {
        zoom,
        fold: ios_bridge::fold_division(ui_window).map(|f| {
            egui::Rect::from_min_size(egui::pos2(f.x, f.y) / zoom, egui::vec2(f.w, f.h) / zoom)
        }),
        // The launcher's: set with the rail's room (`with_rail_room`).
        rail_right: false,
        shares_screen: false,
    })
}

/// Cache for macOS native panel pixels and camera-notch rows, invalidated on display
/// reconfiguration, clamshell changes, and external-monitor hotplug.
#[cfg(target_os = "macos")]
static MAC_DISPLAY_CACHE: std::sync::Mutex<mac_display::DisplayMetricsCache> =
    std::sync::Mutex::new(mac_display::DisplayMetricsCache::new());

/// Drops cached macOS native panel pixels and camera-notch rows so the next display query
/// reflects reconfigured modes, clamshell transitions, or hotplugged external displays.
#[cfg(target_os = "macos")]
pub(crate) fn invalidate_mac_display_caches() {
    MAC_DISPLAY_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .invalidate();
}

/// macOS with Own Space (`sdl::fullscreen_spaces_on`): the rows of the window's panel, `height`
/// pixels tall, beside a MacBook's camera notch (`mac_display::notch_rows`). The stream's
/// fullscreen Space stops below them, so Native leaves them out. 0 without Own Space, where
/// Borderless is SDL's own fullscreen over the whole panel. Cached per display until
/// [`invalidate_mac_display_caches`] runs on display reconfiguration or hotplug.
#[cfg(target_os = "macos")]
pub(crate) fn space_notch_rows(
    window: *mut SDL_Window,
    id: SDL_DisplayID,
    width: u32,
    height: u32,
) -> u32 {
    if !sdl::fullscreen_spaces_on() {
        return 0;
    }
    let generation = {
        let cache = MAC_DISPLAY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rows) = cache.notch_rows(id.0, width, height) {
            return rows;
        }
        cache.generation()
    };
    let mut bounds = SDL_Rect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    // SAFETY: a display query with a valid out-pointer; SDL's live window, on the main thread.
    let (window_display, top) = unsafe {
        if !SDL_GetDisplayBounds(id, &mut bounds) {
            return 0;
        }
        let window_display = SDL_GetDisplayForWindow(window);
        let top = mac_display::notch_points(SDL_GetPointerProperty(
            SDL_GetWindowProperties(window),
            SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
            std::ptr::null_mut(),
        ));
        (window_display, top)
    };
    // Not kept without a screen to read, or if the window is transiently on a different display
    // during hotplug: the next call asks again once the display settles.
    let Some(top) = top else { return 0 };
    let safe_rows = mac_display::notch_rows(top, f64::from(bounds.h), height);
    let rows = if safe_rows > 0 {
        let modes = sdl::display_middle(id)
            .map(|(x, y)| mac_display::modes_at(x, y))
            .unwrap_or_default();
        mac_display::notch_rows_for_modes(&modes, (width, height), safe_rows)
    } else {
        0
    };
    if window_display == id {
        let mut cache = MAC_DISPLAY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache.generation() == generation {
            cache.set_notch_rows(id.0, width, height, rows);
        }
    }
    rows
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn space_notch_rows(_: *mut SDL_Window, _: SDL_DisplayID, _: u32, _: u32) -> u32 {
    0
}

/// macOS: the panel's own size in pixels, from its native mode (`mac_display::native_pixels`),
/// cached per display until [`invalidate_mac_display_caches`] runs on reconfiguration or hotplug.
/// SDL's mode there is the desktop's backing store, which a scaled mode makes larger than the
/// panel. None elsewhere, and on a Mac whose display lists no native mode: SDL's mode is used then.
#[cfg(target_os = "macos")]
pub(crate) fn panel_pixels(id: SDL_DisplayID) -> Option<(u32, u32)> {
    let generation = {
        let cache = MAC_DISPLAY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pixels) = cache.panel_pixels(id.0) {
            return pixels;
        }
        cache.generation()
    };
    // None from display_middle is not kept: the next call asks again.
    let (x, y) = sdl::display_middle(id)?;
    let pixels = mac_display::native_pixels(&mac_display::modes_at(x, y));
    let mut cache = MAC_DISPLAY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.generation() == generation {
        cache.set_panel_pixels(id.0, pixels);
    }
    pixels
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn panel_pixels(_: SDL_DisplayID) -> Option<(u32, u32)> {
    None
}

/// The screen the window is on, for the profile kept for it (`Profiles::screen`): SDL's name for
/// the display, which it reads from the monitor (EDID on Windows and Linux, the system's name for
/// it on macOS) and which stays that monitor's on any port and after a restart. None when SDL
/// gives no name.
pub(crate) fn screen_of(window: *mut SDL_Window) -> Option<config::DisplayMatcher> {
    // SAFETY: a live window; the name is owned by SDL and copied before the next SDL call.
    let name = unsafe {
        let name = SDL_GetDisplayName(SDL_GetDisplayForWindow(window));
        if name.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr(name)
            .to_string_lossy()
            .into_owned()
    };
    config::DisplayMatcher::new(&name, &name)
}

/// Whether the window now stands on another display, or its display arrangement/mode changed
/// (including external-monitor hotplug, clamshell transitions, and desktop refresh/resolution edits).
pub(crate) fn another_display(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_WINDOW_DISPLAY_CHANGED
            | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
            | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
            | SDL_EVENT_DISPLAY_ADDED
            | SDL_EVENT_DISPLAY_REMOVED
            | SDL_EVENT_DISPLAY_MOVED
    )
}

/// Whether a display event can invalidate cached macOS panel pixels, camera-notch rows, or
/// refresh/EDR telemetry (hotplug, clamshell, scaling, usable-bounds, HDR, or color-profile shifts).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mac_display_reconfigured(kind: SDL_EventType) -> bool {
    another_display(kind)
        || matches!(
            kind,
            SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
                | SDL_EVENT_WINDOW_HDR_STATE_CHANGED
                | SDL_EVENT_WINDOW_ICCPROF_CHANGED
                | SDL_EVENT_DISPLAY_CONTENT_SCALE_CHANGED
                | SDL_EVENT_DISPLAY_USABLE_BOUNDS_CHANGED
                | SDL_EVENT_DISPLAY_ORIENTATION
        )
}

/// Whether the window's display may now have other colors: another display, another mode, or
/// another color profile chosen for the same one.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn other_display_colors(kind: SDL_EventType) -> bool {
    another_display(kind) || kind == SDL_EVENT_WINDOW_ICCPROF_CHANGED
}

/// The display from SDL's current mode (width, height, pixel density, refresh rate), if it gave
/// one, with the panel's own size (`panel_pixels`) in place of the mode's where it is known.
/// Without a mode or a refresh rate, pacing assumes 1920x1080 at 60 Hz, but the rate is not
/// marked reported, so the overlay does not judge frames against a guess.
pub(crate) fn display_from_mode(
    mode: Option<(i32, i32, f32, f32)>,
    panel: Option<(u32, u32)>,
) -> Display {
    let Some((w, h, pixel_density, refresh_rate)) = mode else {
        return Display {
            width: 1920,
            height: 1080,
            refresh_hz: 60.0,
            refresh_reported: false,
        };
    };
    let (width, height) = panel.unwrap_or_else(|| mode_pixels(w, h, pixel_density));
    let reported = refresh_rate.is_finite() && refresh_rate > 0.0;
    Display {
        width,
        height,
        refresh_hz: if reported { refresh_rate } else { 60.0 },
        refresh_reported: reported,
    }
}

/// A display mode's size in pixels. SDL 3 gives a mode's size in its own units and
/// `pixel_density` turns them into pixels: Windows (per-monitor DPI aware, which SDL declares)
/// and X11 give pixels at density 1 whatever the desktop scaling, Wayland and macOS give points
/// and the scale. On macOS that is the backing store, the panel's size only at the default
/// scaled mode (`panel_pixels`). The display's scaling (`SDL_GetDisplayContentScale`) is not part
/// of it.
pub(crate) fn mode_pixels(w: i32, h: i32, pixel_density: f32) -> (u32, u32) {
    let density = if pixel_density > 0.0 {
        pixel_density
    } else {
        1.0
    };
    let pixels = |points: i32| (points.max(0) as f32 * density).round() as u32;
    (pixels(w), pixels(h))
}

/// The pixels of an iPhone's, iPad's or Apple TV's screen that `window` (in points, `density`
/// pixels each) stands on. An iPad window that fills the screen gets the panel's own size: with
/// Display Zoom on More Space the density is no whole number, and whole points times it can miss
/// the panel by a pixel. Every other window gets that product, and one without a size yet the
/// panel's.
#[cfg(any(target_os = "ios", target_os = "tvos", test))]
pub(crate) fn ios_window_pixels(
    info: &ios_bridge::DisplayInfo,
    window: (i32, i32),
    density: f32,
) -> (u32, u32) {
    if info.is_pad && info.fills_screen && info.native_width > 0 && info.native_height > 0 {
        return (info.native_width, info.native_height);
    }
    let (w, h) = window;
    if w > 0 && h > 0 {
        let scale = if density > 0.0 {
            density
        } else {
            info.scale.max(1.0)
        };
        return (
            (w as f32 * scale).round() as u32,
            (h as f32 * scale).round() as u32,
        );
    }
    (info.native_width.max(1), info.native_height.max(1))
}

/// The refresh rate exclusive fullscreen asks the display for. With VRR the display's top rate
/// (`modes`: the refresh rates of its fullscreen modes), whatever the desktop runs at: the mode
/// closest to it at the stream's size is that size's fastest, the panel follows the frames up to
/// it, and a mode at the stream's rate would cap the range (a 60 fps stream would put a 240 Hz
/// panel at 60 Hz). Without VRR the stream's rate, so each frame gets whole refreshes.
pub(crate) fn fullscreen_refresh_hz(vrr: bool, modes: &[f32], stream_fps: i32) -> f32 {
    let top = modes.iter().copied().fold(0.0, f32::max);
    if vrr && top > 0.0 {
        top
    } else {
        stream_fps as f32
    }
}

/// The refresh rates of a display's fullscreen modes, empty when SDL has none.
pub(crate) fn mode_refresh_rates(id: SDL_DisplayID) -> Vec<f32> {
    fullscreen_modes(id)
        .iter()
        .map(|mode| mode.refresh_hz)
        .collect()
}

/// A display's fullscreen modes in SDL's order, empty when SDL has none.
pub(crate) fn fullscreen_modes(id: SDL_DisplayID) -> Vec<ui::FullscreenMode> {
    let mut count = 0;
    // SAFETY: SDL allocates the list of mode pointers, which is read here and then freed.
    unsafe {
        let modes = SDL_GetFullscreenDisplayModes(id, &mut count);
        if modes.is_null() {
            return Vec::new();
        }
        let list = (0..count.max(0) as usize)
            .filter_map(|i| {
                (*modes.add(i)).as_ref().map(|mode| ui::FullscreenMode {
                    w: mode.w,
                    h: mode.h,
                    refresh_hz: mode.refresh_rate,
                    bytes_per_pixel: SDL_BYTESPERPIXEL(mode.format),
                })
            })
            .collect();
        SDL_free(modes.cast());
        list
    }
}

/// What the display reported, for the log: the stream's "native" resolution comes from it.
pub(crate) fn log_display(window: *mut SDL_Window, display: Display) {
    // SAFETY: a live window; the mode pointer is owned by SDL.
    let (mode, scale, id) = unsafe {
        let id = SDL_GetDisplayForWindow(window);
        let mode = SDL_GetCurrentDisplayMode(id)
            .as_ref()
            .map(|m| (m.w, m.h, m.pixel_density));
        (mode, SDL_GetDisplayContentScale(id), id)
    };
    let mode = mode.map_or("no mode".to_owned(), |(w, h, d)| {
        format!("mode {w}x{h} at density {d}")
    });
    // Where a Mac's size came from: its native mode, or SDL's mode when none is listed.
    let panel = match (cfg!(target_os = "macos"), panel_pixels(id)) {
        (false, _) => String::new(),
        (true, Some((w, h))) => format!(", native mode {w}x{h}"),
        (true, None) => ", no native mode listed".to_owned(),
    };
    // Own Space's Native stops below a MacBook's notch (`space_notch_rows`).
    let notch = match panel_pixels(id)
        .filter(|&(w, h)| space_notch_rows(window, id, w, h) > 0)
        .map(|(_, h)| h.saturating_sub(display.height))
    {
        Some(rows) if rows > 0 => format!(", {rows} rows beside the notch left out for Own Space"),
        _ => String::new(),
    };
    eprintln!(
        "nightjar: display {}x{}@{} ({mode}, scaling {scale}{panel}{notch})",
        display.width, display.height, display.refresh_hz
    );
}

/// When this process entered `main`, for the launch line.
pub(crate) static LAUNCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// The events after which the window has to be drawn even if egui paints the same: it moved, was
/// resized, exposed or restored, or the renderer lost what it held.
pub(crate) fn window_needs_a_frame(kind: SDL_EventType) -> bool {
    (SDL_EVENT_WINDOW_FIRST.0..=SDL_EVENT_WINDOW_LAST.0).contains(&kind.0)
        || matches!(
            kind,
            SDL_EVENT_RENDER_TARGETS_RESET
                | SDL_EVENT_RENDER_DEVICE_RESET
                | SDL_EVENT_RENDER_DEVICE_LOST
        )
}

/// The launch line, once: the launcher's first frame is on the screen.
pub(crate) fn first_frame_line(
    already: &std::sync::atomic::AtomicBool,
    since: Option<std::time::Duration>,
) -> Option<String> {
    let since = since?;
    (!already.swap(true, std::sync::atomic::Ordering::Relaxed))
        .then(|| format!("nightjar: launch to first frame {} ms", since.as_millis()))
}

pub(crate) fn message_box(flags: SDL_MessageBoxFlags, text: &str) {
    let text = std::ffi::CString::new(text).unwrap_or_default();
    // SAFETY: NUL-terminated strings; a null parent window is allowed.
    unsafe {
        SDL_ShowSimpleMessageBox(
            flags,
            c"Nightjar".as_ptr(),
            text.as_ptr(),
            std::ptr::null_mut(),
        )
    };
}

/// A Wayland window learns its HDR state after it is mapped: the log says when, launcher or stream.
pub(crate) fn log_window_hdr(event: &SDL_Event) {
    static LAST: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);
    // SAFETY: union members read by event type.
    unsafe {
        if SDL_EventType(event.r#type) == SDL_EVENT_WINDOW_HDR_STATE_CHANGED
            && LAST.swap(event.window.data1, std::sync::atomic::Ordering::Relaxed)
                != event.window.data1
        {
            eprintln!(
                "nightjar: the compositor reports window HDR {} ({})",
                if event.window.data1 != 0 { "on" } else { "off" },
                sdl::window_hdr_levels(event.window.windowID)
            );
        }
    }
}

pub(crate) fn blend_title_bar(window: *mut SDL_Window, bg: egui::Color32, fg: egui::Color32) {
    sdl::blend_title_bar(window, [bg.r(), bg.g(), bg.b()], [fg.r(), fg.g(), fg.b()]);
}

/// Whether fullscreen entry must be deferred until after `SDL_ShowWindow`.
/// On macOS, creating a window with `SDL_WINDOW_HIDDEN | SDL_WINDOW_FULLSCREEN` triggers an
/// SDL3/Cocoa startup race that breaks initial fullscreen and window management (nightjar#289):
/// create the hidden window in windowed mode, show it, and then enter desktop fullscreen.
pub(crate) fn defer_fullscreen_until_shown(is_macos: bool, start_fullscreen: bool) -> bool {
    is_macos && start_fullscreen
}

/// The launcher window's flags passed to `SDL_CreateWindow` (handheld.rs), omitting
/// `SDL_WINDOW_FULLSCREEN` when fullscreen entry is deferred until after `SDL_ShowWindow`.
pub(crate) fn create_window_flags(
    start: handheld::StartWindow,
    defer_fullscreen: bool,
) -> SDL_WindowFlags {
    SDL_WINDOW_RESIZABLE
        | SDL_WINDOW_HIGH_PIXEL_DENSITY
        | SDL_WINDOW_HIDDEN
        | if start.fullscreen && !defer_fullscreen {
            SDL_WINDOW_FULLSCREEN
        } else {
            SDL_WindowFlags(0)
        }
        | if start.borderless {
            SDL_WINDOW_BORDERLESS
        } else {
            SDL_WindowFlags(0)
        }
}

/// Shows the newly created launcher window, then enters desktop fullscreen when fullscreen was
/// deferred to avoid the SDL3/Cocoa `SDL_WINDOW_HIDDEN | SDL_WINDOW_FULLSCREEN` startup race.
pub(crate) fn show_window(window: *mut SDL_Window, defer_fullscreen: bool) {
    // SAFETY: a live window, on the main thread.
    unsafe {
        SDL_ShowWindow(window);
        if defer_fullscreen {
            SDL_SetWindowFullscreenMode(window, std::ptr::null());
            SDL_SetWindowFullscreen(window, true);
        }
    }
}

/// The launcher window and renderer created at startup.
pub(crate) struct OpenedWindow {
    pub(crate) window: *mut SDL_Window,
    pub(crate) renderer: *mut SDL_Renderer,
    pub(crate) wake_event: u32,
    pub(crate) launcher_mode: WindowMode,
    pub(crate) defer_fullscreen: bool,
}

/// Deduplicates repeated PyroWave GPU probe failure log lines while Settings is open.
pub(crate) fn should_log_pyrowave_probe_error(
    last: &mut Option<(bool, String)>,
    ten_bit: bool,
    reason: &str,
) -> bool {
    let unchanged = last
        .as_ref()
        .is_some_and(|(prev_bit, prev_reason)| *prev_bit == ten_bit && prev_reason == reason);
    if unchanged {
        return false;
    }
    *last = Some((ten_bit, reason.to_owned()));
    true
}

fn log_pyrowave_probe_error(ten_bit: bool, reason: &str) {
    static LAST: std::sync::Mutex<Option<(bool, String)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if should_log_pyrowave_probe_error(&mut last, ten_bit, reason) {
        eprintln!(
            "nightjar: pyrowave: GPU probe failed ({}): {reason}",
            if ten_bit { "10-bit" } else { "8-bit" }
        );
    }
}

/// Converts Unix UTC seconds to the local calendar day index since 1970-01-01.
pub(crate) fn local_day(secs: u64) -> i64 {
    i64::try_from(secs)
        .unwrap_or(0)
        .saturating_add(utc_offset(secs))
        .div_euclid(86_400)
}

/// How far the local time is ahead of UTC at `secs` (Unix), in seconds; 0 where the system cannot say.
pub(crate) fn utc_offset(secs: u64) -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
        let ticks = secs
            .saturating_mul(10_000_000)
            .saturating_add(116_444_736_000_000_000);
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut local = FILETIME::default();
        // SAFETY: valid pointers to local structs filled by Win32 time conversion.
        if unsafe { FileTimeToLocalFileTime(&ft, &mut local) }.is_ok() {
            let local = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
            return (local as i64).wrapping_sub(ticks as i64) / 10_000_000;
        }
    }
    // Unix (Linux and Apple systems): `localtime_r` says the offset with the local time, in a
    // number that is shorter on 32-bit systems.
    #[cfg(unix)]
    #[allow(clippy::useless_conversion)]
    {
        if let Ok(t) = libc::time_t::try_from(secs) {
            // SAFETY: zeroed `libc::tm` written by thread-safe POSIX `localtime_r`.
            let mut tm: libc::tm = unsafe { std::mem::zeroed() };
            if !unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
                return i64::from(tm.tm_gmtoff);
            }
        }
    }
    0
}

/// tvOS can empty Library/Caches. The pairing key, the hosts' Internet Play rendezvous secrets
/// and the PIN lock belong in the Keychain. Only bounded preferences go into NSUserDefaults.
#[cfg(target_os = "tvos")]
mod tvos_backup {
    use super::ios_bridge::{self, Stored};

    fn place(name: &str) -> Stored {
        if crate::tv_pin::uses_keychain(name) {
            Stored::Keychain
        } else {
            Stored::Defaults
        }
    }

    pub(super) fn save(name: &str, bytes: &[u8]) -> bool {
        let place = place(name);
        // Keep the combined preferences below tvOS's 512 KiB warning threshold.
        if place == Stored::Defaults && bytes.len() > 64 * 1024 {
            return false;
        }
        ios_bridge::stored_write(place, name, bytes)
    }

    pub(super) fn load(name: &str) -> std::io::Result<Option<Vec<u8>>> {
        ios_bridge::stored_read(place(name), name)
    }

    pub(super) fn remove(name: &str) -> bool {
        match place(name) {
            Stored::Keychain => crate::tv_pin::keychain_delete(name),
            Stored::Defaults => true,
        }
    }
}

/// Registers crate-level callback hooks before SDL and the UI initialize.
pub(crate) fn register_hooks() {
    #[cfg(target_os = "tvos")]
    {
        config::set_backup(config::Backup {
            save: tvos_backup::save,
            load: tvos_backup::load,
            remove: tvos_backup::remove,
        });
        nightjar_core::hosts::io::set_backup_on_save(config::back_up_copy);
        nightjar_core::hosts::io::set_backup_on_remove(config::remove_backed_up_copy);
    }
    nightjar_desktop_config::register_internet_hook(private_networks::setting_changed);
    shortcuts_runtime::register_hooks();
    platform_hooks::register(platform_hooks::PlatformHooks {
        pyrowave_probe: |device, ten_bit, auto_renderer| {
            let result = stream::pyrowave_mode::settings_probe_with_auto(
                device as *mut std::ffi::c_void,
                ten_bit,
                auto_renderer,
            );
            if let Some(Err(ref reason)) = result {
                log_pyrowave_probe_error(ten_bit, reason);
            }
            result
        },
        enhance_probe: |device| {
            stream::enhance::settings_probe(device as *mut std::ffi::c_void)
                .map(|cap| cap.is_some())
        },
        metalfx_supported: stream::metalfx_supported,
        offers_714: stream::offers_714,
        audio_playback_devices: stream::audio_playback_devices,
        audio_recording_devices: stream::audio_recording_devices,
        audio_recording_channels: |device| {
            stream::audio_recording_channels(device)
                .into_iter()
                .map(
                    |ch| nightjar_desktop_ui::platform_hooks::AudioInputChannel {
                        index: ch.index,
                        name: ch.name,
                        label: ch.label,
                        loopback: ch.is_loopback,
                    },
                )
                .collect()
        },
        self_update_checks: || self_update::current().checks(),
        installed_by: || self_update::installed_by().map(|package| (package.name, package.command)),
        kms_active: kms::active,
        fills_screen: handheld::fills_screen,
        fullscreen_spaces: sdl::fullscreen_spaces_on,
        gpu_pair: || {
            #[cfg(windows)]
            {
                gpu_adapters::gpus()
                    .map(|g| (g.power_saving.name.clone(), g.high_performance.name.clone()))
            }
            #[cfg(not(windows))]
            {
                None
            }
        },
        sound_period: stream::sound_period_offered,
        launched_in_steam: gamepad::launched_in_steam,
        amd_graphics: || {
            #[cfg(target_os = "linux")]
            {
                stream::amd_graphics()
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        },
        amd_stable_clocks: || {
            #[cfg(target_os = "linux")]
            {
                stream::amd_stable_clocks_offered()
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        },
        video_driver: || {
            #[cfg(target_os = "linux")]
            {
                sdl::video_driver()
            }
            #[cfg(not(target_os = "linux"))]
            {
                String::new()
            }
        },
        local_day,
        copy_text: sdl::copy_text,
        #[cfg(target_os = "ios")]
        game_sheet: |id, title, labels, cancel| {
            use crate::ios_bridge::launcher::{Menu, game_sheet};
            Some(match game_sheet(id, title, labels, cancel)? {
                Menu::Open => crate::ui::MenuOutcome::Open,
                Menu::Dismissed => crate::ui::MenuOutcome::Dismissed,
                Menu::Chosen(n) => crate::ui::MenuOutcome::Chosen(n),
            })
        },
        reduces_motion: font_loader::os_reduces_motion,
        conn_test_start: conn_test::start,
        pin_store: Some(pin_clock::open_store),
        font_loader: Some((
            font_loader::system_fonts,
            font_loader::is_usable_outline_face,
        )),
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        first_letters: font_loader::first_letters,
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        first_letters: |_| None,
        // Without HDR the page shows its preview and says so.
        hdr_calibration_supported: || true,
        tv_root: || nightjar_desktop_ui::platform_hooks::TvRoot::NotThisApp,
    });
}

/// Decodes raw bytes of `NIGHTJAR_FLATPAK_SAVED_PRELOAD` set by `nightjar-gamescope-launcher.sh`:
/// empty means `LD_PRELOAD` was originally unset (`Some(None)`); `b"x<val>"` means `LD_PRELOAD`
/// held `<val>` (`Some(Some("<val>"))`). Anything else leaves `LD_PRELOAD` untouched.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn decode_saved_flatpak_preload_bytes(saved: &[u8]) -> Option<Option<&[u8]>> {
    if saved.is_empty() {
        Some(None)
    } else {
        saved.strip_prefix(b"x").map(Some)
    }
}

/// UTF-8 helper around [`decode_saved_flatpak_preload_bytes`] for unit tests.
#[cfg(test)]
pub(crate) fn decode_saved_flatpak_preload(saved: Option<&str>) -> Option<Option<&str>> {
    match decode_saved_flatpak_preload_bytes(saved?.as_bytes())? {
        None => Some(None),
        Some(bytes) => std::str::from_utf8(bytes).ok().map(Some),
    }
}

/// Sets process environment variables inspected by gamescope's WSI layer and Mesa before
/// `logpipe::start` spawns threads (`std::env::set_var` is only sound while single-threaded on
/// POSIX). Returns diagnostic lines to print once the log pipe is open.
pub(crate) fn prepare_process_env() -> Vec<String> {
    let mut notes = Vec::new();
    #[cfg(target_os = "linux")]
    steam_overlay::prepare(&mut notes);
    // Restore the original LD_PRELOAD if the Flatpak SteamOS Gamescope launcher preloaded the
    // host C++ runtime solely for this process, so child processes never inherit it.
    #[cfg(target_os = "linux")]
    if let Some(saved) = std::env::var_os("NIGHTJAR_FLATPAK_SAVED_PRELOAD") {
        use std::os::unix::ffi::OsStrExt as _;
        // SAFETY: called in `main` before `logpipe::start` or any other thread spawns.
        unsafe {
            match decode_saved_flatpak_preload_bytes(saved.as_bytes()) {
                Some(Some(prev)) => {
                    std::env::set_var("LD_PRELOAD", std::ffi::OsStr::from_bytes(prev))
                }
                Some(None) => std::env::remove_var("LD_PRELOAD"),
                None => {}
            }
            std::env::remove_var("NIGHTJAR_FLATPAK_SAVED_PRELOAD");
        }
        notes.push(
            "nightjar: flatpak: restored LD_PRELOAD after host Gamescope WSI C++ preload"
                .to_owned(),
        );
    }
    // Before Vulkan loads: gamescope's layer without its socket would block the swapchain.
    if handheld::gamescope() {
        let socket = handheld::gamescope_socket(
            std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
            std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").as_deref(),
        );
        if handheld::gamescope_layer_off(socket.as_deref(), std::path::Path::exists) {
            notes.push(format!(
                "nightjar: gamescope: its socket {} is not reachable here, so gamescope's Vulkan layer is off (DISABLE_GAMESCOPE_WSI=1) and the output is SDR",
                socket.unwrap_or_default().display()
            ));
            // SAFETY: called in `main` before `logpipe::start` or any other thread spawns.
            unsafe { std::env::set_var("DISABLE_GAMESCOPE_WSI", "1") };
        }
    }
    // Before SDL, VAAPI or Vulkan load Mesa.
    #[cfg(target_os = "linux")]
    {
        let setting = saved_amd_low_latency_decode();
        let has_battery = amd_decode::system_has_battery();
        let get = |name: &str| std::env::var(name).ok();
        notes.push(amd_decode_note(
            setting,
            get("NIGHTJAR_AMD_LOW_LATENCY_DECODE").as_deref(),
            has_battery,
            get("AMD_DEBUG").as_deref(),
            get("R600_DEBUG").as_deref(),
            get("RADV_PERFTEST").as_deref(),
        ));
        amd_decode::request_with(setting, has_battery);
    }
    notes
}

/// Reads `amd_low_latency_decode` directly from saved `settings.json` without creating folders or
/// touching backup state (called in `prepare_process_env` before `logpipe::start` and `apply_pending`).
#[cfg(target_os = "linux")]
pub(crate) fn saved_amd_low_latency_decode() -> config::AmdLowLatencyDecode {
    let Ok(dir) = config::config_dir() else {
        return config::AmdLowLatencyDecode::default();
    };
    saved_amd_low_latency_decode_in(&dir)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn saved_amd_low_latency_decode_in(
    dir: &std::path::Path,
) -> config::AmdLowLatencyDecode {
    #[derive(serde::Deserialize)]
    struct SavedAmdDecode {
        #[serde(default)]
        amd_low_latency_decode: config::AmdLowLatencyDecode,
    }
    let Ok(text) = std::fs::read_to_string(dir.join("settings.json")) else {
        return config::AmdLowLatencyDecode::default();
    };
    serde_json::from_str::<SavedAmdDecode>(&text)
        .map(|saved| saved.amd_low_latency_decode)
        .unwrap_or_default()
}

/// Formats the AMD low-latency decode environment note before Mesa loads so `main` can write it
/// once `logpipe` captures stderr.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn amd_decode_note(
    setting: config::AmdLowLatencyDecode,
    switch: Option<&str>,
    has_battery: bool,
    amd_debug: Option<&str>,
    r600_debug: Option<&str>,
    radv_perftest: Option<&str>,
) -> String {
    match amd_decode::decide(
        setting,
        switch,
        has_battery,
        amd_debug,
        r600_debug,
        radv_perftest,
    ) {
        amd_decode::Decision::Enable {
            amd_debug: amd,
            radv_perftest: radv,
            reason,
        } => format!(
            "nightjar: AMD low-latency decode asked for ({reason}): AMD_DEBUG={amd} RADV_PERFTEST={radv} (Mesa drivers with lowlatencydec use it)"
        ),
        amd_decode::Decision::Skip { reason } => {
            format!("nightjar: AMD low-latency decode not asked for ({reason})")
        }
    }
}

/// The `.app` bundle holding `exe` when `exe` sits at `<Name>.app/Contents/MacOS/<bin>`.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn app_bundle_for(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe
        .parent()
        .filter(|p| p.file_name() == Some(std::ffi::OsStr::new("MacOS")))?;
    let contents = macos
        .parent()
        .filter(|p| p.file_name() == Some(std::ffi::OsStr::new("Contents")))?;
    let bundle = contents
        .parent()
        .filter(|p| p.extension() == Some(std::ffi::OsStr::new("app")))?;
    Some(bundle.to_path_buf())
}

/// Shell snippet that waits for the dying PID (`$1`, up to 15 s) and relaunches `$2`.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn relaunch_script(is_bundle: bool) -> &'static str {
    if is_bundle {
        r#"i=0; while kill -0 "$1" 2>/dev/null; do [ "$i" -ge 150 ] && exit 0; i=$((i + 1)); sleep 0.1; done; exec /usr/bin/open -n "$2""#
    } else {
        r#"i=0; while kill -0 "$1" 2>/dev/null; do [ "$i" -ge 150 ] && exit 0; i=$((i + 1)); sleep 0.1; done; exec "$2""#
    }
}

/// Settings' Restart now (macOS): opens Nightjar again once this process has ended, from its app
/// bundle when it runs from one, so the new run starts SDL with the changed Own Space.
#[cfg(target_os = "macos")]
pub(crate) fn relaunch_when_closed() -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bundle = app_bundle_for(&exe);
    let script = relaunch_script(bundle.is_some());
    Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("nightjar-restart")
        .arg(std::process::id().to_string())
        .arg(bundle.unwrap_or(exe))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Deletes what iOS's file picker copied for earlier runs (`ios_bridge::pick_files`): it puts the
/// copies into folders ending in `-Inbox` in the app's temporary folder and leaves them there, and a
/// sent video would take its size on the device a second time.
#[cfg(any(target_os = "ios", test))]
pub(crate) fn clear_picked_copies(temp: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with("-Inbox")
            && let Err(e) = std::fs::remove_dir_all(entry.path())
        {
            eprintln!("nightjar: clearing copies of sent files failed: {e}");
        }
    }
}

/// The Siri Remote already sends keys. A clickpad touch must not also move focus or click on
/// the PC, and the remote must not occupy a gamepad slot.
#[cfg(any(target_os = "tvos", test))]
fn remote_hints(mut set: impl FnMut(*const std::ffi::c_char, &std::ffi::CStr)) {
    // Keep gamepads out of UIKit. A keyless Menu press then belongs to the remote.
    set(SDL_HINT_APPLE_TV_CONTROLLER_UI_EVENTS, c"0");
    set(SDL_HINT_TV_REMOTE_AS_JOYSTICK, c"0");
    set(SDL_HINT_TOUCH_MOUSE_EVENTS, c"0");
}

#[test]
fn siri_remote_sends_keys_without_a_mouse_or_gamepad() {
    let mut hints = Vec::new();
    remote_hints(|key, value| {
        // SAFETY: SDL hint names are static NUL-terminated strings.
        hints.push((unsafe { std::ffi::CStr::from_ptr(key) }, value.to_owned()));
    });
    for key in [
        c"SDL_APPLE_TV_CONTROLLER_UI_EVENTS",
        c"SDL_TV_REMOTE_AS_JOYSTICK",
        c"SDL_TOUCH_MOUSE_EVENTS",
    ] {
        assert!(hints.contains(&(key, c"0".to_owned())));
    }
}

/// Sets SDL hints, resolves Linux KMS/desktop backend selection, and initializes SDL subsystems.
pub(crate) fn init_sdl() -> Result<(), String> {
    sdl::set_hint(SDL_HINT_APP_NAME, c"Nightjar");
    sdl::set_hint(SDL_HINT_APP_ID, c"io.github.ramazankara.nightjar");
    #[cfg(windows)]
    {
        // The decoder shares the renderer's D3D11 device from its own thread.
        sdl::set_hint(SDL_HINT_RENDER_DRIVER, c"direct3d11");
        sdl::set_hint(SDL_HINT_RENDER_DIRECT3D_THREADSAFE, c"1");
    }
    // VAAPI pictures reach the OpenGL renderer as EGL images (`dmabuf`), which needs an EGL
    // context on X11 as well (Wayland's always is), as moonlight-qt forces it.
    #[cfg(target_os = "linux")]
    sdl::set_hint(SDL_HINT_VIDEO_FORCE_EGL, c"1");
    // Cocoa otherwise marks a built-in trackpad's fingers as synthetic mouse touches,
    // which SDL drops. Indirect touches still leave the launcher's ordinary mouse alone.
    #[cfg(target_os = "macos")]
    sdl::set_hint(SDL_HINT_TRACKPAD_IS_TOUCH_ONLY, c"1");
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        // A stream holds back the swipes from the screen's edges (`App::hold_edge_swipes`).
        sdl::set_hint(SDL_HINT_IOS_HIDE_HOME_INDICATOR, c"0");
        sdl::set_hint(SDL_HINT_ORIENTATIONS, ios_bridge::ANY_ORIENTATION);
        sdl::set_hint(SDL_HINT_RETURN_KEY_HIDES_IME, c"1");
        ios_bridge::start_network_monitor();
    }
    #[cfg(target_os = "ios")]
    clear_picked_copies(&std::env::temp_dir());
    #[cfg(target_os = "tvos")]
    remote_hints(|key, value| {
        // SAFETY: the remote routing contract requires these static hints even with an
        // environment override. SDL copies the strings before returning.
        unsafe { SDL_SetHintWithPriority(key, value.as_ptr(), SDL_HINT_OVERRIDE) };
    });
    // Keep Alt+Tab and the Windows key for the host while the keyboard is grabbed.
    sdl::set_hint(SDL_HINT_ALLOW_ALT_TAB_WHILE_GRABBED, c"0");
    sdl::set_hint(SDL_HINT_VIDEO_MINIMIZE_ON_FOCUS_LOSS, c"0");
    sdl::set_hint(SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES, sdl::AUDIO_FRAMES);
    sdl::set_hint(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, c"1");
    // Advertise controller sensor/rumble capabilities without switching Bluetooth pads into
    // high-rate enhanced HID reports until motion or effects actually need them (Nightjar #179).
    sdl::set_hint(SDL_HINT_JOYSTICK_ENHANCED_REPORTS, c"auto");
    // Keep individual Nintendo Joy-Con (L)/(R) halves in vertical orientation so R/ZR/L/ZL,
    // SL/SR, stick axes, and gyro/accel orientation pass through unrotated to the host (#325).
    sdl::set_hint(SDL_HINT_JOYSTICK_HIDAPI_VERTICAL_JOY_CONS, c"1");
    let steam_controller = Store::open()
        .map(|store| store.read_only().settings().steam_controller_direct)
        .unwrap_or_default();
    if gamepad::should_disable_sdl_steam_hidapi(steam_controller) {
        sdl::set_hint(SDL_HINT_JOYSTICK_HIDAPI_STEAM, c"0");
    }
    sdl::set_hint(SDL_HINT_AUTO_UPDATE_JOYSTICKS, c"0"); // Adaptive polling via PadPoll.
    sdl::set_hint(SDL_HINT_MOUSE_RELATIVE_MODE_CENTER, c"1");
    // The second screen's window opens beside the first stream without taking its keyboard and mouse.
    if second_screen::this_process() {
        sdl::set_hint(SDL_HINT_WINDOW_ACTIVATE_WHEN_SHOWN, c"0");
        sdl::set_hint(SDL_HINT_WINDOW_ACTIVATE_WHEN_RAISED, c"0");
    }

    // Straight to the display (KMS) or through the desktop, decided before SDL picks its video driver.
    #[cfg(target_os = "linux")]
    {
        let setting = Store::open()
            .map(|store| store.read_only().settings().display_output)
            .unwrap_or_default();
        let session = kms::Session::read(|name| std::env::var_os(name), kms::socket_connectable);
        let driver = std::env::var("SDL_VIDEO_DRIVER").ok();
        let decision = kms::decide(kms::flag(), setting, session, driver.as_deref());
        eprintln!(
            "nightjar: kms: {} ({})",
            if decision.backend == kms::Backend::Kms {
                "drawing straight to the display"
            } else {
                "drawing through the desktop"
            },
            decision.why
        );
        if let Some(drivers) = decision.driver_hint {
            let drivers = std::ffi::CString::new(drivers).expect("driver names have no NUL");
            sdl::set_hint(SDL_HINT_VIDEO_DRIVER, &drivers);
        }
        kms::set(decision.backend);
    }
    #[cfg(not(target_os = "linux"))]
    if let Some(flag) = kms::flag() {
        eprintln!(
            "nightjar: kms: {} is ignored: only Linux draws straight to the display",
            if flag { kms::KMS_ARG } else { kms::NO_KMS_ARG }
        );
    }
    // The second screen's stream takes no controllers: they stay with the first.
    let gamepads = if second_screen::this_process() {
        SDL_InitFlags::default()
    } else {
        SDL_INIT_GAMEPAD
    };
    let subsystems = SDL_INIT_VIDEO | gamepads | SDL_INIT_EVENTS;
    // On macOS and iOS the first stream opens Core Audio / AVAudioSession lazily.
    // Enumerating a cold audio driver on startup can block launch before the first frame draws.
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    let subsystems = subsystems | SDL_INIT_AUDIO;
    sdl::screen_sleeps_outside_streams();
    // macOS, for the whole app: SDL reads it only in SDL_Init, so a change of the main Window
    // setting to or from Own Space applies when Nightjar restarts (Settings offers Restart now).
    #[cfg(target_os = "macos")]
    let own_space = !second_screen::this_process()
        && Store::open()
            .is_ok_and(|store| store.read_only().settings().window_mode == WindowMode::Space);
    #[cfg(not(target_os = "macos"))]
    let own_space = false;
    sdl::fullscreen_spaces(own_space);
    // SAFETY: SDL initialisation on the main thread.
    unsafe {
        if !SDL_Init(subsystems) {
            #[cfg(target_os = "linux")]
            {
                if kms::active() {
                    let index = std::env::var("SDL_KMSDRM_DEVICE_INDEX")
                        .ok()
                        .and_then(|i| i.trim().parse().ok());
                    return Err(kms::start_failure(
                        &sdl::error(),
                        kms::drm::connected_displays(index),
                    ));
                }
                let session =
                    kms::Session::read(|name| std::env::var_os(name), kms::socket_connectable);
                if !session.any() {
                    return Err(format!(
                        "{} Nightjar also needs its desktop runtime libraries, which SDL loads at run time (see LINUX-RUNTIME.txt in the package): libwayland-client, libwayland-cursor, libxkbcommon and libdecor for the window, libpulse or libpipewire for audio, and libudev.",
                        kms::desktop_failure(&sdl::error())
                    ));
                }
            }
            return Err(format!("SDL could not start: {}", sdl::error()));
        }
    }
    Ok(())
}

/// Chooses whether the launcher opens on SDL's GPU renderer and whether Vulkan video is active.
pub(crate) fn choose_renderer_gpu(
    settings: &config::Settings,
    hosts: &[config::HostRecord],
    profiles: &config::Profiles,
) -> (bool, bool) {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", windows))]
    let _ = (settings, hosts, profiles);
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", windows))]
    let gpu = false; // Start the launcher in SDR (8-bit BGRA on Windows, Metal SDR on Apple); streams switch as needed.
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos", windows)))]
    let gpu = settings.needs_gpu()
        || hosts.iter().any(|host| {
            host.settings
                .as_ref()
                .is_some_and(config::Overrides::needs_gpu)
                || host.app_settings.values().any(config::Overrides::needs_gpu)
        })
        || profiles
            .entries
            .iter()
            .any(|profile| profile.settings.needs_gpu());
    #[cfg(target_os = "linux")]
    let vulkan_choice = vulkan_video::Choice::from_environment();
    #[cfg(target_os = "linux")]
    let overrides = || {
        hosts
            .iter()
            .flat_map(|host| host.settings.iter().chain(host.app_settings.values()))
            .chain(profiles.entries.iter().map(|profile| &profile.settings))
    };
    // A renderer that has it from the start is not made again for the stream that wants it.
    #[cfg(target_os = "linux")]
    sdl::want_optical_flow(any_chip_search(settings, overrides()));
    #[cfg(target_os = "linux")]
    let vulkan_video = vulkan_video_possible(
        any_hardware_decoding(settings, overrides()),
        vulkan_choice,
        vaapi_map_switched_on(),
    );
    // The Renderer setting decides, and at Auto what needs the GPU renderer (or capability-gated
    // Vulkan Video on Linux desktop compositors, excluding direct KMS video planes).
    #[cfg(target_os = "linux")]
    let gpu = handheld::starts_on_gpu(
        settings.renderer,
        settings.renderer == config::Renderer::Auto
            && (gpu || gpu_for_vulkan_video(vulkan_video, vulkan_choice, !kms::active())),
    );
    // Straight to the display, OpenGL keeps DRM master where the video planes can share it.
    #[cfg(target_os = "linux")]
    let gpu = match kms::active()
        .then(|| kms::renderer_for(settings.renderer, true))
        .flatten()
    {
        Some(gpu) => gpu,
        None => gpu,
    };
    #[cfg(not(target_os = "linux"))]
    let vulkan_video = false;
    (gpu, vulkan_video)
}

/// Creates the main SDL window, restores placement, creates the renderer and registers the wake event.
pub(crate) fn open_window_and_renderer(
    store: &Store,
    settings: &config::Settings,
    gpu: bool,
    vulkan_video: bool,
) -> Result<OpenedWindow, String> {
    // Steam's Game Mode, and straight to the display: fullscreen without a border from the start
    // (handheld.rs), at the display's current mode in KMS mode. On a desktop the Window setting
    // opens the launcher as it opens its streams' window: Fullscreen and Borderless fill the
    // screen on the desktop's mode, Windowed is an ordinary window.
    let launcher_mode = if second_screen::this_process() {
        WindowMode::Windowed
    } else {
        app::effective_launcher_window_mode(settings.window_mode, settings.windowed_launcher)
    };
    let start = handheld::start_window(launcher_mode, handheld::fills_screen());
    let defer_fullscreen =
        defer_fullscreen_until_shown(cfg!(target_os = "macos"), start.fullscreen);
    if handheld::gamescope() {
        eprintln!(
            "nightjar: gamescope: starting fullscreen without a border; Start+Back opens the stream menu"
        );
    }
    // SAFETY: display queries on the main thread after SDL_Init; the mode is SDL's and read at once.
    let (screen, os_scale) = unsafe {
        let mode = SDL_GetDesktopDisplayMode(SDL_GetPrimaryDisplay());
        (
            (!mode.is_null()).then(|| ((*mode).w, (*mode).h)),
            SDL_GetDisplayContentScale(SDL_GetPrimaryDisplay()),
        )
    };
    // Auto only enlarges unscaled screens, where SDL's window size is in pixels and points alike.
    let zoom = match settings.ui_zoom {
        0 => nightjar_desktop_ui::ui::viewport_scale::auto_percent(
            screen.map(|(_, h)| h as f32),
            os_scale,
        ),
        _ => 100,
    };
    let (width, height) = handheld::start_size(kms::active(), screen, zoom);
    // SAFETY: window and renderer creation on the main thread.
    let (window, renderer, wake_event) = unsafe {
        let flags = if cfg!(any(target_os = "ios", target_os = "tvos")) {
            SDL_WINDOW_FULLSCREEN | SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY
        } else {
            create_window_flags(start, defer_fullscreen)
        };
        let placement = start
            .restore_place
            .then(|| store.window_placement())
            .flatten();
        // Windows only; elsewhere it is still created on the primary display.
        let display = cfg!(windows)
            .then(|| window_place::opens_on(second_screen::point(), placement.as_ref()))
            .flatten();
        let window = window_place::create(c"Nightjar", (width, height), flags, display);
        if window.is_null() {
            return Err(format!("No window: {}", sdl::error()));
        }
        if !cfg!(any(target_os = "ios", target_os = "tvos")) {
            window_place::set_minimum_size(window);
            if let Some(point) = second_screen::point() {
                if !window_place::move_to_display_at(window, point) {
                    return Err(format!(
                        "No monitor at {},{} for the second screen: {}",
                        point.0,
                        point.1,
                        sdl::error()
                    ));
                }
            } else if start.restore_place {
                window_place::apply(window, placement.as_ref());
            }
        }
        let renderer = sdl::create_renderer_with(window, gpu, vulkan_video);
        if renderer.is_null() {
            return Err(format!("No renderer: {}", sdl::error()));
        }
        SDL_SetRenderVSync(renderer, 1);
        (window, renderer, SDL_RegisterEvents(1))
    };
    // Windows uses the executable's embedded .ico (build.rs) and macOS uses Nightjar.icns from
    // the app bundle; calling SDL_SetWindowIcon on macOS overwrites the Retina Dock icon with a
    // 64x64 bitmap (nightjar#270).
    #[cfg(target_os = "linux")]
    if let Ok(icon) = image::load_from_memory(include_bytes!("../packaging/icons/64.png")) {
        sdl::set_icon(window, &icon.to_rgba8(), 64);
    }
    #[cfg(target_os = "windows")]
    Streaming::watch_moves(window);
    sdl::exclude_from_capture_if_asked(window);
    // Before the window shows, so its first frame already has the dark bar; again when the palette changes.
    blend_title_bar(window, *theme::NIGHT, *theme::ON_SURFACE);
    Ok(OpenedWindow {
        window,
        renderer,
        wake_event,
        launcher_mode,
        defer_fullscreen,
    })
}

/// Announces direct touch screens to egui before the window shows so finger-drag scrolling works.
pub(crate) fn prime_gui_touch(gui: &mut Gui) {
    // A launcher on a touch screen scrolls by dragging from the first finger: egui offers that
    // once it has seen a touch, so one is announced before the window shows (gui::prime_touch).
    // Under Gamescope (SteamOS Game Mode), default TouchClickMode::Left turns touches into
    // ordinary mouse events without exposing a direct SDL touch device (nightjar#553).
    let gamescope = handheld::gamescope();
    gui.prime_touch(has_touch_screen() || gamescope);
    gui.set_gamescope_touch_mouse(gamescope);
}

/// Whether a touch screen is here.
pub(crate) fn has_touch_screen() -> bool {
    // SAFETY: SDL is up; the list SDL returns is freed here.
    unsafe {
        let mut count = 0;
        let ids = SDL_GetTouchDevices(&mut count);
        let screen = !ids.is_null()
            && (0..count.max(0)).any(|i| {
                SDL_GetTouchDeviceType(*ids.add(i as usize)).0 == SDL_TOUCH_DEVICE_DIRECT.0
            });
        if !ids.is_null() {
            SDL_free(ids.cast());
        }
        // SDL on Windows lists a touch screen only after its first WM_TOUCH; Windows knows sooner.
        #[cfg(windows)]
        let screen = screen
            || windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_MAXIMUMTOUCHES,
            ) > 0;
        screen
    }
}

/// Re-probes Linux DRM connector VRR capability for `window`'s current display so moving
/// between fixed-refresh and VRR monitors updates VRR availability live.
#[cfg(target_os = "linux")]
pub(crate) fn refresh_linux_vrr_support(window: *mut SDL_Window, launcher: &mut Launcher) {
    // SAFETY: SDL's live window on the main thread.
    let display_id = unsafe { SDL_GetDisplayForWindow(window).0 };
    let capable = if display_id != 0 {
        stream::drm_vrr::display_vrr_capable(display_id, handheld::gamescope())
    } else {
        None
    };
    launcher.tearing_supported = capable != Some(false);
}

/// Asks the Mac's screen `window` is on whether a stream can use Real VRR there, refreshes EDR
/// headroom and notch telemetry, and logs concise display diagnostics whenever the display profile
/// changes. The stream then sees for itself whether the screen follows
/// (`stream::macos_metal_present::Follows`).
#[cfg(target_os = "macos")]
pub(crate) fn refresh_mac_vrr_support(window: *mut SDL_Window, launcher: &mut Launcher) {
    static TELEMETRY: std::sync::Mutex<mac_display::DisplayTelemetryTracker> =
        std::sync::Mutex::new(mac_display::DisplayTelemetryTracker::new());
    // SAFETY: SDL's live window, on the main thread.
    let (id, timing, edr) = unsafe {
        let cocoa = SDL_GetPointerProperty(
            SDL_GetWindowProperties(window),
            SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
            std::ptr::null_mut(),
        );
        (
            SDL_GetDisplayForWindow(window),
            mac_display::of_window(cocoa),
            mac_display::edr_of_window(cocoa),
        )
    };
    let notch_rows = panel_pixels(id).map_or(0, |(w, h)| space_notch_rows(window, id, w, h));
    launcher.tearing_supported =
        mac_display::real_vrr(timing, stream::env_flag("NIGHTJAR_MAC_VRR"));
    let telemetry = mac_display::DisplayTelemetry {
        timing,
        edr,
        notch_rows,
        real_vrr_offered: launcher.tearing_supported,
    };
    if TELEMETRY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update(telemetry)
    {
        eprintln!("nightjar: macOS display: {}", telemetry.summary());
    }
}

/// Probes display tearing / VRR support for the launcher and logs the active renderer and display.
pub(crate) fn configure_display_tearing(
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    launcher: &mut Launcher,
    display: Display,
) {
    #[cfg(windows)]
    let _ = window;
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    {
        if let Some(info) = ios_bridge::display_info(ios_bridge::uikit_window(window)) {
            eprintln!(
                "nightjar: iOS display {}x{} @{:.0} Hz (scale {:.1}, EDR {:.2}/{:.2}, pad={}, fills={})",
                info.native_width,
                info.native_height,
                info.max_fps,
                info.scale,
                info.edr_current,
                info.edr_potential,
                info.is_pad,
                info.fills_screen
            );
        }
        launcher.tearing_supported = false;
    }
    #[cfg(windows)]
    {
        launcher.tearing_supported = media::swapchain_allows_tearing(sdl::renderer_pointer(
            renderer,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
        ));
    }
    #[cfg(target_os = "linux")]
    {
        refresh_linux_vrr_support(window, launcher);
    }
    #[cfg(target_os = "macos")]
    {
        refresh_mac_vrr_support(window, launcher);
    }
    launcher.gpu_device = renderer_gpu_device(renderer).map(|d| d.0 as usize);
    // Off Windows the swapchain's present mode decides tearing, logged when a stream starts.
    eprintln!(
        "nightjar: renderer {}, display {}x{} at {:.2} Hz{}",
        sdl::renderer_name(renderer),
        display.width,
        display.height,
        display.refresh_hz,
        if cfg!(windows) {
            format!(", tearing {}", launcher.tearing_supported)
        } else {
            String::new()
        }
    );
    #[cfg(windows)]
    if let Some(gpu) = gpu_adapters::renderer_gpu(sdl::renderer_pointer(
        renderer,
        SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
    )) {
        eprintln!("nightjar: the renderer draws and D3D11VA decodes on {gpu}");
    }
}

fn format_hh_mm_bytes(hour: u32, minute: u32) -> Option<[u8; 5]> {
    if hour > 23 || minute > 59 {
        return None;
    }
    Some([
        b'0' + (hour / 10) as u8,
        b'0' + (hour % 10) as u8,
        b':',
        b'0' + (minute / 10) as u8,
        b'0' + (minute % 10) as u8,
    ])
}

fn sample_local_clock_hh_mm() -> Option<[u8; 5]> {
    #[cfg(windows)]
    {
        // SAFETY: `GetLocalTime` writes the local wall-clock time by value.
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format_hh_mm_bytes(u32::from(st.wHour), u32::from(st.wMinute))
    }
    // POSIX `localtime_r` resolves the device's local timezone on Unix desktop targets.
    #[cfg(unix)]
    {
        // SAFETY: `time` with null pointer and `localtime_r` with valid stack locals are thread-safe.
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
        if !unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
            let hour = u32::try_from(tm.tm_hour).ok()?;
            let minute = u32::try_from(tm.tm_min).ok()?;
            format_hh_mm_bytes(hour, minute)
        } else {
            None
        }
    }
    // Other non-Windows, non-Unix targets omit the local clock field.
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

/// Cached local wall-clock time `(minute_epoch, [u8; 5])` as ASCII `HH:MM`,
/// refreshed at most once per second and re-querying OS local time only when
/// the Unix minute changes (zero heap allocations, no per-frame TZ lock).
pub(crate) fn local_clock_hh_mm() -> Option<(u64, [u8; 5])> {
    use std::cell::Cell;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    #[derive(Clone, Copy)]
    struct CachedClock {
        checked_at: Instant,
        minute_epoch: u64,
        hh_mm: Option<[u8; 5]>,
    }

    thread_local! {
        static CACHE: Cell<Option<CachedClock>> = const { Cell::new(None) };
    }

    let now = Instant::now();
    CACHE.with(|cell| {
        if let Some(entry) = cell.get()
            && now.duration_since(entry.checked_at) < Duration::from_secs(1)
        {
            return entry.hh_mm.map(|bytes| (entry.minute_epoch, bytes));
        }
        let minute_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() / 60);
        let hh_mm = match cell.get() {
            Some(entry) if entry.minute_epoch == minute_epoch && entry.hh_mm.is_some() => {
                entry.hh_mm
            }
            _ => sample_local_clock_hh_mm(),
        };
        cell.set(Some(CachedClock {
            checked_at: now,
            minute_epoch,
            hh_mm,
        }));
        hh_mm.map(|bytes| (minute_epoch, bytes))
    })
}

#[cfg(test)]
mod local_clock_tests {
    use super::{format_hh_mm_bytes, local_clock_hh_mm};

    #[test]
    fn format_and_cache_local_clock_hh_mm() {
        assert_eq!(format_hh_mm_bytes(0, 5), Some(*b"00:05"));
        assert_eq!(format_hh_mm_bytes(23, 59), Some(*b"23:59"));
        assert_eq!(format_hh_mm_bytes(24, 0), None);
        assert_eq!(format_hh_mm_bytes(12, 60), None);

        let first = local_clock_hh_mm().expect("local clock on desktop");
        let second = local_clock_hh_mm().expect("cached local clock");
        assert_eq!(first, second);
        assert_eq!(first.1[2], b':');
        assert!(first.1[0].is_ascii_digit() && first.1[1].is_ascii_digit());
        assert!(first.1[3].is_ascii_digit() && first.1[4].is_ascii_digit());
    }
}
