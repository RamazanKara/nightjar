//! Small helpers over sdl3-sys.

use std::collections::VecDeque;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use sdl3_sys::everything::*;

mod gpu_present;
mod hdr;
mod latency;
mod renderer;
#[cfg(any(target_os = "tvos", test))]
mod tv_hdr;
#[cfg(any(target_os = "tvos", test))]
mod tv_mode;

pub use gpu_present::*;
pub use hdr::*;
pub use latency::*;
pub use renderer::*;
#[cfg(target_os = "tvos")]
pub use tv_mode::{
    leave_tv_mode, return_to_tv_mode, take_tv_output_change, tv_120_presets, tv_display, tv_output,
};

#[cfg(all(test, target_os = "linux"))]
use gpu_present::set_pq_present;
#[cfg(test)]
use gpu_present::{PQ_FRAGMENT_SPIRV, PQ_VERTEX_SPIRV, SCANOUT_FRAGMENT_SPIRV};

/// A wheel turn as the launcher and the PC take it. SDL 3.4 already applies the system's natural
/// scrolling to `x` and `y` on macOS and Wayland, where the compositor adjusts the values, and
/// reports it in `direction` only (SDL_MOUSEWHEEL_FLIPPED: "multiply by -1 to change them back");
/// turning it back scrolled against the system setting on both (moonlight-qt keeps SDL's values).
/// Windows and X11 never set the flag.
pub fn wheel_turn(w: &SDL_MouseWheelEvent) -> (f32, f32) {
    (w.x, w.y)
}

