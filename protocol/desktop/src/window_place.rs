//! SDL3 window-placement queries and restoration, re-exporting pure placement types from
//! `nightjar-desktop-config::window_place_types`.

use sdl3_sys::everything::*;

pub use nightjar_desktop_config::window_place_types::{
    Placement, Rect, Seen, record, restore, saved_display, whole,
};

/// Each display's name and usable bounds (without the taskbar).
fn displays() -> Vec<(SDL_DisplayID, String, Rect)> {
    let mut count = 0;
    // SAFETY: SDL allocates the ID list, which is read here and then freed; names are owned by SDL.
    unsafe {
        let ids = SDL_GetDisplays(&mut count);
        if ids.is_null() {
            return Vec::new();
        }
        let list = (0..count.max(0) as usize)
            .map(|i| {
                let id = *ids.add(i);
                let mut r = SDL_Rect::default();
                SDL_GetDisplayUsableBounds(id, &mut r);
                let name = SDL_GetDisplayName(id);
                let name = if name.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(name)
                        .to_string_lossy()
                        .into_owned()
                };
                (
                    id,
                    name,
                    Rect {
                        x: r.x,
                        y: r.y,
                        w: r.w,
                        h: r.h,
                    },
                )
            })
            .collect();
        SDL_free(ids.cast());
        list
    }
}

/// Each display's id and whole bounds.
pub fn display_bounds() -> Vec<(SDL_DisplayID, Rect)> {
    displays()
        .into_iter()
        .map(|(id, _, _)| {
            let mut r = SDL_Rect::default();
            // SAFETY: an id SDL just listed; on failure the bounds stay empty.
            unsafe { SDL_GetDisplayBounds(id, &mut r) };
            (
                id,
                Rect {
                    x: r.x,
                    y: r.y,
                    w: r.w,
                    h: r.h,
                },
            )
        })
        .collect()
}

/// Says once that Wayland compositors ignore SDL placement requests, so second-screen and
/// restored windows land where the compositor puts them (the saved 0,0 is not a bug to chase).
fn note_wayland_placement() {
    static NOTED: std::sync::Once = std::sync::Once::new();
    // desktop-media's video_driver() exists only on Linux (see startup.rs for the same gate).
    #[cfg(target_os = "linux")]
    let wayland = crate::sdl::video_driver() == "wayland";
    #[cfg(not(target_os = "linux"))]
    let wayland = false;
    if wayland {
        NOTED.call_once(|| {
            eprintln!("nightjar: window: Wayland compositor chooses placement; requested positions are ignored");
        });
    }
}

/// The display whose bounds hold `point`. SDL's own query answers with the nearest display, so a
/// monitor unplugged since the point was taken would pass for the one next to it.
pub(crate) fn holding(
    displays: &[(SDL_DisplayID, Rect)],
    (x, y): (i32, i32),
) -> Option<SDL_DisplayID> {
    displays
        .iter()
        .find(|(_, r)| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h)
        .map(|(id, _)| *id)
}

/// The display that holds `point` now.
fn display_at(point: (i32, i32)) -> Option<SDL_DisplayID> {
    holding(&display_bounds(), point)
}

/// Moves the hidden new window to the middle of the display that holds `point` (the second
/// screen's monitor). False, with the window left where it is, when no display holds it.
pub fn move_to_display_at(window: *mut SDL_Window, point: (i32, i32)) -> bool {
    note_wayland_placement();
    let Some(id) = display_at(point) else {
        return false;
    };
    // SAFETY: a live window on the main thread.
    unsafe {
        let centred = SDL_WINDOWPOS_CENTERED_DISPLAY(id);
        SDL_SetWindowPosition(window, centred, centred)
    }
}

/// The display the new window is moved to next, by [`move_to_display_at`] (`point`) or [`apply`]
/// (`saved`). None: it stays on the primary one.
pub fn opens_on(point: Option<(i32, i32)>, saved: Option<&Placement>) -> Option<SDL_DisplayID> {
    if let Some(point) = point {
        return display_at(point);
    }
    let (ids, named): (Vec<_>, Vec<_>) = displays()
        .into_iter()
        .map(|(id, name, rect)| (id, (name, rect)))
        .unzip();
    saved_display(saved?, &named).map(|index| ids[index])
}

/// `SDL_CreateWindow`, on `display` when one is given. SDL gives a window the HDR state of the display
/// it is created on and leaves that behind when the window moves, so a window created on the primary
/// display and then moved never saw the HDR of a second monitor.
///
/// # Safety
/// On the main thread, with SDL's video initialized.
pub unsafe fn create(
    title: &std::ffi::CStr,
    (width, height): (i32, i32),
    flags: SDL_WindowFlags,
    display: Option<SDL_DisplayID>,
) -> *mut SDL_Window {
    // SAFETY: as the caller promises; SDL copies the title, and the properties are destroyed here.
    unsafe {
        let props = SDL_CreateProperties();
        SDL_SetStringProperty(props, SDL_PROP_WINDOW_CREATE_TITLE_STRING, title.as_ptr());
        SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_WIDTH_NUMBER, width.into());
        SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_HEIGHT_NUMBER, height.into());
        SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_FLAGS_NUMBER, flags.0 as i64);
        if let Some(display) = display {
            let centred = SDL_WINDOWPOS_CENTERED_DISPLAY(display).into();
            SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_X_NUMBER, centred);
            SDL_SetNumberProperty(props, SDL_PROP_WINDOW_CREATE_Y_NUMBER, centred);
        }
        let window = SDL_CreateWindowWithProperties(props);
        SDL_DestroyProperties(props);
        window
    }
}

/// Moves the hidden new window to its saved place, or leaves it on the primary display (logged).
pub fn apply(window: *mut SDL_Window, saved: Option<&Placement>) {
    note_wayland_placement();
    let Some(saved) = saved else { return };
    let named: Vec<(String, Rect)> = displays()
        .into_iter()
        .map(|(_, name, rect)| (name, rect))
        .collect();
    let (mut top, mut left, mut bottom, mut right) = (0, 0, 0, 0);
    let (mut w, mut h) = (0, 0);
    // SAFETY: a live window on the main thread; on failure the borders and size stay 0.
    unsafe {
        SDL_GetWindowBordersSize(window, &mut top, &mut left, &mut bottom, &mut right);
        SDL_GetWindowSize(window, &mut w, &mut h);
    }
    let Some(rect) = restore(saved, &named, (top, left, bottom, right), (w, h)) else {
        eprintln!(
            "nightjar: window: display \"{}\" is gone, opening on the primary display",
            saved.display
        );
        return;
    };
    // SAFETY: a live window on the main thread.
    unsafe {
        SDL_SetWindowSize(window, rect.w, rect.h);
        SDL_SetWindowPosition(window, rect.x, rect.y);
        if saved.maximized {
            SDL_MaximizeWindow(window);
        }
    }
}

/// Where a new window can be so that all of it is on the display `wanted` lies on ([`whole`]); `wanted`
/// itself when SDL can't tell.
pub fn on_screen(window: *mut SDL_Window, wanted: Rect) -> Rect {
    let place = SDL_Rect {
        x: wanted.x,
        y: wanted.y,
        w: wanted.w,
        h: wanted.h,
    };
    // SAFETY: a display query on the main thread; the rectangle is plain data.
    within(window, wanted, unsafe { SDL_GetDisplayForRect(&place) })
}

/// [`on_screen`] for an open window that gets another size. It stays on its display, although the middle
/// of the new size may lie on the next one.
pub fn on_its_screen(window: *mut SDL_Window, wanted: Rect) -> Rect {
    // SAFETY: a live window on the main thread.
    within(window, wanted, unsafe { SDL_GetDisplayForWindow(window) })
}

fn within(window: *mut SDL_Window, wanted: Rect, display: SDL_DisplayID) -> Rect {
    let mut usable = SDL_Rect::default();
    let (mut top, mut left, mut bottom, mut right) = (0, 0, 0, 0);
    // SAFETY: a live window on the main thread; on failure the borders stay 0.
    let known = unsafe {
        SDL_GetWindowBordersSize(window, &mut top, &mut left, &mut bottom, &mut right);
        SDL_GetDisplayUsableBounds(display, &mut usable)
    };
    if !known {
        return wanted;
    }
    let usable = Rect {
        x: usable.x,
        y: usable.y,
        w: usable.w,
        h: usable.h,
    };
    whole(wanted, usable, (top, left, bottom, right))
}

/// The window's place now, to save at exit (see [`record`]); None when it is minimized or its
/// display is not found.
pub fn current(window: *mut SDL_Window, previous: Option<&Placement>) -> Option<Placement> {
    // SAFETY: a live window on the main thread.
    unsafe {
        let flags = SDL_GetWindowFlags(window);
        if flags & SDL_WINDOW_MINIMIZED != 0 {
            return None;
        }
        let id = SDL_GetDisplayForWindow(window);
        let (_, display, bounds) = displays().into_iter().find(|(d, _, _)| *d == id)?;
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        SDL_GetWindowPosition(window, &mut x, &mut y);
        SDL_GetWindowSize(window, &mut w, &mut h);
        let seen = Seen {
            fullscreen: flags & SDL_WINDOW_FULLSCREEN != 0,
            maximized: flags & SDL_WINDOW_MAXIMIZED != 0,
            window: Rect { x, y, w, h },
        };
        Some(record(previous, display, bounds, seen))
    }
}