/// A wheel turn made while Shift is held on macOS, as the wheel was turned. macOS turns a mouse
/// wheel's vertical notches into horizontal ones while Shift is held, its own shortcut for
/// sideways scrolling, so the PC would see no vertical turn at all: a game with Shift as walk or
/// sprint loses every wheel turn meanwhile, and a Windows program never gets the Shift+wheel it
/// handles itself. SDL negates the horizontal axis, so the notches come back negated. A trackpad's
/// sideways swipe arrives in fractions of a notch and stays sideways.
pub fn wheel_turn_under_shift((x, y): (f32, f32)) -> (f32, f32) {
    if y == 0.0 && x != 0.0 && x.fract() == 0.0 {
        (0.0, -x)
    } else {
        (x, y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScrollAxis {
    #[default]
    Undecided,
    Vertical,
    Horizontal,
    Free,
}

/// Locks a fractional trackpad scroll gesture onto its dominant axis so small sideways drift during
/// a vertical swipe (or vertical drift during a horizontal swipe) does not emit stray cross-axis
/// wheel events that interrupt scrolling in Windows apps (such as Windows Security and other WinUI
/// surfaces). Whole-notch single-axis mouse wheel turns never engage a lock, and true diagonal
/// swipes stay free on both axes.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollAxisLock {
    axis: ScrollAxis,
    cross_accum: f32,
    last: Option<std::time::Instant>,
    /// What a trackpad's turn is multiplied with ([`Self::for_host`]); None leaves it.
    trackpad: Option<f32>,
}

/// SDL counts ten points of a trackpad's scroll as one notch on macOS.
const TRACKPAD_POINTS_PER_NOTCH: f32 = 10.0;

impl ScrollAxisLock {
    /// For a host that scrolls `points_per_notch` points of its screen for one notch
    /// (`ScrollPointsPerNotch`, -1 where it does not say). On a Mac, a trackpad then scrolls the
    /// page there as far as it scrolls one here, instead of a multiple of it in jumps of several
    /// points; a mouse wheel's whole notches stay as they are.
    pub fn for_host(points_per_notch: i32) -> Self {
        Self {
            trackpad: (cfg!(target_os = "macos") && points_per_notch > 0)
                .then(|| TRACKPAD_POINTS_PER_NOTCH / points_per_notch as f32),
            ..Self::default()
        }
    }

    const GESTURE_GAP: std::time::Duration = std::time::Duration::from_millis(150);
    const DOMINANCE_RATIO: f32 = 2.0;
    const UNLOCK_CROSS_NOTCHES: f32 = 0.5;

    /// Filters a wheel turn `(x, y)` in SDL notch units at timestamp `now`.
    pub fn filter(&mut self, turn: (f32, f32), now: std::time::Instant) -> (f32, f32) {
        let (x, y) = self.lock_axis(turn, now);
        match self.trackpad {
            // Only a trackpad's fractions decide an axis.
            Some(scale) if self.axis != ScrollAxis::Undecided => (x * scale, y * scale),
            _ => (x, y),
        }
    }

    fn lock_axis(&mut self, (x, y): (f32, f32), now: std::time::Instant) -> (f32, f32) {
        let x = if x.is_finite() { x } else { 0.0 };
        let y = if y.is_finite() { y } else { 0.0 };
        if x == 0.0 && y == 0.0 {
            return (0.0, 0.0);
        }
        if self
            .last
            .is_some_and(|prev| now.saturating_duration_since(prev) >= Self::GESTURE_GAP)
        {
            self.axis = ScrollAxis::Undecided;
            self.cross_accum = 0.0;
        }
        self.last = Some(now);
        let (ax, ay) = (x.abs(), y.abs());
        match self.axis {
            ScrollAxis::Undecided => {
                // Single-axis whole notches come from a discrete mouse wheel (or macOS
                // Shift+wheel): pass straight through without locking out an immediate tilt click.
                if (x == 0.0 && y.fract() == 0.0) || (y == 0.0 && x.fract() == 0.0) {
                    return (x, y);
                }
                if ay >= Self::DOMINANCE_RATIO * ax {
                    self.axis = ScrollAxis::Vertical;
                    self.cross_accum = 0.0;
                    (0.0, y)
                } else if ax >= Self::DOMINANCE_RATIO * ay {
                    self.axis = ScrollAxis::Horizontal;
                    self.cross_accum = 0.0;
                    (x, 0.0)
                } else {
                    self.axis = ScrollAxis::Free;
                    self.cross_accum = 0.0;
                    (x, y)
                }
            }
            ScrollAxis::Vertical => {
                if ax >= Self::DOMINANCE_RATIO * ay {
                    self.cross_accum += ax;
                    if self.cross_accum >= Self::UNLOCK_CROSS_NOTCHES {
                        self.axis = ScrollAxis::Free;
                        self.cross_accum = 0.0;
                        return (x, y);
                    }
                    (0.0, y)
                } else {
                    if ay >= ax {
                        self.cross_accum = 0.0;
                    }
                    (0.0, y)
                }
            }
            ScrollAxis::Horizontal => {
                if ay >= Self::DOMINANCE_RATIO * ax {
                    self.cross_accum += ay;
                    if self.cross_accum >= Self::UNLOCK_CROSS_NOTCHES {
                        self.axis = ScrollAxis::Free;
                        self.cross_accum = 0.0;
                        return (x, y);
                    }
                    (x, 0.0)
                } else {
                    if ax >= ay {
                        self.cross_accum = 0.0;
                    }
                    (x, 0.0)
                }
            }
            ScrollAxis::Free => (x, y),
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// For an ignored test that opens a window: true, after saying why, when this session has no way
/// to show one (no `DISPLAY`, no `XDG_RUNTIME_DIR` for Wayland, no `SDL_VIDEO_DRIVER` chosen), so the
/// test skips instead of failing in `SDL_Init`.
#[cfg(test)]
pub fn skip_without_display() -> bool {
    let unset = |name: &str| std::env::var_os(name).is_none_or(|v| v.is_empty());
    let none = cfg!(target_os = "linux")
        && unset("XDG_RUNTIME_DIR")
        && unset("DISPLAY")
        && unset("SDL_VIDEO_DRIVER");
    if none {
        eprintln!(
            "skipped: no display here (XDG_RUNTIME_DIR, DISPLAY and SDL_VIDEO_DRIVER are all unset); run it in a desktop session"
        );
    }
    none
}

/// For an ignored test that reads an input named by `name`: its value, or None after saying that
/// the test skips (`what` says what to set it to).
#[cfg(any(test, feature = "test-support"))]
pub fn test_input(name: &str, what: &str) -> Option<std::ffi::OsString> {
    let value = std::env::var_os(name).filter(|v| !v.is_empty());
    if value.is_none() {
        eprintln!("skipped: {name} is not set; set it to {what}");
    }
    value
}

/// SDL's last error message.
pub fn error() -> String {
    // SAFETY: SDL_GetError always returns a valid string.
    unsafe { CStr::from_ptr(SDL_GetError()) }
        .to_string_lossy()
        .into_owned()
}

/// Whether the system asks apps to be light (`SDL_GetSystemTheme`: Windows' app mode, macOS'
/// appearance, the desktop portal's colour scheme): the System theme's day look. An unknown answer
/// is dark, the look Nightjar always had.
pub fn system_light() -> bool {
    // SAFETY: a query without arguments, on the main thread after SDL_Init.
    unsafe { SDL_GetSystemTheme() == SDL_SYSTEM_THEME_LIGHT }
}

/// Opens `url` in the default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    // tvOS takes the call and does nothing: there is no browser to give a web page to. Failing here
    // makes every link show its address instead, to open on another device.
    if cfg!(target_os = "tvos") {
        return Err(crate::strings::tr("This Apple TV has no web browser.").to_owned());
    }
    let url = std::ffi::CString::new(url).map_err(|e| e.to_string())?;
    // SAFETY: a NUL-terminated string that outlives the call.
    if unsafe { SDL_OpenURL(url.as_ptr()) } {
        Ok(())
    } else {
        Err(error())
    }
}

/// Whether SDL's active video driver has a system clipboard that outlives this process.
/// Drivers without a desktop session (`kmsdrm`, `offscreen`, `dummy`) keep text only in SDL's
/// in-process fallback clipboard, where `SDL_SetClipboardText` still returns `true`.
fn driver_has_system_clipboard(driver: Option<&str>) -> bool {
    // tvOS has no pasteboard: its UIKit driver keeps text in SDL's own fallback too.
    !cfg!(target_os = "tvos")
        && !matches!(driver, None | Some("" | "kmsdrm" | "offscreen" | "dummy"))
}

/// Puts `text` on the system clipboard, and says whether it got there: a tty session (KMSDRM)
/// or headless driver has no system clipboard, so this returns `false` even though SDL's
/// in-process fallback would succeed.
pub fn copy_text(text: &str) -> bool {
    // SAFETY: SDL returns a static string or null.
    let driver = unsafe {
        let ptr = SDL_GetCurrentVideoDriver();
        (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy())
    };
    if !driver_has_system_clipboard(driver.as_deref()) {
        return false;
    }
    let Ok(text) = std::ffi::CString::new(text) else {
        return false;
    };
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { SDL_SetClipboardText(text.as_ptr()) }
}

pub type FileChoice = std::sync::mpsc::Receiver<Result<Option<std::path::PathBuf>, String>>;

/// What a file dialog's callback was given: an error, nothing chosen, or the first path.
unsafe fn chosen_path(files: *const *const c_char) -> Result<Option<std::path::PathBuf>, String> {
    if files.is_null() {
        Err(error())
    } else if unsafe { (*files).is_null() } {
        Ok(None)
    } else {
        Ok(Some(std::path::PathBuf::from(
            unsafe { CStr::from_ptr(*files) }
                .to_string_lossy()
                .into_owned(),
        )))
    }
}

/// One file from iOS's own picker: SDL has no file dialog there. `extension` as for
/// [`crate::ios_bridge::pick_files`].
fn choose_on_ios(extension: Option<&CStr>) -> FileChoice {
    let (sender, receiver) = std::sync::mpsc::channel();
    crate::ios_bridge::pick_files(
        extension,
        false,
        Box::new(move |chosen| {
            let _ = sender.send(chosen.map(|files| files.into_iter().next()));
        }),
    );
    receiver
}

/// Where an iPhone or iPad saves without asking: `name` in Nightjar's folder of the Files app, or
/// that folder.
fn save_on_ios(name: Option<&str>) -> FileChoice {
    let (sender, receiver) = std::sync::mpsc::channel();
    let _ = sender.send(in_folder(nightjar_desktop_config::downloads_dir(), name));
    receiver
}

fn in_folder(folder: Option<PathBuf>, name: Option<&str>) -> Result<Option<PathBuf>, String> {
    let folder = folder.ok_or("This app has no folder to save files in.")?;
    Ok(Some(match name {
        Some(name) => free_path(&folder, name),
        None => folder,
    }))
}

/// `name` in `folder`, numbered when a file there has it: no dialog asks before replacing one.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let numbered = (2..).map(|n| folder.join(format!("{stem} ({n}).{extension}")));
    std::iter::once(folder.join(name))
        .chain(numbered)
        .find(|path| !path.exists())
        .expect("some number is free")
}

/// Save a new file beside shortcut exports. The share sheet can put a copy elsewhere.
#[cfg(target_os = "ios")]
pub fn share_shortcut_layout(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let folder = nightjar_desktop_config::downloads_dir()
        .ok_or_else(|| std::io::Error::other("No documents directory"))?;
    let path = free_path(&folder, "nightjar-layout.json");
    std::fs::File::create_new(&path)?.write_all(text.as_bytes())?;
    crate::ios_bridge::share_file(std::ptr::null_mut(), &path);
    Ok(())
}

/// The name an export of the shortcuts is offered or saved under.
const SHORTCUTS_FILE: &CStr = c"nightjar-shortcuts.json";

pub fn choose_json_file(window: *mut SDL_Window, save: bool) -> FileChoice {
    if cfg!(target_os = "ios") {
        return if save {
            save_on_ios(SHORTCUTS_FILE.to_str().ok())
        } else {
            choose_on_ios(Some(c"json"))
        };
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filter: SDL_DialogFileFilter,
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filter alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = Box::into_raw(Box::new(Request {
        sender,
        filter: SDL_DialogFileFilter {
            name: c"JSON files".as_ptr(),
            pattern: c"json".as_ptr(),
        },
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        if save {
            SDL_ShowSaveFileDialog(
                Some(chosen),
                request.cast(),
                window,
                &(*request).filter,
                1,
                SHORTCUTS_FILE.as_ptr(),
            );
        } else {
            SDL_ShowOpenFileDialog(
                Some(chosen),
                request.cast(),
                window,
                &(*request).filter,
                1,
                std::ptr::null(),
                false,
            );
        }
    }
    receiver
}

/// Where a backup goes (`save`), or which one to restore. Android names its file the same.
pub fn choose_backup_file(window: *mut SDL_Window, save: bool) -> FileChoice {
    if cfg!(target_os = "ios") {
        return if save {
            save_on_ios(Some("nightjar-backup.njbackup"))
        } else {
            choose_on_ios(Some(c"njbackup"))
        };
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filters: [SDL_DialogFileFilter; 2],
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filters alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = Box::into_raw(Box::new(Request {
        sender,
        filters: [
            SDL_DialogFileFilter {
                name: c"Nightjar backup".as_ptr(),
                pattern: c"njbackup".as_ptr(),
            },
            // For opening only: a Flatpak's backup has the ending its player gave it, or none.
            SDL_DialogFileFilter {
                name: c"All files".as_ptr(),
                pattern: c"*".as_ptr(),
            },
        ],
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        if save {
            SDL_ShowSaveFileDialog(
                Some(chosen),
                request.cast(),
                window,
                (&raw const (*request).filters).cast(),
                1,
                c"nightjar-backup.njbackup".as_ptr(),
            );
        } else {
            SDL_ShowOpenFileDialog(
                Some(chosen),
                request.cast(),
                window,
                (&raw const (*request).filters).cast(),
                2,
                std::ptr::null(),
                false,
            );
        }
    }
    receiver
}

/// Where to save the latency CSV (Settings → Advanced → Export latency CSV), Android's
/// `nightjar-latency.csv` offered by name.
pub fn choose_csv_file(window: *mut SDL_Window) -> FileChoice {
    if cfg!(target_os = "ios") {
        return save_on_ios(Some("nightjar-latency.csv"));
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filter: SDL_DialogFileFilter,
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filter alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = Box::into_raw(Box::new(Request {
        sender,
        filter: SDL_DialogFileFilter {
            name: c"CSV files".as_ptr(),
            pattern: c"csv".as_ptr(),
        },
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        SDL_ShowSaveFileDialog(
            Some(chosen),
            request.cast(),
            window,
            &(*request).filter,
            1,
            c"nightjar-latency.csv".as_ptr(),
        );
    }
    receiver
}

/// Opens a system file picker filtered to Adobe `.cube` 3D LUT files (`pattern = "cube"`,
/// matching SDL's extension-only filter syntax without wildcards).
pub fn choose_cube_file(window: *mut SDL_Window) -> FileChoice {
    if cfg!(target_os = "ios") {
        return choose_on_ios(Some(c"cube"));
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filter: SDL_DialogFileFilter,
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filter alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = Box::into_raw(Box::new(Request {
        sender,
        filter: SDL_DialogFileFilter {
            name: c"3D LUT files".as_ptr(),
            pattern: c"cube".as_ptr(),
        },
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        SDL_ShowOpenFileDialog(
            Some(chosen),
            request.cast(),
            window,
            &(*request).filter,
            1,
            std::ptr::null(),
            false,
        );
    }
    receiver
}

/// One picture of this device. `name` is what the dialog calls these files.
pub fn choose_picture_file(window: *mut SDL_Window, name: &str) -> FileChoice {
    if cfg!(target_os = "ios") {
        return choose_on_ios(None);
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filter: SDL_DialogFileFilter,
        _name: std::ffi::CString,
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filter and its name alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let name = std::ffi::CString::new(name).unwrap_or_default();
    let request = Box::into_raw(Box::new(Request {
        sender,
        filter: SDL_DialogFileFilter {
            name: name.as_ptr(),
            pattern: c"png;jpg;jpeg;bmp".as_ptr(),
        },
        _name: name,
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        SDL_ShowOpenFileDialog(
            Some(chosen),
            request.cast(),
            window,
            &(*request).filter,
            1,
            std::ptr::null(),
            false,
        );
    }
    receiver
}

/// Moonlight's settings file, `Moonlight.conf` or a portable copy's `Moonlight.ini`. The dialog
/// starts in `folder` where the system supports that, even one this process can't see.
pub fn choose_moonlight_file(window: *mut SDL_Window, folder: Option<&str>) -> FileChoice {
    if cfg!(target_os = "ios") {
        return choose_on_ios(None);
    }
    struct Request {
        sender: std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>,
        filter: SDL_DialogFileFilter,
        _folder: Option<std::ffi::CString>,
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once; the request keeps the filter and the folder alive until this callback.
        let request = unsafe { Box::from_raw(userdata.cast::<Request>()) };
        let _ = request.sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let folder = folder.and_then(|folder| std::ffi::CString::new(folder).ok());
    // Its text stays where it is when the request takes the string over.
    let start = folder
        .as_ref()
        .map_or(std::ptr::null(), |folder| folder.as_ptr());
    let request = Box::into_raw(Box::new(Request {
        sender,
        filter: SDL_DialogFileFilter {
            name: c"Moonlight".as_ptr(),
            pattern: c"conf;ini".as_ptr(),
        },
        _folder: folder,
    }));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        SDL_ShowOpenFileDialog(
            Some(chosen),
            request.cast(),
            window,
            &(*request).filter,
            1,
            start,
            false,
        );
    }
    receiver
}

/// A folder (`folder`) or a file of any type, to open. On iPhone and iPad the folder is Nightjar's
/// own in the Files app: another app's is not Nightjar's to write to later.
pub fn choose_path(window: *mut SDL_Window, folder: bool) -> FileChoice {
    if cfg!(target_os = "ios") {
        return if folder {
            save_on_ios(None)
        } else {
            choose_on_ios(None)
        };
    }
    type Sender = std::sync::mpsc::Sender<Result<Option<std::path::PathBuf>, String>>;
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once.
        let sender = unsafe { Box::from_raw(userdata.cast::<Sender>()) };
        let _ = sender.send(unsafe { chosen_path(files) });
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let request = Box::into_raw(Box::new(sender));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        if folder {
            SDL_ShowOpenFolderDialog(
                Some(chosen),
                request.cast(),
                window,
                std::ptr::null(),
                false,
            );
        } else {
            SDL_ShowOpenFileDialog(
                Some(chosen),
                request.cast(),
                window,
                std::ptr::null(),
                0,
                std::ptr::null(),
                false,
            );
        }
    }
    receiver
}

/// The files a callback gets from [`choose_files`]: none when the dialog was closed.
pub type FilesChosen = Box<dyn FnOnce(Result<Vec<std::path::PathBuf>, String>) + Send>;

/// Shows the system's dialog to open any number of files of any type. `done` gets them, on
/// whatever thread SDL calls back on.
pub fn choose_files(window: *mut SDL_Window, done: FilesChosen) {
    if cfg!(target_os = "ios") {
        crate::ios_bridge::pick_files(None, true, done);
        return;
    }
    unsafe extern "C" fn chosen(
        userdata: *mut std::ffi::c_void,
        files: *const *const c_char,
        _: i32,
    ) {
        // SDL calls once: NULL on an error, else a NULL-terminated list (empty when closed).
        let done = unsafe { Box::from_raw(userdata.cast::<FilesChosen>()) };
        let result = if files.is_null() {
            Err(error())
        } else {
            let mut paths = Vec::new();
            let mut at = files;
            // SAFETY: SDL's list ends with NULL and lives until this callback returns.
            while let Some(file) = unsafe { (*at).as_ref() } {
                paths.push(std::path::PathBuf::from(
                    unsafe { CStr::from_ptr(file) }
                        .to_string_lossy()
                        .into_owned(),
                ));
                at = unsafe { at.add(1) };
            }
            Ok(paths)
        };
        done(result);
    }
    let request = Box::into_raw(Box::new(done));
    // SAFETY: invoked on the UI thread; SDL owns the callback's lifetime.
    unsafe {
        SDL_ShowOpenFileDialog(
            Some(chosen),
            request.cast(),
            window,
            std::ptr::null(),
            0,
            std::ptr::null(),
            true,
        )
    };
}

/// How many samples per channel an audio device takes at once unless its open asks for less
/// (`SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES`): 10 ms at 48 kHz.
pub const AUDIO_FRAMES: &CStr = c"480";

pub fn set_hint(name: *const c_char, value: &CStr) {
    // SAFETY: both are NUL-terminated strings.
    unsafe { SDL_SetHint(name, value.as_ptr()) };
}

/// Serializes mutations of SDL's process-global `SDL_HINT_AUDIO_CATEGORY` across open calls
/// and stream `AVAudioSession` ownership changes.
static AUDIO_CATEGORY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// True while `ios_bridge` owns `AVAudioSession` for an active stream on iOS/tvOS, keeping
/// `SDL_HINT_AUDIO_CATEGORY = "external"` so SDL CoreAudio (`ios-audio-session-close.patch`)
/// leaves `nj_ios_audio_configure`'s category, mode, and Bluetooth options untouched.
static EXTERNAL_AUDIO_SESSION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Applies the baseline non-interface `SDL_HINT_AUDIO_CATEGORY` (`"external"` while `ios_bridge`
/// owns the stream `AVAudioSession`, otherwise unset). Caller must hold `AUDIO_CATEGORY_LOCK`.
unsafe fn apply_non_interface_audio_category() {
    if EXTERNAL_AUDIO_SESSION.load(std::sync::atomic::Ordering::Acquire) {
        // SAFETY: caller holds `AUDIO_CATEGORY_LOCK`; both strings are static and NUL-terminated.
        unsafe { SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, c"external".as_ptr()) };
    } else {
        // SAFETY: caller holds `AUDIO_CATEGORY_LOCK`; the key is a static C string.
        unsafe { SDL_ResetHint(SDL_HINT_AUDIO_CATEGORY) };
    }
}

/// Marks whether `ios_bridge` currently owns `AVAudioSession` on iOS/tvOS. While `owned` is true,
/// `SDL_HINT_AUDIO_CATEGORY` stays `"external"` across stream playback, microphone, and controller
/// device opens and closes so SDL never overwrites the app's session configuration or re-enables
/// Bluetooth HFP (`0x4`).
pub fn set_external_audio_session(owned: bool) {
    let _guard = AUDIO_CATEGORY_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    EXTERNAL_AUDIO_SESSION.store(owned, std::sync::atomic::Ordering::Release);
    // SAFETY: `AUDIO_CATEGORY_LOCK` is held.
    unsafe { apply_non_interface_audio_category() };
}

/// SDL's CoreAudio backend reads `SDL_HINT_AUDIO_CATEGORY` inside `UpdateAudioSession` when a
/// physical device opens or closes (`src/audio/coreaudio/SDL_coreaudio.m`; the vendored
/// `ios-audio-session-close.patch` keeps closing the last device from switching categories and
/// respects `"external"` while `ios_bridge` owns a stream session). Below, the interface's own
/// device opens with `ambient`: it follows the silent switch and mixes with other apps' audio
/// without ducking it. A mutex serializes category changes with [`with_default_audio_category`]
/// and [`set_external_audio_session`] across threads, and the baseline hint is restored before
/// releasing the lock so no other open inherits `"ambient"`.
pub fn with_interface_audio_category<T>(open: impl FnOnce() -> T) -> T {
    let _guard = AUDIO_CATEGORY_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    #[cfg(not(target_os = "tvos"))]
    let _restore = {
        struct RestoreAudioCategory;
        impl Drop for RestoreAudioCategory {
            fn drop(&mut self) {
                // SAFETY: `AUDIO_CATEGORY_LOCK` is still held (dropped after `_restore`).
                unsafe { apply_non_interface_audio_category() };
            }
        }
        // SAFETY: serialized by `AUDIO_CATEGORY_LOCK`; both strings are static and NUL-terminated.
        unsafe { SDL_SetHint(SDL_HINT_AUDIO_CATEGORY, c"ambient".as_ptr()) };
        RestoreAudioCategory
    };
    open()
}

/// Applies the non-interface `SDL_HINT_AUDIO_CATEGORY` before a stream, microphone, controller or
/// Work audio device opens: `"external"` while `ios_bridge` owns an active stream `AVAudioSession`,
/// or unset so SDL chooses its normal playback/play-and-record category outside a stream.
/// Serialized with [`with_interface_audio_category`] and [`set_external_audio_session`] so
/// concurrent opens cannot race on the process-global `SDL_HINT_AUDIO_CATEGORY` hint.
pub fn with_default_audio_category<T>(open: impl FnOnce() -> T) -> T {
    let _guard = AUDIO_CATEGORY_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // SAFETY: `AUDIO_CATEGORY_LOCK` is held.
    unsafe { apply_non_interface_audio_category() };
    open()
}

/// macOS only: SDL's value for `SDL_HINT_VIDEO_MAC_FULLSCREEN_SPACES`, or None where it does not
/// apply or SDL's default (Spaces) is wanted. Fullscreen through a Space stops below the camera
/// housing of a notched MacBook, so the stream is shrunk (nightjar issue 136); SDL's own
/// fullscreen (a borderless window over the whole display, above the menu bar) draws into the
/// notch area. The cost: a fullscreen window gets no Space of its own, no Mission Control entry,
/// no three-finger swipe to and from it, and sits above the normal window layer (25, not 0),
/// where screen sharing apps don't list it as an app; the window's green button zooms instead of
/// entering fullscreen. Window's Own Space (`own_space`) keeps SDL's default for those; then
/// every fullscreen without a display mode of its own (Own Space, Borderless, the launcher, the
/// green button) goes to a Space, and only Fullscreen's exclusive mode stays out of Spaces (SDL
/// never puts one in a Space). SDL reads it once, in `SDL_Init`, and the choice is the whole
/// app's: asking for SDL's own fullscreen per window while Spaces are on would mean an exclusive
/// mode, whose switch fades the display to black even at the desktop's own mode.
pub fn fullscreen_spaces_hint(macos: bool, own_space: bool) -> Option<&'static CStr> {
    (macos && !own_space).then_some(c"0")
}

static FULLSCREEN_SPACES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Before `SDL_Init` (see `fullscreen_spaces_hint`): `own_space` is the main Window setting's
/// Own Space at start.
pub fn fullscreen_spaces(own_space: bool) {
    let macos = cfg!(target_os = "macos");
    FULLSCREEN_SPACES.store(macos && own_space, std::sync::atomic::Ordering::Relaxed);
    if let Some(value) = fullscreen_spaces_hint(macos, own_space) {
        set_hint(SDL_HINT_VIDEO_MAC_FULLSCREEN_SPACES, value);
    }
}

/// Whether this run's fullscreen windows go to a Space of their own (macOS, started with Own Space).
pub fn fullscreen_spaces_on() -> bool {
    FULLSCREEN_SPACES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Candidate display mode for density-aware exclusive fullscreen matching.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FullscreenModeCandidate {
    pub w: i32,
    pub h: i32,
    pub pixel_density: f32,
    pub refresh_rate: f32,
}

impl FullscreenModeCandidate {
    /// Physical backing pixels (`w * pixel_density`, `h * pixel_density`).
    pub fn backing_pixels(self) -> (i32, i32) {
        let density = if self.pixel_density.is_finite() && self.pixel_density > 0.0 {
            self.pixel_density
        } else {
            1.0
        };
        (
            (self.w.max(0) as f32 * density).round() as i32,
            (self.h.max(0) as f32 * density).round() as i32,
        )
    }

    /// Whether the mode counts in points that are not pixels: a scaled desktop's own.
    fn scaled(self) -> bool {
        self.pixel_density.is_finite()
            && self.pixel_density > 0.0
            && (self.pixel_density - 1.0).abs() > 0.001
    }
}

/// What SDL does with a fullscreen window's display mode here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FullscreenModes {
    /// The display switches to it (Windows, X11).
    Switch,
    /// The display switches to it, at a price (`needs_display_mode_switch`).
    MacSwitch,
    /// Wayland: no display switches. The window only gets a surface of the mode's `w` x `h`, which
    /// the compositor enlarges to the screen, at the refresh the desktop has. That surface has
    /// density 1 whatever the mode says (SDL's `GetBufferSize`): a desktop at 200 % lists its 4K
    /// screen as 3840x2160 and as 1920x1080 at density 2, and the second gives 1920x1080 pixels.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Surface,
}

impl FullscreenModes {
    fn here() -> Self {
        if cfg!(target_os = "macos") {
            return Self::MacSwitch;
        }
        #[cfg(target_os = "linux")]
        if video_driver_is("wayland") {
            return Self::Surface;
        }
        Self::Switch
    }
}

/// The entry of `modes` a stream of `target` (pixels, refresh) takes for exclusive fullscreen on
/// `desktop`, or none to stay borderless.
///
/// On Wayland a surface as large as a scaled desktop's screen is borderless fullscreen's own, and
/// that one keeps the desktop's density, so Nightjar's menus and the pointer keep their size.
fn exclusive_mode(
    system: FullscreenModes,
    desktop: Option<FullscreenModeCandidate>,
    modes: &[FullscreenModeCandidate],
    target: (i32, i32, f32),
) -> Option<usize> {
    let macos = system == FullscreenModes::MacSwitch;
    let geometry = |mode: FullscreenModeCandidate| (mode.w, mode.h, mode.pixel_density);
    let (places, eligible): (Vec<usize>, Vec<FullscreenModeCandidate>) = modes
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, mode)| match system {
            FullscreenModes::Surface => !mode.scaled(),
            _ => compatible_fullscreen_geometry(macos, desktop.map(geometry), geometry(*mode)),
        })
        .unzip();
    let density = desktop.map(|mode| mode.pixel_density);
    let picked = pick_exclusive_fullscreen_mode(&eligible, target.0, target.1, target.2, density)?;
    let chosen = eligible[picked];
    let worth_it = match system {
        FullscreenModes::Surface => !fills_scaled_desktop(desktop, chosen),
        _ => needs_display_mode_switch(macos, desktop, chosen, target),
    };
    worth_it.then(|| places[picked])
}

/// Whether `chosen` has all the pixels of a scaled `desktop`. The desktop's points are rounded, so
/// its pixels are known to within a point.
fn fills_scaled_desktop(
    desktop: Option<FullscreenModeCandidate>,
    chosen: FullscreenModeCandidate,
) -> bool {
    desktop.filter(|mode| mode.scaled()).is_some_and(|mode| {
        let (w, h) = mode.backing_pixels();
        let point = mode.pixel_density.ceil() as i32;
        chosen.w + point >= w && chosen.h + point >= h
    })
}

/// Returns whether `candidate` `(w, h, pixel_density)` is eligible for an exclusive
/// `SDL_SetWindowFullscreenMode` switch on `current`.
///
/// On macOS, `SDL_cocoamodes.m` merges duplicate HiDPI `CGDisplayModeRef`s from
/// `kCGDisplayShowDuplicateLowResolutionModes` without preserving `IOFlags`, display mode IDs,
/// HDR, or third-party virtual-scaling metadata, and applies the first duplicate via
/// `CGDisplaySetDisplayMode`. Switching modes on a scaled/HiDPI macOS display (or switching
/// between unscaled and HiDPI) can misposition the Cocoa window, drop HDR/scaling state, or
/// trigger a DisplayPort/DCP link retrain that destabilizes WindowServer (nightjar#355).
/// Keep borderless fullscreen on scaled macOS displays (`pixel_density > 1.0`) and allow
/// exclusive mode switches only between unscaled `1.0x` modes.
fn compatible_fullscreen_geometry(
    macos: bool,
    current: Option<(i32, i32, f32)>,
    candidate: (i32, i32, f32),
) -> bool {
    if !macos {
        return true;
    }
    if candidate.2.is_finite() && candidate.2 > 1.0 {
        return false;
    }
    let Some((_, _, scale)) = current else {
        return true;
    };
    !scale.is_finite() || scale <= 1.0
}

/// Returns whether applying `chosen` via `SDL_SetWindowFullscreenMode` brings the stream (its
/// pixels and refresh in `target`) anything, rather than being a switch that should stay borderless.
///
/// Non-macOS platforms always apply `chosen` (on Windows, exclusive fullscreen also changes DWM
/// composition bypass and presentation timing even when the mode matches the desktop).
/// On macOS, SDL3's `SDL_SetDisplayModeForDisplay` skips `Cocoa_SetDisplayMode` only on pointer
/// equality (`mode == display->current_mode`), which is always false between
/// `SDL_GetFullscreenDisplayModes` entries and `&display->desktop_mode`. Passing an already-active
/// mode still runs `CGDisplayFade` and `CGDisplaySetDisplayMode` on stream start and exit.
/// Every switch also sets up the link to an external display again. In the report of nightjar#355
/// that happened three seconds into the stream, the display coprocessor stopped answering within a
/// minute, and macOS restarted the Mac. So a display keeps a mode that already shows all of the
/// stream evenly, and switches only for more of its pixels, for a refresh it lacks, or away from a
/// refresh that is no whole multiple of the stream's rate (60 fps on 144 Hz), where pictures would
/// stay for two and three refreshes in turn.
fn needs_display_mode_switch(
    macos: bool,
    current: Option<FullscreenModeCandidate>,
    chosen: FullscreenModeCandidate,
    target: (i32, i32, f32),
) -> bool {
    if !macos {
        return true;
    }
    if chosen.pixel_density.is_finite() && chosen.pixel_density > 1.0 {
        return false;
    }
    let Some(cur) = current else {
        return true;
    };
    if cur.pixel_density.is_finite() && cur.pixel_density > 1.0 {
        return false;
    }
    let (width, height, refresh_hz) = target;
    let more_pixels = chosen.w.min(width) > cur.w || chosen.h.min(height) > cur.h;
    // A display that does not tell its refresh (0) is left alone.
    let faster = cur.refresh_rate > 0.0
        && cur.refresh_rate + 0.5 < refresh_hz
        && cur.refresh_rate + 0.5 < chosen.refresh_rate;
    let evener = cur.refresh_rate > 0.0
        && !shows_evenly(cur.refresh_rate, refresh_hz)
        && shows_evenly(chosen.refresh_rate, refresh_hz);
    more_pixels || faster || evener
}

/// Whether each picture of a stream at `fps` stays for the same number of a display's refreshes.
/// `nightjar_policy::vsync::rate_multiple` stops at the 4 a swap chain can hold; a 360 Hz display
/// shows 60 fps evenly all the same.
fn shows_evenly(refresh_hz: f32, fps: f32) -> bool {
    let (refresh_hz, fps) = (f64::from(refresh_hz), f64::from(fps));
    let multiple = (refresh_hz / fps).round();
    multiple >= 1.0
        && (refresh_hz - fps * multiple).abs()
            <= nightjar_policy::vsync::RATE_TOLERANCE_HZ * multiple
}

/// Returns whether a fullscreen window's logical position and size cover `display_bounds`
/// `(x, y, w, h)` within 1 logical point for fractional-scale rounding.
fn fullscreen_covers_display(
    win_pos: (i32, i32),
    win_size: (i32, i32),
    display_bounds: (i32, i32, i32, i32),
) -> bool {
    let (dx, dy, dw, dh) = display_bounds;
    if dw <= 0 || dh <= 0 || win_size.0 <= 0 || win_size.1 <= 0 {
        return false;
    }
    (win_pos.0 - dx).abs() <= 1
        && (win_pos.1 - dy).abs() <= 1
        && (win_size.0 - dw).abs() <= 1
        && (win_size.1 - dh).abs() <= 1
}

/// Selects the best exclusive fullscreen mode index for a stream of physical pixel size
/// `(target_w_px, target_h_px)` at `target_refresh_hz`.
///
/// Unlike `SDL_GetClosestFullscreenDisplayMode` — which compares requested dimensions against
/// logical point dimensions (`mode.w`, `mode.h`) and rejects HiDPI modes like macOS Retina or
/// BetterDisplay `2240x1260@2x` for a `2560x1440` stream (nightjar#355) — this matches in
/// physical backing pixels while preferring exact matches, meeting the target refresh rate,
/// and preserving the current desktop density on ties.
pub fn pick_exclusive_fullscreen_mode(
    modes: &[FullscreenModeCandidate],
    target_w_px: i32,
    target_h_px: i32,
    target_refresh_hz: f32,
    preferred_density: Option<f32>,
) -> Option<usize> {
    if target_w_px <= 0 || target_h_px <= 0 {
        return None;
    }
    let want_hz = if target_refresh_hz.is_finite() && target_refresh_hz > 0.0 {
        target_refresh_hz
    } else {
        0.0
    };
    let pref_density = preferred_density.filter(|d| d.is_finite() && *d > 0.0);

    modes
        .iter()
        .enumerate()
        .filter_map(|(idx, mode)| {
            let (px_w, px_h) = mode.backing_pixels();
            if px_w < target_w_px || px_h < target_h_px {
                return None;
            }
            let exact_px = u8::from(px_w != target_w_px || px_h != target_h_px);
            let excess_px = (px_w - target_w_px) as i64 + (px_h - target_h_px) as i64;
            let hz = if mode.refresh_rate.is_finite() && mode.refresh_rate > 0.0 {
                mode.refresh_rate
            } else {
                0.0
            };
            let below_target_hz = u8::from(want_hz > 0.0 && hz + 0.5 < want_hz);
            let hz_delta_chz = if want_hz > 0.0 {
                ((hz - want_hz).abs() * 100.0).round() as i64
            } else {
                0
            };
            let density = if mode.pixel_density.is_finite() && mode.pixel_density > 0.0 {
                mode.pixel_density
            } else {
                1.0
            };
            let density_delta = match pref_density {
                Some(pref) => ((density - pref).abs() * 100.0).round() as i64,
                None => ((density - 1.0).abs() * 100.0).round() as i64,
            };
            Some((
                (
                    exact_px,
                    excess_px,
                    below_target_hz,
                    hz_delta_chz,
                    density_delta,
                    idx,
                ),
                idx,
            ))
        })
        .min_by_key(|(key, _)| *key)
        .map(|(_, idx)| idx)
}

unsafe fn window_covers_display(window: *mut SDL_Window) -> Option<bool> {
    // SAFETY: caller guarantees `window` is live on the main thread.
    unsafe {
        let id = SDL_GetDisplayForWindow(window);
        if id.0 == 0 {
            return None;
        }
        let mut bounds: SDL_Rect = std::mem::zeroed();
        if !SDL_GetDisplayBounds(id, &mut bounds) {
            return None;
        }
        let (mut wx, mut wy, mut ww, mut wh) = (0, 0, 0, 0);
        if !SDL_GetWindowPosition(window, &mut wx, &mut wy)
            || !SDL_GetWindowSize(window, &mut ww, &mut wh)
        {
            return None;
        }
        let display = (bounds.x, bounds.y, bounds.w, bounds.h);
        Some(fullscreen_covers_display((wx, wy), (ww, wh), display))
    }
}

fn sdl_error_text() -> String {
    // SAFETY: SDL_GetError returns a valid static/thread-local C string.
    unsafe {
        let ptr = SDL_GetError();
        if ptr.is_null() {
            "unknown SDL error".to_owned()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

/// Applies exclusive fullscreen with density-aware mode selection, falling back to borderless
/// fullscreen when no compatible mode exists, the active macOS mode is scaled or already matches,
/// a scaled Wayland desktop's whole screen is what the mode would give ([`exclusive_mode`]), or the
/// transition fails to cover the display.
///
/// # Safety
/// Must be called on the main thread with a live `window`.
pub unsafe fn enter_exclusive_fullscreen(
    window: *mut SDL_Window,
    target_w_px: i32,
    target_h_px: i32,
    target_refresh_hz: f32,
) {
    // SAFETY: caller guarantees `window` is live on the main thread.
    unsafe {
        let id = SDL_GetDisplayForWindow(window);
        let current = SDL_GetCurrentDisplayMode(id)
            .as_ref()
            .map(|m| FullscreenModeCandidate {
                w: m.w,
                h: m.h,
                pixel_density: m.pixel_density,
                refresh_rate: m.refresh_rate,
            });
        let skip_macos_scaled = cfg!(target_os = "macos")
            && current.is_some_and(|m| m.pixel_density.is_finite() && m.pixel_density > 1.0);
        let mut applied_exclusive = false;
        if !skip_macos_scaled {
            let mut count = 0;
            let list = SDL_GetFullscreenDisplayModes(id, &mut count);
            if !list.is_null() && count > 0 {
                let (mode_ptrs, modes): (
                    Vec<*const SDL_DisplayMode>,
                    Vec<FullscreenModeCandidate>,
                ) = (0..count as usize)
                    .filter_map(|i| {
                        let ptr: *const SDL_DisplayMode = *list.add(i);
                        let m = ptr.as_ref()?;
                        let mode = FullscreenModeCandidate {
                            w: m.w,
                            h: m.h,
                            pixel_density: m.pixel_density,
                            refresh_rate: m.refresh_rate,
                        };
                        Some((ptr, mode))
                    })
                    .unzip();
                if let Some(idx) = exclusive_mode(
                    FullscreenModes::here(),
                    current,
                    &modes,
                    (target_w_px, target_h_px, target_refresh_hz),
                ) {
                    let chosen = modes[idx];
                    if SDL_SetWindowFullscreenMode(window, mode_ptrs[idx]) {
                        applied_exclusive = true;
                    } else {
                        eprintln!(
                            "nightjar: SDL_SetWindowFullscreenMode({}x{}@{:.2}x {:.2}Hz) failed: {}; falling back to borderless",
                            chosen.w,
                            chosen.h,
                            chosen.pixel_density,
                            chosen.refresh_rate,
                            sdl_error_text()
                        );
                    }
                }
                SDL_free(list.cast());
            } else if !list.is_null() {
                SDL_free(list.cast());
            }
        }
        if !applied_exclusive {
            set_window_fullscreen(window, true);
            sync_window(window);
            return;
        }
        let entered = SDL_SetWindowFullscreen(window, true);
        if !entered {
            eprintln!(
                "nightjar: SDL_SetWindowFullscreen(true) failed: {}",
                sdl_error_text()
            );
        }
        let synced = entered && SDL_SyncWindow(window);
        if entered && !synced {
            eprintln!(
                "nightjar: SDL_SyncWindow after exclusive fullscreen failed: {}",
                sdl_error_text()
            );
        }
        let is_fullscreen = (SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN) != 0;
        // A Wayland compositor need not expose the window's screen position.
        let macos = cfg!(target_os = "macos");
        let mut misplaced = macos && window_covers_display(window) == Some(false);
        if misplaced && synced && is_fullscreen {
            // SDL placed the window by the height the display had before the switch. The same mode
            // again only places it anew; going back would switch the display a second time at once.
            SDL_SetWindowFullscreenMode(window, SDL_GetWindowFullscreenMode(window));
            misplaced = window_covers_display(window) == Some(false);
        }
        if !entered || !synced || !is_fullscreen || misplaced {
            eprintln!(
                "nightjar: exclusive fullscreen did not cover the display; retrying borderless fullscreen"
            );
            if !SDL_SetWindowFullscreenMode(window, std::ptr::null()) {
                eprintln!(
                    "nightjar: SDL_SetWindowFullscreenMode(borderless) failed: {}",
                    sdl_error_text()
                );
            }
            if !SDL_SetWindowFullscreen(window, true) {
                eprintln!(
                    "nightjar: borderless fallback SDL_SetWindowFullscreen(true) failed: {}",
                    sdl_error_text()
                );
            } else if !SDL_SyncWindow(window) {
                eprintln!(
                    "nightjar: borderless fallback SDL_SyncWindow failed: {}",
                    sdl_error_text()
                );
            }
        }
    }
}

/// Applies borderless fullscreen (or exits fullscreen when `fullscreen` is false) and logs any
/// SDL transition failure instead of ignoring return values. Skips redundant SDL fullscreen
/// transitions when the window already matches the requested borderless/windowed state and covers
/// the current display.
///
/// # Safety
/// Must be called on the main thread with a live `window`.
pub unsafe fn set_window_fullscreen(window: *mut SDL_Window, fullscreen: bool) {
    // SAFETY: caller guarantees `window` is live on the main thread.
    unsafe {
        let is_fullscreen = (SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN) != 0;
        let has_exclusive_mode = !SDL_GetWindowFullscreenMode(window).is_null();
        if fullscreen && is_fullscreen && !has_exclusive_mode {
            if window_covers_display(window) != Some(false) {
                return;
            }
        } else if !fullscreen && !is_fullscreen && !has_exclusive_mode {
            return;
        }
        if has_exclusive_mode && !SDL_SetWindowFullscreenMode(window, std::ptr::null()) {
            eprintln!(
                "nightjar: SDL_SetWindowFullscreenMode(null) failed: {}",
                sdl_error_text()
            );
        }
        if !SDL_SetWindowFullscreen(window, fullscreen) {
            eprintln!(
                "nightjar: SDL_SetWindowFullscreen({fullscreen}) failed: {}",
                sdl_error_text()
            );
        }
    }
}

/// Synchronizes pending window-state changes, logging if SDL reports failure.
///
/// # Safety
/// Must be called on the main thread with a live `window`.
pub unsafe fn sync_window(window: *mut SDL_Window) {
    // SAFETY: caller guarantees `window` is live on the main thread.
    unsafe {
        if !SDL_SyncWindow(window) {
            eprintln!("nightjar: SDL_SyncWindow failed: {}", sdl_error_text());
        }
    }
}

/// While streaming, Alt+F4 goes to the PC's game instead of closing Nightjar, as in Moonlight
/// (and V+): the stream's own quit shortcut and the window's close button still end it.
pub fn alt_f4_to_host(streaming: bool) {
    set_hint(
        SDL_HINT_WINDOWS_CLOSE_ON_ALT_F4,
        if streaming { c"0" } else { c"1" },
    );
}

/// Before SDL starts: SDL would keep the screen awake for as long as a window exists ("Playing a
/// game" on a Linux desktop, nightjar#132), so the launcher lets it sleep and
/// [`keep_screen_awake`] holds it only while a stream runs.
pub fn screen_sleeps_outside_streams() {
    set_hint(SDL_HINT_VIDEO_ALLOW_SCREENSAVER, c"1");
    set_hint(
        SDL_HINT_SCREENSAVER_INHIBIT_ACTIVITY_NAME,
        c"Streaming a game",
    );
}

/// While streaming the screen stays awake: the desktop counts no controller input as activity.
pub fn keep_screen_awake(streaming: bool) {
    // SAFETY: plain SDL calls; without the video subsystem they only return false.
    unsafe {
        if streaming {
            SDL_DisableScreenSaver();
        } else {
            SDL_EnableScreenSaver();
        }
    }
}

/// How long the launcher keeps the screen awake after the last controller input or the end of a
/// stream: the desktop counts no controller input as activity, so a couch player browsing games
/// with a controller would see the screen dim and blank.
pub const LAUNCHER_AWAKE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The launcher's hold on the screen: awake for [`LAUNCHER_AWAKE`] after controller input or a
/// stream and while something needs it, then free to sleep.
#[derive(Default)]
pub struct LauncherAwake {
    until: Option<std::time::Instant>,
}

impl LauncherAwake {
    /// Controller input arrived, or a stream ended.
    pub fn active(&mut self, now: std::time::Instant) {
        self.until = Some(now + LAUNCHER_AWAKE);
    }

    /// Whether the launcher holds the screen awake at `now`.
    pub fn wants(&self, now: std::time::Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    /// Sets SDL's screen saver to [`Self::wants`], or off while `needed`, on each launcher frame
    /// (never during a stream, which holds the screen itself).
    pub fn apply(&self, now: std::time::Instant, needed: bool) {
        let want = needed || self.wants(now);
        // SAFETY: a plain SDL query.
        if want == unsafe { SDL_ScreenSaverEnabled() } {
            keep_screen_awake(want);
        }
    }
}

/// The system's preferred languages, most preferred first, as lower-case codes with the country
/// when the system names one ("de", "pt-br", "zh-tw").
pub fn preferred_languages() -> Vec<String> {
    let mut count = 0;
    let mut out = Vec::new();
    // SAFETY: SDL returns a NULL-terminated array of locales that we free, or NULL.
    unsafe {
        let list = SDL_GetPreferredLocales(&mut count);
        if list.is_null() {
            return out;
        }
        for i in 0..usize::try_from(count).unwrap_or(0) {
            let locale = *list.add(i);
            if !locale.is_null() && !(*locale).language.is_null() {
                let mut code = CStr::from_ptr((*locale).language)
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if !(*locale).country.is_null() {
                    let country = CStr::from_ptr((*locale).country)
                        .to_string_lossy()
                        .to_ascii_lowercase();
                    if !country.is_empty() {
                        code = format!("{code}-{country}");
                    }
                }
                out.push(code);
            }
        }
        SDL_free(list.cast());
    }
    out
}

/// Measurement runs on one PC (`NIGHTJAR_EXCLUDE_FROM_CAPTURE=1`): keeps the window out of
/// screen capture, so a host capturing this display does not see the stream it is sending and
/// the client's presents do not change the host's capture rate. No effect elsewhere.
pub fn exclude_from_capture_if_asked(window: *mut SDL_Window) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
        };
        if !std::env::var_os("NIGHTJAR_EXCLUDE_FROM_CAPTURE").is_some_and(|v| v == "1") {
            return;
        }
        // SAFETY: a live window; the property is its HWND.
        let hwnd = unsafe {
            SDL_GetPointerProperty(
                SDL_GetWindowProperties(window),
                SDL_PROP_WINDOW_WIN32_HWND_POINTER,
                std::ptr::null_mut(),
            )
        };
        // SAFETY: the window belongs to this process, which is what the call requires.
        if let Err(error) = unsafe { SetWindowDisplayAffinity(HWND(hwnd), WDA_EXCLUDEFROMCAPTURE) }
        {
            eprintln!("nightjar: could not keep the window out of screen capture: {error}");
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// The title bar's DWM attributes, in the order they are set: dark mode first, which Windows 10
/// has (20H1 and later as 20, earlier as [`title_bar_fallback`]), then the caption, border and title colours, which only Windows 11 has.
/// Colours are COLORREFs (0x00BBGGRR). The border takes the background too, so a maximized or
/// snapped window shows one dark surface from the caption down.
#[cfg_attr(not(windows), allow(dead_code))]
fn title_bar_attributes(background: [u8; 3], text: [u8; 3]) -> [(i32, u32); 4] {
    let colorref = |c: [u8; 3]| u32::from(c[0]) | u32::from(c[1]) << 8 | u32::from(c[2]) << 16;
    // DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR.
    [
        (20, 1),
        (34, colorref(background)),
        (35, colorref(background)),
        (36, colorref(text)),
    ]
}

/// The number an older Windows knows a refused title bar attribute by: Windows 10 1809 to 1909
/// take immersive dark mode only as 19, before it became 20.
#[cfg_attr(not(windows), allow(dead_code))]
fn title_bar_fallback(attribute: i32) -> Option<i32> {
    (attribute == 20).then_some(19)
}

/// What a refused title bar attribute needs, for the log.
#[cfg_attr(not(windows), allow(dead_code))]
fn title_bar_needs(attribute: i32) -> &'static str {
    if attribute == 20 {
        "Windows 10 1809 or later"
    } else {
        "Windows 11"
    }
}

/// Gives the Windows title bar the launcher's colours: dark mode and the page's background as the
/// caption, so a maximized window does not wear a white or accent-coloured bar over the dark page.
/// The page stays opaque: Mica would only show where the caption colour is not set, and the
/// caption matching the page is the point. Windows 10 takes dark mode only; each attribute it
/// refuses is logged once per call (calls come only when the palette changes). Elsewhere a no-op.
pub fn blend_title_bar(window: *mut SDL_Window, background: [u8; 3], text: [u8; 3]) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
        // SAFETY: a live window; the property is its HWND.
        let hwnd = unsafe {
            SDL_GetPointerProperty(
                SDL_GetWindowProperties(window),
                SDL_PROP_WINDOW_WIN32_HWND_POINTER,
                std::ptr::null_mut(),
            )
        };
        if hwnd.is_null() {
            eprintln!("nightjar: title bar colours: the window has no HWND");
            return;
        }
        // SAFETY: the window belongs to this process; the value is a 4-byte BOOL or COLORREF.
        let apply = |attribute: i32, value: u32| unsafe {
            DwmSetWindowAttribute(
                HWND(hwnd),
                DWMWINDOWATTRIBUTE(attribute),
                (&raw const value).cast(),
                4,
            )
        };
        for (attribute, value) in title_bar_attributes(background, text) {
            let set =
                apply(attribute, value).or_else(|error| match title_bar_fallback(attribute) {
                    Some(older) => apply(older, value).map_err(|_| error),
                    None => Err(error),
                });
            if let Err(error) = set {
                eprintln!(
                    "nightjar: title bar attribute {attribute} not set (needs {}): {error}",
                    title_bar_needs(attribute)
                );
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (window, background, text);
}

/// The window's icon from straight RGBA pixels (Windows uses the executable's `.ico`; macOS
/// uses `Nightjar.icns` from the app bundle).
#[cfg(target_os = "linux")]
pub fn set_icon(window: *mut SDL_Window, rgba: &[u8], size: i32) {
    // SAFETY: the surface borrows `rgba` only for the call.
    unsafe {
        let surface = SDL_CreateSurfaceFrom(
            size,
            size,
            SDL_PIXELFORMAT_RGBA32,
            rgba.as_ptr() as *mut _,
            size * 4,
        );
        if !surface.is_null() {
            SDL_SetWindowIcon(window, surface);
            SDL_DestroySurface(surface);
        }
    }
}

/// Pixels copied out of the renderer, ready to encode on any thread.
pub struct CapturedScreenshot {
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

/// Copies the renderer's current back buffer out (call before presenting). This is the part
/// that must stay on the render thread; the PNG encode below is the slow part and does not.
pub fn capture_screenshot(renderer: *mut SDL_Renderer) -> Result<CapturedScreenshot, String> {
    // SAFETY: SDL surface calls on a live renderer; the surface is freed before returning.
    unsafe {
        let surface = SDL_RenderReadPixels(renderer, std::ptr::null());
        if surface.is_null() {
            return Err(error());
        }
        #[cfg(windows)]
        mark_drawn_light(renderer, surface);
        let rgba = SDL_ConvertSurface(surface, SDL_PIXELFORMAT_RGBA32);
        SDL_DestroySurface(surface);
        if rgba.is_null() {
            return Err(error());
        }
        let s = &*rgba;
        let (w, h, pitch) = (s.w as usize, s.h as usize, s.pitch as usize);
        let mut pixels = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let row = std::slice::from_raw_parts((s.pixels as *const u8).add(y * pitch), w * 4);
            pixels.extend_from_slice(row);
        }
        SDL_DestroySurface(rgba);
        Ok(CapturedScreenshot {
            pixels,
            width: w as u32,
            height: h as u32,
        })
    }
}

/// Copies the renderer's current back buffer into a tight RGBA8888 buffer in memory
/// without encoding PNG or writing to disk. Call before presenting on the render thread.
pub fn capture_frame_rgba(renderer: *mut SDL_Renderer) -> Result<(u32, u32, Vec<u8>), String> {
    let CapturedScreenshot {
        pixels,
        width,
        height,
    } = capture_screenshot(renderer)?;
    Ok((width, height, pixels))
}

/// Encodes captured pixels as a PNG at `path`. Scripted demo exports can be
/// arbitrary filenames, and never trigger cleanup in their destination.
fn encode_screenshot(captured: CapturedScreenshot, path: &Path) -> Result<PathBuf, String> {
    let CapturedScreenshot {
        mut pixels,
        width,
        height,
    } = captured;
    for p in pixels.chunks_mut(4) {
        p[3] = 255;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    if !KEEPS_ALL_SCREENSHOTS
        && managed_screenshot(path)
        && let Some(dir) = path.parent()
    {
        trim_screenshots(dir);
    }
    Ok(path.to_path_buf())
}

/// Saves the renderer's current back buffer as a PNG (call before presenting), encoding on
/// the caller's thread. Prefer [`screenshot_async`] so a 4K encode never stalls presenting.
pub fn screenshot(renderer: *mut SDL_Renderer, path: &Path) -> Result<(), String> {
    encode_screenshot(capture_screenshot(renderer)?, path).map(|_| ())
}

/// Finished background screenshot encodes, oldest first, for the UI thread to toast.
type ScreenshotResults = VecDeque<Result<PathBuf, String>>;
static SCREENSHOT_RESULTS: OnceLock<Mutex<ScreenshotResults>> = OnceLock::new();

fn screenshot_results() -> &'static Mutex<ScreenshotResults> {
    SCREENSHOT_RESULTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn push_screenshot_result(result: Result<PathBuf, String>) {
    screenshot_results()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(result);
}

/// Drains the background encodes finished since the last call.
pub fn take_screenshot_results() -> Vec<Result<PathBuf, String>> {
    screenshot_results()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain(..)
        .collect()
}

fn spawn_screenshot_encode(
    captured: CapturedScreenshot,
    path: PathBuf,
    on_done: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("nightjar-screenshot".into())
        .spawn(move || {
            push_screenshot_result(encode_screenshot(captured, &path));
            on_done();
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Captures the back buffer now and encodes the PNG on a `nightjar-screenshot` thread, so
/// presenting never waits on compression. The outcome arrives through
/// [`take_screenshot_results`] for the caller to surface; only the capture itself can fail
/// synchronously here. Calls `on_done` once the result has been pushed.
pub fn screenshot_async_with_waker(
    renderer: *mut SDL_Renderer,
    path: PathBuf,
    on_done: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    let captured = capture_screenshot(renderer)?;
    spawn_screenshot_encode(captured, path, on_done)
}

/// Captures the back buffer now and encodes the PNG on a `nightjar-screenshot` thread, so
/// presenting never waits on compression. The outcome arrives through
/// [`take_screenshot_results`] for the caller to surface; only the capture itself can fail
/// synchronously here.
pub fn screenshot_async(renderer: *mut SDL_Renderer, path: PathBuf) -> Result<(), String> {
    screenshot_async_with_waker(renderer, path, || {})
}

/// iPhone and iPad: the folder is the player's own, in the Files app, and a picture there goes only
/// when they delete it.
const KEEPS_ALL_SCREENSHOTS: bool = cfg!(target_os = "ios");

/// Screenshots kept in the folder elsewhere: the newest this many, within this total size.
const MAX_SCREENSHOTS: usize = 30;
const MAX_SCREENSHOT_BYTES: u64 = 512 << 20;

/// Which of `shots` (path, modified, bytes) the retention cap deletes, oldest first. The
/// newest screenshot always stays, however large it is.
fn screenshots_to_trim(mut shots: Vec<(PathBuf, SystemTime, u64)>) -> Vec<PathBuf> {
    shots.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    let mut kept_bytes = 0u64;
    let mut trim = Vec::new();
    for (index, (path, _modified, bytes)) in shots.into_iter().enumerate() {
        if index == 0 {
            kept_bytes = kept_bytes.saturating_add(bytes);
        } else if index >= MAX_SCREENSHOTS
            || kept_bytes.saturating_add(bytes) > MAX_SCREENSHOT_BYTES
        {
            trim.push(path);
        } else {
            kept_bytes = kept_bytes.saturating_add(bytes);
        }
    }
    trim
}

/// The launcher and stream shortcuts both use Unix milliseconds. The
/// destination may be a shared pictures folder, so leave other PNGs alone.
fn managed_screenshot(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.strip_prefix("nightjar-launcher-")
        .or_else(|| name.strip_prefix("nightjar-stream-"))
        .and_then(|tail| tail.strip_suffix(".png"))
        .is_some_and(|stamp| stamp.len() == 13 && stamp.bytes().all(|b| b.is_ascii_digit()))
}

/// Deletes only Nightjar screenshots past the retention cap in `dir`.
fn trim_screenshots(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let shots: Vec<(PathBuf, SystemTime, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !managed_screenshot(&path) || !entry.file_type().ok()?.is_file() {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some((path, meta.modified().ok()?, meta.len()))
        })
        .collect();
    for path in screenshots_to_trim(shots) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
#[path = "pq_present_tests.rs"]
mod pq_present_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "window_target_tests.rs"]
mod window_target_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "wayland_fullscreen_tests.rs"]
mod wayland_fullscreen_tests;