/// The smallest window, in the launcher's points: every page is laid out and checked down to this.
const MINIMUM: (f32, f32) = (720.0, 490.0);

fn minimum_size(scale: f32, room: Option<(i32, i32)>) -> (i32, i32) {
    let scale = scale.max(1.0);
    let (width, height) = (
        (MINIMUM.0 * scale).ceil() as i32,
        (MINIMUM.1 * scale).ceil() as i32,
    );
    match room {
        Some((w, h)) => (width.min(w.max(1)), height.min(h.max(1))),
        None => (width, height),
    }
}

fn usable_room(window: *mut SDL_Window) -> Option<(i32, i32)> {
    let mut usable = SDL_Rect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    let (mut top, mut left, mut bottom, mut right) = (0, 0, 0, 0);
    // SAFETY: the window is alive, on the main thread; all out pointers are live.
    unsafe {
        if !SDL_GetDisplayUsableBounds(SDL_GetDisplayForWindow(window), &mut usable) {
            eprintln!(
                "nightjar: the display's usable area is unknown, the window's minimum is not capped"
            );
            return None;
        }
        if !SDL_GetWindowBordersSize(window, &mut top, &mut left, &mut bottom, &mut right) {
            (top, left, bottom, right) = (0, 0, 0, 0);
        }
    }
    Some((usable.w - left - right, usable.h - top - bottom))
}

/// Converts SDL's display scale and pixel density into the window-coordinate scale factor for
/// `SDL_SetWindowMinimumSize`. On macOS Retina and Wayland HiDPI, window coordinates are in
/// logical points (`pixel_density == display_scale == 2.0`), so dividing avoids double-scaling.
/// On Windows and X11, window coordinates are physical pixels (`pixel_density == 1.0`).
pub(crate) fn minimum_size_scale(display_scale: f32, pixel_density: f32) -> f32 {
    let density = if pixel_density.is_finite() && pixel_density > 0.0 {
        pixel_density.max(1.0)
    } else {
        1.0
    };
    if display_scale.is_finite() && display_scale > 0.0 {
        display_scale / density
    } else {
        1.0
    }
}

/// Keeps the window at [`MINIMUM`] points on the display it is on now, as far as that display can.
pub fn set_minimum_size(window: *mut SDL_Window) {
    let room = usable_room(window);
    // SAFETY: the window is alive, on the main thread.
    unsafe {
        let scale = minimum_size_scale(
            SDL_GetWindowDisplayScale(window),
            SDL_GetWindowPixelDensity(window),
        );
        let (width, height) = minimum_size(scale, room);
        SDL_SetWindowMinimumSize(window, width, height);
    }
}

#[cfg(test)]
mod minimum_tests {
    use super::*;

    #[test]
    fn a_point_of_a_monitor_that_left_is_on_no_display() {
        let rect = |x, w| Rect {
            x,
            y: 0,
            w,
            h: 1080,
        };
        let both = [
            (SDL_DisplayID(1), rect(0, 1920)),
            (SDL_DisplayID(2), rect(1920, 1920)),
        ];
        assert_eq!(
            holding(&both, (2880, 540)).map(|display| display.0),
            Some(2)
        );
        assert!(holding(&both[..1], (2880, 540)).is_none());
    }

    #[test]
    fn the_minimum_stays_the_same_in_points_on_any_display() {
        assert_eq!(minimum_size(1.0, None), (720, 490));
        assert_eq!(minimum_size(1.5, None), (1080, 735));
        assert_eq!(minimum_size(0.0, None), (720, 490), "a failed read");
        assert_eq!(
            minimum_size(1.0, Some((1920, 1040))),
            (720, 490),
            "room to spare"
        );
    }

    #[test]
    fn the_minimum_never_exceeds_what_the_display_can_show() {
        assert_eq!(minimum_size(1.5, Some((1280, 680))), (1080, 680));
        assert_eq!(
            minimum_size(3.0, Some((1920, 1040))),
            (1920, 1040),
            "a small display at 300%"
        );
    }

    #[test]
    fn retina_and_wayland_hidpi_do_not_double_scale_minimum_size() {
        assert_eq!(
            minimum_size_scale(2.0, 2.0),
            1.0,
            "macOS Retina / Wayland 2x points"
        );
        assert_eq!(
            minimum_size_scale(1.5, 1.5),
            1.0,
            "Wayland 150% fractional points"
        );
        assert_eq!(
            minimum_size_scale(1.5, 1.0),
            1.5,
            "Windows 150% physical pixels"
        );
        assert_eq!(
            minimum_size_scale(0.0, 2.0),
            1.0,
            "invalid display scale falls back"
        );
    }
}
