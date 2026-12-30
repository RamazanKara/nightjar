//! Multi-window surface registry driven by `nightjar_policy::workstation::windows::WindowController`.
//!
//! Reconciles host [`SurfaceSnapshot`]s (`Monitor`, `Application`, `Dialog`) into
//! per-surface native window descriptors and SDL3 window handles:
//! - Each remote `Application` gets its own top-level native window.
//! - Each remote `Dialog` is parented to its parent surface's native window (and
//!   marked modal when `surface.modal` is true).
//! - Switching between `PresentationMode::Desktop`, `PresentationMode::AppWindows`,
//!   and `PresentationMode::SingleMonitor { display_id }` updates surface visibility
//!   without ending or detaching the active `WorkSession`.
//! - Resize, minimize, close, and focus events forward through [`WindowController`]
//!   with DPI/letterbox coordinate mapping.
//! - Leaves the single-window GameStream path in `main.rs` 100% untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::time::{Duration, Instant};

use nightjar_core::video::{COLORSPACE_REC_601, COLORSPACE_REC_2020};
use nightjar_desktop_media::workstation::video::{DecodedWorkFrame, DecodedWorkPixels};
use nightjar_desktop_ui::ui::work::PresentationMode;
use nightjar_policy::workstation::windows::{
    Error as WindowError, FocusChange, Rect, ReleaseReport, Surface, SurfaceKey, SurfaceKind,
    SurfacePoint, ViewLayout, ViewSize, WindowController,
};
#[cfg(test)]
use nightjar_policy::workstation::{
    InputId,
    windows::{SurfaceFrame, SurfaceSnapshot, WindowAction},
};
use sdl3_sys::everything::*;

use crate::window_place;

/// So long a window that opens beside others waits for its first picture. The PC needs up to a
/// second for one.
const FIRST_PICTURE_WAIT: Duration = Duration::from_secs(2);

/// Opaque handle to a native OS window managed by [`NativeWindowBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NativeWindowId(pub u64);

/// Platform-independent descriptor of one managed remote workstation surface window.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceWindowDescriptor {
    pub key: SurfaceKey,
    pub kind: SurfaceKind,
    pub parent: Option<SurfaceKey>,
    pub modal: bool,
    pub bounds: Rect,
    pub scale_pct: u16,
    pub view_size: ViewSize,
    pub visible: bool,
    pub minimized: bool,
    pub focused: bool,
    pub presented_revision: Option<u64>,
    pub frame_cleared: bool,
    pub title: String,
}

/// Platform window backend abstraction so SDL3 drives real native windows on
/// desktop while unit tests exercise every multi-window invariant headlessly.
pub trait NativeWindowBackend {
    fn create_window(
        &mut self,
        desc: &SurfaceWindowDescriptor,
        parent: Option<NativeWindowId>,
    ) -> Result<NativeWindowId, String>;
    fn update_window(&mut self, handle: NativeWindowId, desc: &SurfaceWindowDescriptor);
    fn set_parent(&mut self, handle: NativeWindowId, parent: Option<NativeWindowId>);
    fn set_visible(&mut self, handle: NativeWindowId, visible: bool);
    /// Shows a window that was created hidden for the first time, with the picture it has by now.
    /// While Work is `paused`, the person is in another program, and that one keeps the keyboard.
    fn open_window(&mut self, handle: NativeWindowId, _paused: bool) {
        self.set_visible(handle, true);
    }
    fn focus_window(&mut self, handle: NativeWindowId);
    fn set_title(&mut self, _handle: NativeWindowId, _title: &str) {}
    fn present_window_frame(&mut self, _handle: NativeWindowId, _frame: &DecodedWorkFrame) -> bool {
        true
    }
    /// Uploads decoded pixels to the window texture without clearing or presenting,
    /// so an overlay pass can composite video and toolbar in a single `SDL_RenderPresent`.
    fn upload_window_frame(&mut self, handle: NativeWindowId, frame: &DecodedWorkFrame) -> bool {
        self.present_window_frame(handle, frame)
    }
    /// How large the window is now in the pointer's coordinates, if it is a real one.
    fn view_size(&self, _handle: NativeWindowId) -> Option<ViewSize> {
        None
    }
    /// The size on the PC of the window that the picture in this one shows.
    fn picture_window(&self, _handle: NativeWindowId) -> Option<ViewSize> {
        None
    }
    /// Draws the last picture again, without the toolbar.
    fn redraw(&mut self, _handle: NativeWindowId) {}
    fn clear_window_frame(&mut self, handle: NativeWindowId);
    fn destroy_window(&mut self, handle: NativeWindowId);
}

struct SdlWindowTexture {
    raw: *mut SDL_Texture,
    width: u32,
    height: u32,
    /// The size on the PC of the window that the picture in it shows.
    window: ViewSize,
    pixel_format: SDL_PixelFormat,
    colorspace: SDL_Colorspace,
}

struct SdlManagedWindow {
    window: *mut SDL_Window,
    renderer: *mut SDL_Renderer,
    texture: Option<SdlWindowTexture>,
    parent: Option<NativeWindowId>,
    last_remote_bounds: Rect,
    /// Previous SDL logical window size `(w, h)` applied for `last_remote_bounds`,
    /// used to distinguish ordinary remote resizes from genuine local user resizes.
    last_remote_logical: (i32, i32),
    last_modal: bool,
    /// Drawn on the processor from the start: this device has nothing better.
    #[cfg(any(windows, target_os = "linux"))]
    software: bool,
    /// After a graphics reset it got no renderer, or only the processor's: when to try again,
    /// and how many tries there were.
    #[cfg(any(windows, target_os = "linux"))]
    again: Option<(Instant, u32)>,
    /// Its picture went with its renderer. The PC is asked for another once there is one to draw it.
    #[cfg(any(windows, target_os = "linux"))]
    blank: bool,
}

/// The driver may still restart when a window's renderer is made again: tries after 250 ms, 500 ms
/// and so on up to 4 s. A window that draws at all then stays as it is.
#[cfg(any(windows, target_os = "linux"))]
const RENDERER_TRIES: u32 = 5;

impl SdlManagedWindow {
    fn create_renderer(win: *mut SDL_Window) -> *mut SDL_Renderer {
        // SAFETY: the backend owns this live window on the SDL thread.
        unsafe {
            let mut r = SDL_CreateRenderer(win, std::ptr::null());
            if r.is_null() {
                r = SDL_CreateRenderer(win, c"software".as_ptr());
            }
            if r.is_null() {
                return r;
            }
            // Disable per-window V-Sync on auxiliary Work surface renderers to avoid N×V-Sync stalls.
            let _ = SDL_SetRenderVSync(r, 0);
            // Present opaque black immediately so zero uninitialized pixels ever appear.
            let _ = SDL_SetRenderDrawColor(r, 0, 0, 0, 255);
            let _ = SDL_RenderClear(r);
            let _ = SDL_RenderPresent(r);
            r
        }
    }

    fn release_renderer(&mut self) {
        if let Some(tex) = self.texture.take() {
            // SAFETY: `tex.raw` belongs to `self.renderer`, destroyed before renderer.
            unsafe { SDL_DestroyTexture(tex.raw) };
        }
        if !self.renderer.is_null() {
            // SAFETY: destroy renderer before its owning `SDL_Window`.
            unsafe { SDL_DestroyRenderer(self.renderer) };
        }
        self.renderer = std::ptr::null_mut();
    }

    fn view_size(&self) -> Option<ViewSize> {
        let (mut w, mut h) = (0, 0);
        // SAFETY: a live main-thread `SDL_Window` owned by the backend.
        let known = unsafe { SDL_GetWindowSize(self.window, &mut w, &mut h) };
        (known && w > 0 && h > 0).then_some(ViewSize {
            width: w as u32,
            height: h as u32,
        })
    }

    /// Draws the last picture over black, just where `map_pointer` looks for it. The window may have
    /// another size than when the picture came.
    fn draw_picture(&self) -> bool {
        // SAFETY: live main-thread SDL3 handles owned by the backend; the texture is the renderer's.
        unsafe {
            let _ = SDL_SetRenderDrawColor(self.renderer, 0, 0, 0, 255);
            let _ = SDL_RenderClear(self.renderer);
            let Some(tex) = self.texture.as_ref() else {
                return true;
            };
            let frame = ViewSize {
                width: tex.width,
                height: tex.height,
            };
            let (mut w, mut h) = (0, 0);
            let output = SDL_GetCurrentRenderOutputSize(self.renderer, &mut w, &mut h);
            let Some((part, place)) = self
                .view_size()
                .filter(|_| output && w > 0 && h > 0)
                .and_then(|view| picture_rects(tex.window, frame, view, (w, h)))
            else {
                // Minimized, it has no area. The picture counts all the same.
                return SDL_RenderTexture(
                    self.renderer,
                    tex.raw,
                    std::ptr::null(),
                    std::ptr::null(),
                );
            };
            let part = part
                .as_ref()
                .map_or(std::ptr::null(), |part| part as *const SDL_FRect);
            SDL_RenderTexture(self.renderer, tex.raw, part, &place)
        }
    }
}

/// What to draw of a frame, `None` for all of it, and where in a window of `view` points that is
/// drawn with `output` pixels.
fn picture_rects(
    window: ViewSize,
    frame: ViewSize,
    view: ViewSize,
    output: (i32, i32),
) -> Option<(Option<SDL_FRect>, SDL_FRect)> {
    let rect = |layout: ViewLayout, sx: f32, sy: f32| SDL_FRect {
        x: layout.content_x * sx,
        y: layout.content_y * sy,
        w: layout.content_width * sx,
        h: layout.content_height * sy,
    };
    let place = rect(
        view.place(window)?,
        output.0 as f32 / view.width as f32,
        output.1 as f32 / view.height as f32,
    );
    let part = frame.part(window, (place.w, place.h));
    Some((part.map(|part| rect(part, 1.0, 1.0)), place))
}

/// Converts remote physical pixel bounds to SDL logical window points using pixel density.
fn logical_window_size(bounds: Rect, density: f32) -> (i32, i32) {
    let scale = if density.is_finite() && density > 0.0 {
        1.0 / density
    } else {
        1.0
    };
    let w = (bounds.width as f32 * scale).round().clamp(160.0, 16_384.0) as i32;
    let h = (bounds.height as f32 * scale)
        .round()
        .clamp(120.0, 16_384.0) as i32;
    (w, h)
}

/// Decides whether `update_window` should resize the native SDL window:
/// decoupled from `modal`/`scale_pct` changes and skipped when the user
/// resized locally (comparing the current viewport and window size against the **previous**
/// remote logical dimensions, never against the newly arriving remote bounds).
fn should_resize_on_update(
    prev_bounds: Rect,
    prev_remote_logical: (i32, i32),
    desc: &SurfaceWindowDescriptor,
    cur_logical_size: Option<(i32, i32)>,
) -> bool {
    if desc.bounds == prev_bounds {
        return false;
    }
    let view_matches_prev = (desc.view_size.width as i32 == prev_remote_logical.0
        && desc.view_size.height as i32 == prev_remote_logical.1)
        || (desc.view_size.width == prev_bounds.width
            && desc.view_size.height == prev_bounds.height);
    if !view_matches_prev {
        return false;
    }
    if let Some((cur_w, cur_h)) = cur_logical_size
        && (cur_w != prev_remote_logical.0 || cur_h != prev_remote_logical.1)
    {
        return false;
    }
    true
}

/// Real SDL3 multi-window backend creating separate top-level `SDL_Window`s +
/// dedicated `SDL_Renderer`s for remote workstation apps and parented/modal
/// windows for remote dialogs.
pub struct SdlWindowBackend {
    next_handle: u64,
    windows: BTreeMap<NativeWindowId, SdlManagedWindow>,
    sdl_id_to_handle: BTreeMap<u32, NativeWindowId>,
    /// SDL says nothing of some graphics resets but this.
    #[cfg(windows)]
    present_failed: bool,
}

impl Default for SdlWindowBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SdlWindowBackend {
    pub fn new() -> Self {
        Self {
            next_handle: 1,
            windows: BTreeMap::new(),
            sdl_id_to_handle: BTreeMap::new(),
            #[cfg(windows)]
            present_failed: false,
        }
    }

    fn note_shown(&mut self, shown: bool) -> bool {
        #[cfg(windows)]
        {
            self.present_failed |= !shown;
        }
        shown
    }

    /// Resolves an incoming SDL3 `windowID` to its [`NativeWindowId`], if managed
    /// by the Work multi-window manager (never matches the launcher/GameStream window).
    pub fn handle_for_sdl_window_id(&self, sdl_window_id: u32) -> Option<NativeWindowId> {
        self.sdl_id_to_handle.get(&sdl_window_id).copied()
    }

    /// Returns the raw `SDL_Window` pointer for a managed handle, if still live.
    pub fn raw_window(&self, handle: NativeWindowId) -> Option<*mut SDL_Window> {
        self.windows.get(&handle).map(|m| m.window)
    }

    /// Re-blits the last presented video texture for `handle` (or opaque black),
    /// invokes `draw_overlay(window, renderer)` to composite a zero-blur compact
    /// `WorkToolbar` / dialog directly onto the window's renderer, and presents.
    pub fn render_overlay_pass(
        &mut self,
        handle: NativeWindowId,
        draw_overlay: impl FnOnce(*mut SDL_Window, *mut SDL_Renderer),
    ) -> bool {
        let Some(managed) = self.windows.get(&handle) else {
            return false;
        };
        if managed.renderer.is_null() {
            return false;
        }
        let _ = managed.draw_picture();
        draw_overlay(managed.window, managed.renderer);
        // SAFETY: `managed.renderer` is a live main-thread SDL3 handle.
        let shown = unsafe { SDL_RenderPresent(managed.renderer) };
        self.note_shown(shown)
    }

    /// Makes the windows' renderers again after a graphics reset, or with `retry` those whose next
    /// try is due. Returns the windows that lost their picture with the old one.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn rebuild_renderers(&mut self, now: Instant, retry: bool) -> Vec<NativeWindowId> {
        self.rebuild_renderers_with(now, retry, SdlManagedWindow::create_renderer)
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn rebuild_renderers_with(
        &mut self,
        now: Instant,
        retry: bool,
        make: impl Fn(*mut SDL_Window) -> *mut SDL_Renderer,
    ) -> Vec<NativeWindowId> {
        use nightjar_desktop_media::sdl;
        let mut blank = Vec::new();
        for (&handle, managed) in &mut self.windows {
            if retry && !managed.again.is_some_and(|(at, _)| now >= at) {
                continue;
            }
            let tries = managed.again.take().filter(|_| retry).map_or(0, |(_, n)| n);
            managed.blank |= managed.texture.is_some();
            managed.release_renderer();
            managed.renderer = make(managed.window);
            let none = managed.renderer.is_null();
            if !none && std::mem::take(&mut managed.blank) {
                blank.push(handle);
            }
            if !none && (managed.software || !sdl::renderer_is(managed.renderer, "software")) {
                continue;
            }
            if tries == 0 {
                eprintln!(
                    "nightjar: Work: no graphics renderer for a window yet: {}",
                    sdl::error()
                );
            }
            if none || tries < RENDERER_TRIES {
                let wait = Duration::from_millis(250 << tries.min(RENDERER_TRIES - 1));
                managed.again = Some((now + wait, tries + 1));
            } else {
                eprintln!("nightjar: Work: a window stays drawn on the processor");
            }
        }
        blank
    }

    /// Whether a window's next try for a renderer is due.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn renderer_due(&self, now: Instant) -> bool {
        self.windows
            .values()
            .any(|managed| managed.again.is_some_and(|(at, _)| now >= at))
    }

    /// Whether a window could not show its picture since the last call.
    #[cfg(windows)]
    pub(crate) fn take_present_failed(&mut self) -> bool {
        std::mem::take(&mut self.present_failed)
    }

    pub fn open_count(&self) -> usize {
        self.windows.len()
    }

    /// Whether at least one SDL window ID is managed by Work (matches `open_count() > 0` in
    /// production and also recognizes headless test window-ID bindings).
    pub fn has_managed_sdl_windows(&self) -> bool {
        !self.windows.is_empty() || !self.sdl_id_to_handle.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn register_headless_sdl_window_id_for_test(
        &mut self,
        sdl_id: u32,
        handle: NativeWindowId,
    ) {
        self.sdl_id_to_handle.insert(sdl_id, handle);
    }
}

fn sdl_colorspace_for_yuv(colorspace: u8, full_range: bool) -> SDL_Colorspace {
    match (colorspace, full_range) {
        (COLORSPACE_REC_601, true) => SDL_COLORSPACE_BT601_FULL,
        (COLORSPACE_REC_601, false) => SDL_COLORSPACE_BT601_LIMITED,
        (COLORSPACE_REC_2020, true) => SDL_COLORSPACE_BT2020_FULL,
        (COLORSPACE_REC_2020, false) => SDL_COLORSPACE_BT2020_LIMITED,
        (_, true) => SDL_COLORSPACE_BT709_FULL,
        (_, false) => SDL_COLORSPACE_BT709_LIMITED,
    }
}

fn create_sdl_surface_texture(
    renderer: *mut SDL_Renderer,
    width: u32,
    height: u32,
    pixel_format: SDL_PixelFormat,
    colorspace: SDL_Colorspace,
) -> *mut SDL_Texture {
    // SAFETY: `renderer` is a live SDL3 renderer owned by `SdlWindowBackend`.
    unsafe {
        let props = SDL_CreateProperties();
        if props.0 != 0 {
            let _ = SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
                i64::from(pixel_format.0),
            );
            let _ = SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                i64::from(SDL_TEXTUREACCESS_STREAMING.0),
            );
            let _ = SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
                i64::from(width),
            );
            let _ = SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
                i64::from(height),
            );
            let _ = SDL_SetNumberProperty(
                props,
                SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
                i64::from(colorspace.0),
            );
            let tex = SDL_CreateTextureWithProperties(renderer, props);
            SDL_DestroyProperties(props);
            if !tex.is_null() {
                let _ = SDL_SetTextureScaleMode(tex, SDL_SCALEMODE_LINEAR);
                return tex;
            }
        }
        let tex = SDL_CreateTexture(
            renderer,
            pixel_format,
            SDL_TEXTUREACCESS_STREAMING,
            width as i32,
            height as i32,
        );
        if !tex.is_null() {
            let _ = SDL_SetTextureScaleMode(tex, SDL_SCALEMODE_LINEAR);
        }
        tex
    }
}

impl SdlWindowBackend {
    fn update_window_frame(
        &mut self,
        handle: NativeWindowId,
        frame: &DecodedWorkFrame,
        present: bool,
    ) -> bool {
        let Some(managed) = self.windows.get_mut(&handle) else {
            return false;
        };
        if managed.renderer.is_null() || frame.width == 0 || frame.height == 0 {
            return false;
        }
        let (pixel_format, colorspace) = match &frame.pixels {
            DecodedWorkPixels::Yuv420p {
                full_range,
                colorspace,
                ..
            } => (
                SDL_PIXELFORMAT_IYUV,
                sdl_colorspace_for_yuv(*colorspace, *full_range),
            ),
            DecodedWorkPixels::Nv12 {
                full_range,
                colorspace,
                ..
            } => (
                SDL_PIXELFORMAT_NV12,
                sdl_colorspace_for_yuv(*colorspace, *full_range),
            ),
            DecodedWorkPixels::Rgba32 { .. } => (SDL_PIXELFORMAT_RGBA32, SDL_COLORSPACE_SRGB),
        };

        let needs_new = managed.texture.as_ref().is_none_or(|t| {
            t.width != frame.width
                || t.height != frame.height
                || t.pixel_format != pixel_format
                || t.colorspace != colorspace
        });
        if needs_new {
            if let Some(old) = managed.texture.take() {
                // SAFETY: `old.raw` was created on `managed.renderer`.
                unsafe { SDL_DestroyTexture(old.raw) };
            }
            let raw = create_sdl_surface_texture(
                managed.renderer,
                frame.width,
                frame.height,
                pixel_format,
                colorspace,
            );
            if raw.is_null() {
                return false;
            }
            managed.texture = Some(SdlWindowTexture {
                raw,
                width: frame.width,
                height: frame.height,
                window: frame.window,
                pixel_format,
                colorspace,
            });
        }

        let Some(tex) = managed.texture.as_mut() else {
            return false;
        };

        // SAFETY: `tex.raw` matches the exact pixel format and dimensions of `frame.pixels`.
        let uploaded = unsafe {
            match &frame.pixels {
                DecodedWorkPixels::Yuv420p {
                    y,
                    u,
                    v,
                    y_pitch,
                    uv_pitch,
                    ..
                } => SDL_UpdateYUVTexture(
                    tex.raw,
                    std::ptr::null(),
                    y.as_ptr(),
                    *y_pitch as i32,
                    u.as_ptr(),
                    *uv_pitch as i32,
                    v.as_ptr(),
                    *uv_pitch as i32,
                ),
                DecodedWorkPixels::Nv12 {
                    y,
                    uv,
                    y_pitch,
                    uv_pitch,
                    ..
                } => SDL_UpdateNVTexture(
                    tex.raw,
                    std::ptr::null(),
                    y.as_ptr(),
                    *y_pitch as i32,
                    uv.as_ptr(),
                    *uv_pitch as i32,
                ),
                DecodedWorkPixels::Rgba32 { bytes, pitch } => SDL_UpdateTexture(
                    tex.raw,
                    std::ptr::null(),
                    bytes.as_ptr().cast(),
                    *pitch as i32,
                ),
            }
        };
        if !uploaded {
            return false;
        }

        tex.window = frame.window;
        // SAFETY: `managed.renderer` is a live main-thread SDL3 handle.
        let shown =
            !present || managed.draw_picture() && unsafe { SDL_RenderPresent(managed.renderer) };
        self.note_shown(shown)
    }
}

impl NativeWindowBackend for SdlWindowBackend {
    fn create_window(
        &mut self,
        desc: &SurfaceWindowDescriptor,
        parent: Option<NativeWindowId>,
    ) -> Result<NativeWindowId, String> {
        // Guard against calling `SDL_CreateWindow` before `SDL_Init(SDL_INIT_VIDEO)`
        // (for instance in headless tests where SDL3 video is uninitialized, which
        // would otherwise implicitly initialize SDL video concurrently across threads).
        // SAFETY: `SDL_WasInit` is a lock-free query of SDL subsystem initialization state.
        if unsafe { SDL_WasInit(SDL_INIT_VIDEO) } & SDL_INIT_VIDEO == 0 {
            return Err("SDL video subsystem is not initialized".to_owned());
        }
        let title = CString::new(desc.title.as_str()).unwrap_or_else(|_| c"Nightjar Work".into());
        let width = desc.bounds.width.clamp(160, 16_384) as i32;
        let height = desc.bounds.height.clamp(120, 16_384) as i32;
        let mut flags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_HIGH_PIXEL_DENSITY;
        if !desc.visible {
            flags |= SDL_WINDOW_HIDDEN;
        }
        // SAFETY: called on the UI thread after SDL_Init.
        let win = unsafe { SDL_CreateWindow(title.as_ptr(), width, height, flags) };
        if win.is_null() {
            return Err(nightjar_desktop_media::sdl::error());
        }
        // SAFETY: `win` is non-null and owned by this backend until `destroy_window`.
        let (renderer, initial_logical) = unsafe {
            let density = SDL_GetWindowPixelDensity(win);
            let (w, h) = logical_window_size(desc.bounds, density);
            // The PC's desktop starts at 0, 0: opened just there, the title bar would lie above the screen.
            let place = window_place::on_screen(
                win,
                window_place::Rect {
                    x: desc.bounds.x,
                    y: desc.bounds.y,
                    w,
                    h,
                },
            );
            if (place.w, place.h) != (width, height) {
                let _ = SDL_SetWindowSize(win, place.w, place.h);
            }
            SDL_SetWindowPosition(win, place.x, place.y);
            if let Some(parent_id) = parent
                && let Some(parent_win) = self.windows.get(&parent_id).map(|m| m.window)
            {
                let _ = SDL_SetWindowParent(win, parent_win);
                if desc.modal {
                    let _ = SDL_SetWindowModal(win, true);
                }
            }
            let r = SdlManagedWindow::create_renderer(win);
            if r.is_null() {
                let why = nightjar_desktop_media::sdl::error();
                SDL_DestroyWindow(win);
                return Err(why);
            }
            (r, (place.w, place.h))
        };
        // SAFETY: `win` is a live main-thread `SDL_Window` just created above.
        let sdl_id = unsafe { SDL_GetWindowID(win) }.0;
        let handle = NativeWindowId(self.next_handle);
        self.next_handle = self.next_handle.saturating_add(1);
        let actual_parent = parent.filter(|pid| self.windows.contains_key(pid));
        self.windows.insert(
            handle,
            SdlManagedWindow {
                window: win,
                renderer,
                texture: None,
                parent: actual_parent,
                last_remote_bounds: desc.bounds,
                last_remote_logical: initial_logical,
                last_modal: desc.modal,
                #[cfg(any(windows, target_os = "linux"))]
                software: nightjar_desktop_media::sdl::renderer_is(renderer, "software"),
                #[cfg(any(windows, target_os = "linux"))]
                again: None,
                #[cfg(any(windows, target_os = "linux"))]
                blank: false,
            },
        );
        if sdl_id != 0 {
            self.sdl_id_to_handle.insert(sdl_id, handle);
        }
        Ok(handle)
    }

    fn update_window(&mut self, handle: NativeWindowId, desc: &SurfaceWindowDescriptor) {
        let Some(managed) = self.windows.get_mut(&handle) else {
            return;
        };
        let win = managed.window;
        let prev_bounds = managed.last_remote_bounds;
        let prev_remote_logical = managed.last_remote_logical;
        let prev_modal = managed.last_modal;
        // SAFETY: live main-thread SDL_Window owned by this backend.
        let resized_logical = unsafe {
            let density = SDL_GetWindowPixelDensity(win);
            let (mut cur_w, mut cur_h) = (0, 0);
            let cur_size = SDL_GetWindowSize(win, &mut cur_w, &mut cur_h).then_some((cur_w, cur_h));
            let next_logical =
                if should_resize_on_update(prev_bounds, prev_remote_logical, desc, cur_size) {
                    let (w, h) = logical_window_size(desc.bounds, density);
                    let (mut x, mut y) = (0, 0);
                    SDL_GetWindowPosition(win, &mut x, &mut y);
                    let place = window_place::on_its_screen(win, window_place::Rect { x, y, w, h });
                    // One that grows makes room first. One that shrinks stays where the person has it.
                    if (place.w > cur_w || place.h > cur_h) && (place.x, place.y) != (x, y) {
                        let _ = SDL_SetWindowPosition(win, place.x, place.y);
                    }
                    let _ = SDL_SetWindowSize(win, place.w, place.h);
                    Some((place.w, place.h))
                } else {
                    None
                };
            if desc.modal != prev_modal {
                let _ = SDL_SetWindowModal(win, desc.modal);
            }
            // Only the person minimizes or maximizes a window, and the window is that already.
            next_logical
        };
        managed.last_remote_bounds = desc.bounds;
        if let Some(logical) = resized_logical {
            managed.last_remote_logical = logical;
        }
        managed.last_modal = desc.modal;
    }

    fn set_parent(&mut self, handle: NativeWindowId, parent: Option<NativeWindowId>) {
        let Some(win) = self.windows.get(&handle).map(|m| m.window) else {
            return;
        };
        let valid_parent = parent.filter(|pid| *pid != handle && self.windows.contains_key(pid));
        let parent_ptr = valid_parent
            .and_then(|pid| self.windows.get(&pid).map(|m| m.window))
            .unwrap_or(std::ptr::null_mut());
        // SAFETY: live main-thread `SDL_Window` pointers owned exclusively by this backend.
        unsafe {
            let _ = SDL_SetWindowParent(win, parent_ptr);
        }
        if let Some(managed) = self.windows.get_mut(&handle) {
            managed.parent = valid_parent;
        }
    }

    fn set_visible(&mut self, handle: NativeWindowId, visible: bool) {
        let Some(win) = self.windows.get(&handle).map(|m| m.window) else {
            return;
        };
        // SAFETY: live main-thread SDL_Window owned by this backend.
        unsafe {
            if visible {
                let _ = SDL_ShowWindow(win);
            } else {
                let _ = SDL_HideWindow(win);
            }
        }
    }

    fn open_window(&mut self, handle: NativeWindowId, paused: bool) {
        // Drawn before, so that it is never black, and after, since Wayland shows a window only
        // once something is drawn on it.
        let _ = self.render_overlay_pass(handle, |_, _| {});
        let Some(managed) = self.windows.get_mut(&handle) else {
            return;
        };
        let win = managed.window;
        // SAFETY: live main-thread SDL_Window owned by this backend.
        unsafe {
            let guessed = SDL_GetWindowPixelDensity(win);
            let hint = SDL_HINT_WINDOW_ACTIVATE_WHEN_SHOWN;
            let quietly = paused && SDL_GetHintBoolean(hint, true);
            if quietly {
                // Windows heeds it. On Linux the desktop decides who gets the keyboard.
                let _ = SDL_SetHint(hint, c"0".as_ptr());
            }
            let _ = SDL_ShowWindow(win);
            if quietly {
                let _ = SDL_ResetHint(hint);
            }
            // Wayland only tells how fine a window's screen is once the window is on it.
            let density = SDL_GetWindowPixelDensity(win);
            if density != guessed {
                let (w, h) = logical_window_size(managed.last_remote_bounds, density);
                let (mut x, mut y) = (0, 0);
                SDL_GetWindowPosition(win, &mut x, &mut y);
                let place = window_place::on_its_screen(win, window_place::Rect { x, y, w, h });
                let _ = SDL_SetWindowSize(win, place.w, place.h);
                managed.last_remote_logical = (place.w, place.h);
            }
        }
        let _ = self.render_overlay_pass(handle, |_, _| {});
    }

    fn focus_window(&mut self, handle: NativeWindowId) {
        let Some(win) = self.windows.get(&handle).map(|m| m.window) else {
            return;
        };
        // SAFETY: live main-thread SDL_Window owned by this backend.
        unsafe {
            let _ = SDL_RaiseWindow(win);
        }
    }

    fn set_title(&mut self, handle: NativeWindowId, title: &str) {
        let Some(win) = self.windows.get(&handle).map(|m| m.window) else {
            return;
        };
        if let Ok(cstr) = CString::new(title) {
            // SAFETY: live main-thread SDL_Window owned by this backend.
            unsafe {
                let _ = SDL_SetWindowTitle(win, cstr.as_ptr());
            }
        }
    }

    fn present_window_frame(&mut self, handle: NativeWindowId, frame: &DecodedWorkFrame) -> bool {
        self.update_window_frame(handle, frame, true)
    }

    fn upload_window_frame(&mut self, handle: NativeWindowId, frame: &DecodedWorkFrame) -> bool {
        self.update_window_frame(handle, frame, false)
    }

    fn view_size(&self, handle: NativeWindowId) -> Option<ViewSize> {
        self.windows.get(&handle)?.view_size()
    }

    fn picture_window(&self, handle: NativeWindowId) -> Option<ViewSize> {
        Some(self.windows.get(&handle)?.texture.as_ref()?.window)
    }

    fn redraw(&mut self, handle: NativeWindowId) {
        let _ = self.render_overlay_pass(handle, |_, _| {});
    }

    fn clear_window_frame(&mut self, handle: NativeWindowId) {
        let Some(managed) = self.windows.get_mut(&handle) else {
            return;
        };
        // Immediately drop GPU texture so zero stale pixels can remain in VRAM.
        if let Some(old) = managed.texture.take() {
            // SAFETY: `old.raw` was created on `managed.renderer`.
            unsafe { SDL_DestroyTexture(old.raw) };
        }
        if !managed.renderer.is_null() {
            // SAFETY: `managed.renderer` is a live main-thread `SDL_Renderer` owned by this window
            // (checked non-null above) and is cleared immediately to opaque black to wipe pixels.
            unsafe {
                let _ = SDL_SetRenderDrawColor(managed.renderer, 0, 0, 0, 255);
                let _ = SDL_RenderClear(managed.renderer);
                let _ = SDL_RenderPresent(managed.renderer);
            }
        }
    }

    fn destroy_window(&mut self, handle: NativeWindowId) {
        // H1: defensively detach any remaining child windows from `handle` BEFORE calling
        // `SDL_DestroyWindow`, so SDL never recursively destroys children behind our back
        // and leaves dangling pointers in `self.windows`.
        for child in self.windows.values_mut() {
            if child.parent == Some(handle) {
                child.parent = None;
                // SAFETY: `child.window` is a live main-thread `SDL_Window` owned by this backend.
                unsafe {
                    let _ = SDL_SetWindowParent(child.window, std::ptr::null_mut());
                }
            }
        }
        if let Some(mut managed) = self.windows.remove(&handle) {
            managed.release_renderer();
            // SAFETY: live main-thread `SDL_Window` owned by this backend.
            let sdl_id = unsafe { SDL_GetWindowID(managed.window) }.0;
            self.sdl_id_to_handle.remove(&sdl_id);
            // SAFETY: all textures, renderer, and child parent links have been detached/destroyed.
            unsafe { SDL_DestroyWindow(managed.window) };
        }
    }
}

impl Drop for SdlWindowBackend {
    fn drop(&mut self) {
        // H1: destroy child windows before parent windows in reverse topological order.
        let mut ordered = Vec::with_capacity(self.windows.len());
        let mut remaining: BTreeMap<NativeWindowId, Option<NativeWindowId>> =
            self.windows.iter().map(|(&id, m)| (id, m.parent)).collect();
        while !remaining.is_empty() {
            let parents: BTreeSet<NativeWindowId> = remaining.values().filter_map(|p| *p).collect();
            let leaves: Vec<NativeWindowId> = remaining
                .keys()
                .copied()
                .filter(|id| !parents.contains(id))
                .collect();
            if leaves.is_empty() {
                ordered.extend(remaining.keys().copied());
                break;
            }
            for leaf in leaves {
                remaining.remove(&leaf);
                ordered.push(leaf);
            }
        }
        for handle in ordered {
            self.destroy_window(handle);
        }
    }
}

struct ManagedSurface {
    handle: NativeWindowId,
    desc: SurfaceWindowDescriptor,
    /// It is still hidden and opens with its first picture.
    opening: Option<Opening>,
}

#[derive(Default)]
struct Opening {
    has_picture: bool,
    /// At this moment it opens without one. The time starts with the first look.
    latest: Option<Instant>,
}

impl Opening {
    fn waits(&self, now: Instant) -> bool {
        !self.has_picture && self.latest.is_none_or(|latest| now < latest)
    }
}

impl ManagedSurface {
    fn is_open(&self) -> bool {
        self.desc.visible && self.opening.is_none()
    }

    fn drew_picture(&mut self) {
        if let Some(opening) = &mut self.opening {
            opening.has_picture = true;
        }
    }

    /// It is black again. If it is still hidden, it waits for another picture.
    fn lost_picture(&mut self) {
        self.desc.frame_cleared = true;
        self.desc.presented_revision = None;
        if let Some(opening) = &mut self.opening {
            *opening = Opening::default();
        }
    }
}

/// Summary of one [`MultiWindowManager::reconcile_snapshot`] pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    pub created: Vec<SurfaceKey>,
    pub updated: Vec<SurfaceKey>,
    pub destroyed: Vec<SurfaceKey>,
    pub failed_creations: Vec<(SurfaceKey, String)>,
    pub release: ReleaseReport,
}

/// Multi-window surface registry reconciling [`SurfaceSnapshot`]s with a
/// [`NativeWindowBackend`] and [`WindowController`].
pub struct MultiWindowManager<B: NativeWindowBackend> {
    backend: B,
    presentation: PresentationMode,
    /// What a window is called until its app is known.
    title: String,
    surfaces: BTreeMap<SurfaceKey, ManagedSurface>,
    handle_to_surface: BTreeMap<NativeWindowId, SurfaceKey>,
}

impl<B: NativeWindowBackend> MultiWindowManager<B> {
    #[cfg(test)]
    pub fn new(backend: B) -> Self {
        Self::with_presentation(backend, PresentationMode::Desktop)
    }

    /// Creates a [`MultiWindowManager`] initialized to the authoritative attachment ticket
    /// presentation mode (B5: never defaulting `"apps"` tickets to `Desktop`).
    pub fn with_presentation(backend: B, presentation: PresentationMode) -> Self {
        Self {
            backend,
            presentation,
            title: "Nightjar Work".to_owned(),
            surfaces: BTreeMap::new(),
            handle_to_surface: BTreeMap::new(),
        }
    }

    /// The PC only numbers its windows, and nobody knows them by these numbers.
    pub fn name_pc(&mut self, name: &str) {
        self.title = format!("Nightjar Work · {name}");
    }

    #[cfg(test)]
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn presentation(&self) -> PresentationMode {
        self.presentation
    }

    pub fn surface_count(&self) -> usize {
        self.surfaces.len()
    }

    pub fn descriptor(&self, key: SurfaceKey) -> Option<&SurfaceWindowDescriptor> {
        self.surfaces.get(&key).map(|m| &m.desc)
    }

    pub fn handle_for(&self, key: SurfaceKey) -> Option<NativeWindowId> {
        self.surfaces.get(&key).map(|m| m.handle)
    }

    pub fn surface_for_handle(&self, handle: NativeWindowId) -> Option<SurfaceKey> {
        self.handle_to_surface.get(&handle).copied()
    }

    pub fn surface_keys(&self) -> Vec<SurfaceKey> {
        self.surfaces.keys().copied().collect()
    }

    #[cfg(test)]
    pub fn visible_surfaces(&self) -> Vec<SurfaceKey> {
        self.surfaces
            .iter()
            .filter_map(|(&key, managed)| managed.desc.visible.then_some(key))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn register_headless_surface_for_test(
        &mut self,
        surface: &Surface,
        focused: bool,
    ) -> NativeWindowId {
        let next_id = self
            .handle_to_surface
            .keys()
            .map(|h| h.0)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let handle = NativeWindowId(next_id);
        let view_size = ViewSize {
            width: surface.bounds.width,
            height: surface.bounds.height,
        };
        let desc = SurfaceWindowDescriptor {
            key: surface.key,
            kind: surface.kind,
            parent: surface.parent,
            modal: surface.modal,
            bounds: surface.bounds,
            scale_pct: surface.scale_pct,
            view_size,
            visible: true,
            minimized: false,
            focused,
            presented_revision: None,
            frame_cleared: false,
            title: self.title.clone(),
        };
        self.handle_to_surface.insert(handle, surface.key);
        let managed = ManagedSurface {
            handle,
            desc,
            opening: None,
        };
        self.surfaces.insert(surface.key, managed);
        handle
    }

    /// Reconciles a host [`SurfaceSnapshot`] atomically through `controller` and
    /// syncs native window creation, dialog parenting, geometry updates, and removal.
    #[cfg(test)]
    pub fn reconcile_snapshot(
        &mut self,
        controller: &mut WindowController,
        snapshot: SurfaceSnapshot,
    ) -> Result<ReconcileReport, WindowError> {
        let release = controller.apply_snapshot(snapshot)?;
        let mut report = self.sync_from_controller_with_hook(controller, false, |_| {});
        report.release = release;
        Ok(report)
    }

    /// Reconciles native windows directly from `controller.snapshot()` WITHOUT calling
    /// `controller.apply_snapshot` (used after `work_video::Negotiation::accept` has already
    /// installed the host-authenticated track snapshot into `WindowController`, B1).
    /// Empty or absent snapshots clear and destroy all previously managed surfaces.
    /// Invokes `before_destroy` STRICTLY BEFORE any managed window or SDL renderer is
    /// destroyed so overlay GUI textures are freed first (H1).
    /// While Work is `paused`, no window shows here or comes to the front: `open_new_windows`
    /// opens the one that is needed.
    pub fn sync_from_controller_with_hook(
        &mut self,
        controller: &WindowController,
        paused: bool,
        mut before_destroy: impl FnMut(&[NativeWindowId]),
    ) -> ReconcileReport {
        let Some(applied) = controller.snapshot().cloned() else {
            let destroyed = self.destroy_all_returning_keys_with_hook(&mut before_destroy);
            return ReconcileReport {
                destroyed,
                ..Default::default()
            };
        };
        if applied.surfaces.is_empty() {
            let destroyed = self.destroy_all_returning_keys_with_hook(&mut before_destroy);
            return ReconcileReport {
                destroyed,
                ..Default::default()
            };
        }
        let focused = controller.focused();
        let mut report = ReconcileReport::default();

        // With every list the PC starts new pictures for all windows and gives each a new
        // incarnation. A window it still has stays open here: in its place and size, with its last
        // picture until the next one.
        for surface in &applied.surfaces {
            let before = self
                .surfaces
                .keys()
                .copied()
                .find(|key| key.window == surface.key.window && *key != surface.key);
            if let Some(before) = before
                && let Some(mut managed) = self.surfaces.remove(&before)
            {
                managed.desc.key = surface.key;
                managed.desc.presented_revision = None;
                self.handle_to_surface.insert(managed.handle, surface.key);
                self.surfaces.insert(surface.key, managed);
            }
        }

        let live_keys: BTreeSet<SurfaceKey> = applied.surfaces.iter().map(|s| s.key).collect();
        // H1: destroy surfaces the PC no longer has in strict children-before-parents order,
        // releasing any renderer-owned overlay GUI textures BEFORE `SDL_DestroyRenderer`!
        let stale: Vec<SurfaceKey> = self
            .surfaces
            .keys()
            .copied()
            .filter(|k| !live_keys.contains(k))
            .collect();
        let stale_ordered = order_children_first(&self.surfaces, &stale);
        let handles_to_destroy: Vec<NativeWindowId> = stale_ordered
            .iter()
            .filter_map(|k| self.surfaces.get(k).map(|m| m.handle))
            .collect();
        if !handles_to_destroy.is_empty() {
            before_destroy(&handles_to_destroy);
        }
        for key in stale_ordered {
            if let Some(managed) = self.surfaces.remove(&key) {
                self.handle_to_surface.remove(&managed.handle);
                self.backend.clear_window_frame(managed.handle);
                self.backend.destroy_window(managed.handle);
                report.destroyed.push(key);
            }
        }

        let has_monitors = applied
            .surfaces
            .iter()
            .any(|s| s.kind == SurfaceKind::Monitor);
        let total_surfaces = applied.surfaces.len();

        // Order parents before child dialogs so `parent_handle` always exists at creation.
        let ordered = order_parents_first(&applied.surfaces);
        for surface in ordered {
            let visible =
                surface_visible_in_mode(surface, self.presentation, has_monitors, total_surfaces);
            let parent_handle = surface.parent.and_then(|p| self.handle_for(p));
            let is_focused = focused == Some(surface.key);
            let view_size = ViewSize {
                width: surface.bounds.width,
                height: surface.bounds.height,
            };

            if let Some(existing) = self.surfaces.get_mut(&surface.key) {
                let parent_changed = existing.desc.parent != surface.parent;
                let visibility_changed = existing.desc.visible != visible;
                let prev_bounds = existing.desc.bounds;
                let geom_changed = prev_bounds != surface.bounds
                    || existing.desc.scale_pct != surface.scale_pct
                    || existing.desc.modal != surface.modal;
                let view_was_remote_default = existing.desc.view_size.width == prev_bounds.width
                    && existing.desc.view_size.height == prev_bounds.height;
                existing.desc.kind = surface.kind;
                existing.desc.parent = surface.parent;
                existing.desc.modal = surface.modal;
                existing.desc.bounds = surface.bounds;
                existing.desc.scale_pct = surface.scale_pct;
                existing.desc.visible = visible;
                existing.desc.focused = is_focused;
                if geom_changed {
                    existing.desc.presented_revision = None;
                    // Pass `existing.desc` while `view_size` still reflects the current
                    // viewport before this remote resize so backends compare it against the
                    // previous remote logical size (not the newly arriving remote bounds).
                    self.backend.update_window(existing.handle, &existing.desc);
                }
                // The real window knows its size, also on a scaled screen and when the desktop here
                // didn't give it the size asked for. Without one, preserve a locally resized
                // viewport and advance it only when it still matched the previous remote bounds.
                if let Some(view) = self.backend.view_size(existing.handle) {
                    existing.desc.view_size = view;
                } else if view_was_remote_default {
                    existing.desc.view_size = view_size;
                }
                if parent_changed {
                    self.backend.set_parent(existing.handle, parent_handle);
                }
                if visibility_changed {
                    existing.opening = None;
                    self.backend.set_visible(existing.handle, visible);
                }
                if geom_changed || parent_changed || visibility_changed {
                    report.updated.push(surface.key);
                }
            } else {
                let desc = SurfaceWindowDescriptor {
                    key: surface.key,
                    kind: surface.kind,
                    parent: surface.parent,
                    modal: surface.modal,
                    bounds: surface.bounds,
                    scale_pct: surface.scale_pct,
                    view_size,
                    visible,
                    minimized: false,
                    focused: is_focused,
                    presented_revision: None,
                    frame_cleared: true,
                    title: self.title.clone(),
                };
                // Until its first picture it is black. Beside a window in use it stays hidden so
                // long. The first one of all shows at once, also to say why it has no picture.
                let waits =
                    visible && (paused || self.surfaces.values().any(ManagedSurface::is_open));
                let shown = SurfaceWindowDescriptor {
                    visible: visible && !waits,
                    ..desc.clone()
                };
                match self.backend.create_window(&shown, parent_handle) {
                    Ok(handle) => {
                        self.handle_to_surface.insert(handle, surface.key);
                        let view_size = self.backend.view_size(handle).unwrap_or(view_size);
                        let managed = ManagedSurface {
                            handle,
                            desc: SurfaceWindowDescriptor { view_size, ..desc },
                            opening: waits.then(Opening::default),
                        };
                        self.surfaces.insert(surface.key, managed);
                        report.created.push(surface.key);
                    }
                    Err(error) => {
                        report.failed_creations.push((surface.key, error));
                    }
                }
            }
        }

        // One that was open before is not pulled to the front: a dialog may just have opened over
        // it, or the person is in another program.
        if let Some(focus_key) = focused
            && !paused
            && report.created.contains(&focus_key)
            && let Some(managed) = self.surfaces.get(&focus_key)
            && managed.desc.visible
        {
            self.backend.focus_window(managed.handle);
        }

        report
    }

    /// Switches presentation mode seamlessly (`Desktop` <-> `AppWindows` <-> `SingleMonitor`)
    /// without ending the `WorkSession` or tearing down the attachment.
    pub fn set_presentation_mode(&mut self, mode: PresentationMode) {
        if self.presentation == mode {
            return;
        }
        self.presentation = mode;
        let has_monitors = self
            .surfaces
            .values()
            .any(|m| m.desc.kind == SurfaceKind::Monitor);
        let total_surfaces = self.surfaces.len();
        for managed in self.surfaces.values_mut() {
            let synthetic = Surface {
                key: managed.desc.key,
                kind: managed.desc.kind,
                parent: managed.desc.parent,
                modal: managed.desc.modal,
                bounds: managed.desc.bounds,
                scale_pct: managed.desc.scale_pct,
            };
            let next_visible =
                surface_visible_in_mode(&synthetic, mode, has_monitors, total_surfaces);
            if managed.desc.visible != next_visible {
                managed.desc.visible = next_visible;
                managed.opening = None;
                self.backend.set_visible(managed.handle, next_visible);
            }
        }
    }

    /// Updates cached presentation receipt revision after `work_video::Video::present`
    /// has already recorded the presentation receipt on `WindowController` (B1).
    pub fn mark_presented_revision(&mut self, surface: SurfaceKey, revision: u64) {
        if let Some(managed) = self.surfaces.get_mut(&surface) {
            managed.desc.presented_revision = Some(revision);
            managed.desc.frame_cleared = false;
        }
    }

    /// Records a presented frame on `frame.surface` through `controller`.
    #[cfg(test)]
    pub fn accept_surface_frame(
        &mut self,
        controller: &mut WindowController,
        frame: SurfaceFrame,
    ) -> Result<(), WindowError> {
        controller.accept_surface_frame(frame)?;
        if let Some(managed) = self.surfaces.get_mut(&frame.surface) {
            managed.desc.presented_revision = Some(frame.revision);
            managed.desc.frame_cleared = false;
        }
        Ok(())
    }

    /// Routes native window focus through `controller` (respecting modal dialog trees).
    pub fn focus_surface(
        &mut self,
        controller: &mut WindowController,
        target: SurfaceKey,
    ) -> Result<FocusChange, WindowError> {
        let change = controller.focus_surface(target)?;
        for (&key, managed) in &mut self.surfaces {
            managed.desc.focused = change.current == Some(key);
        }
        if let Some(actual) = change.current
            && let Some(managed) = self.surfaces.get(&actual)
            && managed.is_open()
        {
            self.backend.focus_window(managed.handle);
        }
        Ok(change)
    }

    /// Updates the local viewport size WITHOUT queuing a wire `WindowAction::Resize` (which
    /// `work_input` rejects, H8).
    pub fn update_local_viewport(&mut self, key: SurfaceKey, width: u32, height: u32) {
        // This one is drawn anyway, with its toolbar.
        let with_toolbar = self.focused_visible_surface() == Some(key);
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.desc.view_size = ViewSize {
                width: width.max(1),
                height: height.max(1),
            };
            if managed.is_open() && !with_toolbar {
                self.backend.redraw(managed.handle);
            }
        }
    }

    /// Updates local minimized flag WITHOUT queuing a wire `WindowAction::Minimize` (H8).
    pub fn set_local_minimized(&mut self, key: SurfaceKey, minimized: bool) {
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.desc.minimized = minimized;
        }
    }

    /// Forwards a local window resize into `controller` and updates the cached viewport layout.
    #[cfg(test)]
    pub fn handle_resize(
        &mut self,
        controller: &mut WindowController,
        key: SurfaceKey,
        width: u32,
        height: u32,
    ) -> Result<InputId, WindowError> {
        let id = controller.queue_action(key, WindowAction::Resize { width, height })?;
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.desc.view_size = ViewSize { width, height };
        }
        Ok(id)
    }

    /// Updates the window title for one managed surface (e.g. when an approved app name resolves).
    pub fn set_surface_title(&mut self, key: SurfaceKey, title: String) {
        if let Some(managed) = self.surfaces.get_mut(&key)
            && managed.desc.title != title
        {
            managed.desc.title = title;
            self.backend.set_title(managed.handle, &managed.desc.title);
        }
    }

    /// Returns the currently focused visible surface key, if any.
    pub fn focused_visible_surface(&self) -> Option<SurfaceKey> {
        self.surfaces
            .iter()
            .find_map(|(&key, m)| (m.is_open() && m.desc.focused).then_some(key))
            .or_else(|| {
                self.surfaces
                    .iter()
                    .find_map(|(&key, m)| m.is_open().then_some(key))
            })
    }

    /// Whether a new window is still hidden and about to open.
    pub fn waits_for_a_new_window(&self) -> bool {
        self.surfaces.values().any(|m| m.opening.is_some())
    }

    /// Opens the hidden windows that have their first picture or waited long enough for it. They
    /// open in the PC's order, with a program before its dialog: the last one is in front.
    /// Work goes on with a click into a window. So while it is paused, one opens if none is left.
    pub fn open_new_windows(&mut self, now: Instant, paused: bool) {
        let mut one_is_open = self.surfaces.values().any(ManagedSurface::is_open);
        let mut hidden: Vec<&mut ManagedSurface> = self
            .surfaces
            .values_mut()
            .filter(|managed| managed.opening.is_some())
            .collect();
        hidden.sort_by_key(|managed| managed.handle);
        if !paused {
            for opening in hidden.iter_mut().filter_map(|m| m.opening.as_mut()) {
                opening.latest.get_or_insert(now + FIRST_PICTURE_WAIT);
            }
        }
        for managed in hidden {
            let waits = managed.opening.as_ref().is_some_and(|o| o.waits(now));
            if (waits || paused) && one_is_open {
                return;
            }
            managed.opening = None;
            self.backend.open_window(managed.handle, paused);
            one_is_open = true;
        }
    }

    /// Records a local window move/snap position on `key` (updating cached descriptor bounds).
    pub fn handle_move(&mut self, key: SurfaceKey, x: i32, y: i32) {
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.desc.bounds.x = x;
            managed.desc.bounds.y = y;
        }
    }

    /// Marks a minimized surface window as restored.
    pub fn handle_restore(&mut self, key: SurfaceKey) {
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.desc.minimized = false;
        }
    }

    /// Forwards a local window close request into `controller`.
    #[cfg(test)]
    pub fn handle_close(
        &mut self,
        controller: &mut WindowController,
        key: SurfaceKey,
    ) -> Result<InputId, WindowError> {
        controller.queue_action(key, WindowAction::Close)
    }

    /// Maps a local viewport coordinate `(x, y)` on `key` to host physical and DPI-logical pixels.
    /// Returns `Ok(None)` inside letterbox black bars.
    pub fn map_pointer(
        &self,
        controller: &WindowController,
        key: SurfaceKey,
        x: f32,
        y: f32,
    ) -> Result<Option<SurfacePoint>, WindowError> {
        let view = self
            .surfaces
            .get(&key)
            .map(|m| m.desc.view_size)
            .ok_or(WindowError::UnknownSurface)?;
        controller.map_pointer(key, view, x, y)
    }

    /// The size on the PC of the window that this one's picture shows. A window that has a new size
    /// there keeps the picture before until the first new one comes.
    pub fn picture_window(&self, key: SurfaceKey) -> Option<ViewSize> {
        self.backend.picture_window(self.handle_for(key)?)
    }

    /// Uploads decoded pixels onto `key`'s native window texture without clearing or
    /// presenting, so the focused toolbar overlay pass presents video + toolbar once.
    pub fn upload_decoded_frame(&mut self, key: SurfaceKey, frame: &DecodedWorkFrame) -> bool {
        let Some(managed) = self.surfaces.get_mut(&key) else {
            return false;
        };
        if !managed.desc.visible {
            return false;
        }
        let uploaded = self.backend.upload_window_frame(managed.handle, frame);
        if uploaded {
            managed.desc.frame_cleared = false;
            managed.drew_picture();
        }
        uploaded
    }

    /// Uploads and presents a decoded frame on `key`'s native window, preserving its
    /// aspect-ratio letterbox layout. Returns `false` if the surface is unknown or hidden.
    pub fn present_decoded_frame(&mut self, key: SurfaceKey, frame: &DecodedWorkFrame) -> bool {
        if self.surfaces.get(&key).is_some_and(|m| m.opening.is_some()) {
            // It is drawn when it opens.
            return self.upload_decoded_frame(key, frame);
        }
        let Some(managed) = self.surfaces.get_mut(&key) else {
            return false;
        };
        if !managed.desc.visible {
            return false;
        }
        let presented = self.backend.present_window_frame(managed.handle, frame);
        if presented {
            managed.desc.frame_cleared = false;
        }
        presented
    }

    /// Immediately clears presented pixels on one managed surface window.
    pub fn clear_surface_frame(&mut self, key: SurfaceKey) {
        if let Some(managed) = self.surfaces.get_mut(&key) {
            managed.lost_picture();
            self.backend.clear_window_frame(managed.handle);
        }
    }

    /// Immediately clears presented frames across all managed windows (e.g. on focus loss,
    /// ReleaseInput, disconnect, handoff, or revocation).
    pub fn clear_all_frames(&mut self) {
        for managed in self.surfaces.values_mut() {
            managed.lost_picture();
            self.backend.clear_window_frame(managed.handle);
        }
    }

    fn destroy_all_returning_keys_with_hook(
        &mut self,
        mut before_destroy: impl FnMut(&[NativeWindowId]),
    ) -> Vec<SurfaceKey> {
        let all_keys: Vec<SurfaceKey> = self.surfaces.keys().copied().collect();
        let ordered = order_children_first(&self.surfaces, &all_keys);
        let handles_to_destroy: Vec<NativeWindowId> = ordered
            .iter()
            .filter_map(|k| self.surfaces.get(k).map(|m| m.handle))
            .collect();
        if !handles_to_destroy.is_empty() {
            before_destroy(&handles_to_destroy);
        }
        self.handle_to_surface.clear();
        for key in &ordered {
            if let Some(managed) = self.surfaces.remove(key) {
                self.backend.clear_window_frame(managed.handle);
                self.backend.destroy_window(managed.handle);
            }
        }
        ordered
    }

    /// Immediately clears frames and destroys every managed native window in strict
    /// children-before-parents order, invoking `before_destroy` STRICTLY BEFORE any
    /// window/renderer destruction (H1).
    pub fn destroy_all_with_hook(&mut self, before_destroy: impl FnMut(&[NativeWindowId])) {
        let _ = self.destroy_all_returning_keys_with_hook(before_destroy);
    }

    /// Immediately clears frames and destroys every managed native window in strict
    /// children-before-parents order (H1).
    #[cfg(test)]
    pub fn destroy_all(&mut self) {
        self.destroy_all_with_hook(|_| {});
    }
}

fn surface_visible_in_mode(
    surface: &Surface,
    mode: PresentationMode,
    has_monitors: bool,
    total_surfaces: usize,
) -> bool {
    match mode {
        PresentationMode::Desktop => {
            if has_monitors {
                matches!(surface.kind, SurfaceKind::Monitor)
            } else {
                // Host-authenticated `work_video` tracks are stamped `SurfaceKind::Application`;
                // keep them visible in Desktop mode when no separate synthetic Monitor surface exists.
                true
            }
        }
        PresentationMode::AppWindows => {
            matches!(surface.kind, SurfaceKind::Application | SurfaceKind::Dialog)
        }
        PresentationMode::SingleMonitor { display_id } => {
            if has_monitors {
                surface.kind == SurfaceKind::Monitor && surface.key.window.raw() == display_id
            } else {
                surface.key.window.raw() == display_id || total_surfaces == 1
            }
        }
    }
}

fn order_children_first(
    surfaces: &BTreeMap<SurfaceKey, ManagedSurface>,
    subset: &[SurfaceKey],
) -> Vec<SurfaceKey> {
    let mut remaining: BTreeSet<SurfaceKey> = subset.iter().copied().collect();
    let mut ordered = Vec::with_capacity(remaining.len());
    while !remaining.is_empty() {
        let parents_in_remaining: BTreeSet<SurfaceKey> = remaining
            .iter()
            .filter_map(|key| surfaces.get(key).and_then(|m| m.desc.parent))
            .filter(|parent| remaining.contains(parent))
            .collect();
        let leaves: Vec<SurfaceKey> = remaining
            .iter()
            .copied()
            .filter(|key| !parents_in_remaining.contains(key))
            .collect();
        if leaves.is_empty() {
            ordered.extend(remaining.iter().copied());
            break;
        }
        for leaf in leaves {
            remaining.remove(&leaf);
            ordered.push(leaf);
        }
    }
    ordered
}

fn order_parents_first(surfaces: &[Surface]) -> Vec<&Surface> {
    let mut ordered = Vec::with_capacity(surfaces.len());
    let mut added = BTreeSet::new();
    for _ in 0..=surfaces.len() {
        let before = ordered.len();
        for s in surfaces {
            if added.contains(&s.key) {
                continue;
            }
            if s.parent.is_none_or(|p| added.contains(&p)) {
                ordered.push(s);
                added.insert(s.key);
            }
        }
        if ordered.len() == before {
            break;
        }
    }
    ordered
}

#[cfg(test)]
pub(crate) mod test_backend {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct FakeWindow {
        pub parent: Option<NativeWindowId>,
        pub visible: bool,
        pub modal: bool,
        pub cleared_count: u32,
        pub focus_count: u32,
        pub bounds: Rect,
        pub presented_frames: Vec<(u32, u32, u32)>,
        pub picture_window: Option<ViewSize>,
    }

    #[derive(Default, Debug)]
    pub struct FakeWindowBackend {
        next: u64,
        /// Why no window can open.
        pub refuse: Option<String>,
        pub windows: BTreeMap<NativeWindowId, FakeWindow>,
        pub destroyed: Vec<NativeWindowId>,
        /// The windows that were hidden at first, each with how many pictures it had.
        pub opened: Vec<(NativeWindowId, usize)>,
        /// Those of them that must leave the keyboard to another program.
        pub opened_in_a_pause: Vec<NativeWindowId>,
        /// The windows whose last picture was drawn again.
        pub redrawn: Vec<NativeWindowId>,
    }

    /// A grey picture of a window, as its decoder gives it.
    pub fn picture(surface: SurfaceKey) -> DecodedWorkFrame {
        DecodedWorkFrame {
            surface,
            window: ViewSize {
                width: 640,
                height: 400,
            },
            width: 640,
            height: 400,
            format: 0,
            hdr: false,
            full_range: false,
            colorspace: 0,
            frame_number: 7,
            is_idr: true,
            pixels: DecodedWorkPixels::Rgba32 {
                bytes: vec![0x80; 640 * 400 * 4],
                pitch: 640 * 4,
            },
        }
    }

    impl NativeWindowBackend for FakeWindowBackend {
        fn create_window(
            &mut self,
            desc: &SurfaceWindowDescriptor,
            parent: Option<NativeWindowId>,
        ) -> Result<NativeWindowId, String> {
            if let Some(why) = &self.refuse {
                return Err(why.clone());
            }
            self.next += 1;
            let id = NativeWindowId(self.next);
            self.windows.insert(
                id,
                FakeWindow {
                    parent,
                    visible: desc.visible,
                    modal: desc.modal,
                    cleared_count: 0,
                    focus_count: 0,
                    bounds: desc.bounds,
                    presented_frames: Vec::new(),
                    picture_window: None,
                },
            );
            Ok(id)
        }

        fn update_window(&mut self, handle: NativeWindowId, desc: &SurfaceWindowDescriptor) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.bounds = desc.bounds;
                win.modal = desc.modal;
            }
        }

        fn set_parent(&mut self, handle: NativeWindowId, parent: Option<NativeWindowId>) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.parent = parent;
            }
        }

        fn set_visible(&mut self, handle: NativeWindowId, visible: bool) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.visible = visible;
            }
        }

        fn open_window(&mut self, handle: NativeWindowId, paused: bool) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.visible = true;
                self.opened.push((handle, win.presented_frames.len()));
                if paused {
                    self.opened_in_a_pause.push(handle);
                }
            }
        }

        fn focus_window(&mut self, handle: NativeWindowId) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.focus_count += 1;
            }
        }

        fn present_window_frame(
            &mut self,
            handle: NativeWindowId,
            frame: &DecodedWorkFrame,
        ) -> bool {
            let Some(win) = self.windows.get_mut(&handle) else {
                return false;
            };
            win.presented_frames
                .push((frame.width, frame.height, frame.frame_number));
            win.picture_window = Some(frame.window);
            true
        }

        fn picture_window(&self, handle: NativeWindowId) -> Option<ViewSize> {
            self.windows.get(&handle)?.picture_window
        }

        fn redraw(&mut self, handle: NativeWindowId) {
            self.redrawn.push(handle);
        }

        fn clear_window_frame(&mut self, handle: NativeWindowId) {
            if let Some(win) = self.windows.get_mut(&handle) {
                win.cleared_count += 1;
                win.presented_frames.clear();
                win.picture_window = None;
            }
        }

        fn destroy_window(&mut self, handle: NativeWindowId) {
            if self.windows.remove(&handle).is_some() {
                self.destroyed.push(handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_backend::{FakeWindowBackend, picture};
    use super::*;
    use nightjar_policy::workstation::{
        AttachmentResponse, AttachmentResult, FrameStamp, PresentationId, Role, Scope, WorkOffer,
        windows::{Incarnation, WindowId},
    };

    fn key(window: u64, incarnation: u64) -> SurfaceKey {
        SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation))
    }

    fn attached_controller() -> (WindowController, FrameStamp) {
        let mut controller = WindowController::new();
        controller.negotiate(WorkOffer::Compatible);
        let scope = Scope {
            presentation: PresentationId::new(1),
            role: Role::Control,
        };
        let req = controller.begin_attach(scope).unwrap().request;
        controller
            .receive_attachment(AttachmentResponse {
                request: req.request,
                selection_revision: req.selection_revision,
                result: AttachmentResult::Affirmative {
                    generation: 5,
                    isolation_verified: true,
                    scope,
                },
            })
            .unwrap();
        let stamp = FrameStamp {
            generation: 5,
            selection_revision: req.selection_revision,
            presentation: scope.presentation,
        };
        (controller, stamp)
    }

    #[test]
    fn reconciles_two_app_windows_modal_dialog_parenting_resize_close_and_mode_switch() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);

        let monitor = Surface {
            key: key(1, 1),
            kind: SurfaceKind::Monitor,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            scale_pct: 100,
        };
        let app_a = Surface {
            key: key(10, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 100,
                y: 100,
                width: 1280,
                height: 720,
            },
            scale_pct: 125,
        };
        let app_b = Surface {
            key: key(20, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 300,
                y: 200,
                width: 1024,
                height: 768,
            },
            scale_pct: 100,
        };
        let dialog = Surface {
            key: key(30, 1),
            kind: SurfaceKind::Dialog,
            parent: Some(app_a.key),
            modal: true,
            bounds: Rect {
                x: 400,
                y: 300,
                width: 480,
                height: 320,
            },
            scale_pct: 125,
        };

        // Pass dialog before its parent in input slice; manager must create parent first.
        let report = manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 1,
                    surfaces: vec![dialog, monitor, app_a, app_b],
                    focused: Some(app_a.key),
                },
            )
            .unwrap();
        assert_eq!(report.created.len(), 4);
        assert_eq!(manager.surface_count(), 4);

        // Modal dialog must be parented to app_a's native handle and receive routed focus!
        let app_a_handle = manager.handle_for(app_a.key).unwrap();
        let dialog_handle = manager.handle_for(dialog.key).unwrap();
        let fake_dialog = &manager.backend().windows[&dialog_handle];
        assert_eq!(fake_dialog.parent, Some(app_a_handle));
        assert!(fake_dialog.modal);
        assert_eq!(controller.focused(), Some(dialog.key));

        // In AppWindows mode, monitor is hidden and the two apps + dialog are visible.
        let visible = manager.visible_surfaces();
        assert_eq!(visible, vec![app_a.key, app_b.key, dialog.key]);

        // Present frames so actions & input work on app_b and dialog.
        for s_key in [monitor.key, app_a.key, app_b.key, dialog.key] {
            manager
                .accept_surface_frame(
                    &mut controller,
                    SurfaceFrame {
                        stamp,
                        snapshot_revision: 1,
                        surface: s_key,
                        revision: 1,
                    },
                )
                .unwrap();
        }

        // Resize & close on app_b forward cleanly through WindowController.
        let resize_id = manager
            .handle_resize(&mut controller, app_b.key, 1440, 900)
            .unwrap();
        assert_eq!(
            controller.dispatch(resize_id).unwrap(),
            nightjar_policy::workstation::windows::QueuedEvent::Action {
                surface: app_b.key,
                action: WindowAction::Resize {
                    width: 1440,
                    height: 900
                }
            }
        );
        let close_id = manager.handle_close(&mut controller, app_b.key).unwrap();
        assert_eq!(
            controller.dispatch(close_id).unwrap(),
            nightjar_policy::workstation::windows::QueuedEvent::Action {
                surface: app_b.key,
                action: WindowAction::Close,
            }
        );

        // Switching to Desktop mode shows monitor and hides app windows WITHOUT ending session.
        manager.set_presentation_mode(PresentationMode::Desktop);
        assert_eq!(manager.visible_surfaces(), vec![monitor.key]);
        assert_eq!(
            controller.session().phase(),
            nightjar_policy::workstation::Phase::Attached
        );

        // Switching back to AppWindows restores app windows cleanly.
        manager.set_presentation_mode(PresentationMode::AppWindows);
        assert_eq!(
            manager.visible_surfaces(),
            vec![app_a.key, app_b.key, dialog.key]
        );

        // Clear all frames marks every surface cleared and notifies backend.
        manager.clear_all_frames();
        assert!(manager.descriptor(app_a.key).unwrap().frame_cleared);
        assert_eq!(manager.backend().windows[&app_a_handle].cleared_count, 1);

        // H1: destroy_all MUST destroy child dialogs BEFORE their parent windows!
        manager.destroy_all();
        let destroyed = &manager.backend().destroyed;
        let dialog_pos = destroyed
            .iter()
            .position(|&h| h == dialog_handle)
            .expect("dialog destroyed");
        let parent_pos = destroyed
            .iter()
            .position(|&h| h == app_a_handle)
            .expect("parent destroyed");
        assert!(
            dialog_pos < parent_pos,
            "child dialog must be destroyed BEFORE its parent window (destroyed order: {destroyed:?})"
        );
    }

    #[test]
    fn reconcile_destroys_children_before_parents_and_clears_on_empty_inventory() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);

        let parent = Surface {
            key: key(100, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            scale_pct: 100,
        };
        let child = Surface {
            key: key(10, 1), // Deliberately lower WindowId than parent!
            kind: SurfaceKind::Dialog,
            parent: Some(parent.key),
            modal: true,
            bounds: Rect {
                x: 200,
                y: 150,
                width: 400,
                height: 300,
            },
            scale_pct: 100,
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 1,
                    surfaces: vec![child, parent],
                    focused: Some(parent.key),
                },
            )
            .unwrap();
        let parent_handle = manager.handle_for(parent.key).unwrap();
        let child_handle = manager.handle_for(child.key).unwrap();

        // Removing both in a snapshot update (empty inventory) clears surfaces AND destroys child first!
        let report = manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 2,
                    surfaces: Vec::new(),
                    focused: None,
                },
            )
            .unwrap();
        assert_eq!(manager.surface_count(), 0);
        assert_eq!(report.destroyed, vec![child.key, parent.key]);
        assert_eq!(
            manager.backend().destroyed,
            vec![child_handle, parent_handle]
        );
    }

    #[derive(Default)]
    struct FailingCreateBackend {
        inner: FakeWindowBackend,
        fail_surface: Option<SurfaceKey>,
    }

    impl NativeWindowBackend for FailingCreateBackend {
        fn create_window(
            &mut self,
            desc: &SurfaceWindowDescriptor,
            parent: Option<NativeWindowId>,
        ) -> Result<NativeWindowId, String> {
            if self.fail_surface == Some(desc.key) {
                return Err("mock window creation failure".into());
            }
            self.inner.create_window(desc, parent)
        }
        fn update_window(&mut self, handle: NativeWindowId, desc: &SurfaceWindowDescriptor) {
            self.inner.update_window(handle, desc);
        }
        fn set_parent(&mut self, handle: NativeWindowId, parent: Option<NativeWindowId>) {
            self.inner.set_parent(handle, parent);
        }
        fn set_visible(&mut self, handle: NativeWindowId, visible: bool) {
            self.inner.set_visible(handle, visible);
        }
        fn focus_window(&mut self, handle: NativeWindowId) {
            self.inner.focus_window(handle);
        }
        fn clear_window_frame(&mut self, handle: NativeWindowId) {
            self.inner.clear_window_frame(handle);
        }
        fn destroy_window(&mut self, handle: NativeWindowId) {
            self.inner.destroy_window(handle);
        }
    }

    #[test]
    fn failed_create_window_is_reported_and_never_focused_or_routed() {
        let (mut controller, stamp) = attached_controller();
        let failed = Surface {
            key: key(55, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
            scale_pct: 100,
        };
        let mut manager = MultiWindowManager::new(FailingCreateBackend {
            fail_surface: Some(failed.key),
            ..Default::default()
        });
        manager.set_presentation_mode(PresentationMode::AppWindows);

        let report = manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 1,
                    surfaces: vec![failed],
                    focused: Some(failed.key),
                },
            )
            .unwrap();
        assert!(report.created.is_empty());
        assert_eq!(
            report.failed_creations,
            vec![(failed.key, "mock window creation failure".to_string())]
        );
        assert!(manager.handle_for(failed.key).is_none());
        assert!(manager.descriptor(failed.key).is_none());
        assert!(
            manager
                .backend()
                .inner
                .windows
                .values()
                .all(|w| w.focus_count == 0)
        );
    }

    /// The title bar of the full desktop read "Work App 6792610501251190064".
    #[test]
    fn a_window_is_called_after_its_pc_until_its_app_is_known() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.name_pc("WorkPC");
        let desktop = Surface {
            key: key(6_792_610_501_251_190_064, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 2880,
                height: 1800,
            },
            scale_pct: 250,
        };
        let snapshot = SurfaceSnapshot {
            stamp,
            revision: 1,
            surfaces: vec![desktop],
            focused: Some(desktop.key),
        };
        manager
            .reconcile_snapshot(&mut controller, snapshot)
            .unwrap();
        let title = |manager: &MultiWindowManager<_>| {
            manager.descriptor(desktop.key).unwrap().title.clone()
        };
        assert_eq!(title(&manager), "Nightjar Work · WorkPC");

        manager.set_surface_title(desktop.key, "Nightjar Work · Notepad".to_owned());
        assert_eq!(title(&manager), "Nightjar Work · Notepad");
    }

    /// The PC's next list: with every list each of these windows has a new incarnation.
    fn next_list<B: NativeWindowBackend>(
        manager: &mut MultiWindowManager<B>,
        controller: &mut WindowController,
        stamp: FrameStamp,
        revision: u64,
        windows: &[(u64, Rect)],
    ) -> ReconcileReport {
        let surfaces: Vec<Surface> = windows
            .iter()
            .map(|&(window, bounds)| Surface {
                key: key(window, revision),
                kind: SurfaceKind::Application,
                parent: None,
                modal: false,
                bounds,
                scale_pct: 100,
            })
            .collect();
        let focused = controller
            .focused()
            .and_then(|old| surfaces.iter().find(|s| s.key.window == old.window))
            .map(|surface| surface.key);
        let snapshot = SurfaceSnapshot {
            stamp,
            revision,
            surfaces,
            focused,
        };
        manager.reconcile_snapshot(controller, snapshot).unwrap()
    }

    const EDITOR: Rect = Rect {
        x: 60,
        y: 40,
        width: 640,
        height: 400,
    };
    const BROWSER: Rect = Rect {
        x: 200,
        y: 100,
        width: 800,
        height: 480,
    };
    const DIALOG: Rect = Rect {
        x: 120,
        y: 90,
        width: 320,
        height: 200,
    };

    #[test]
    fn a_new_window_opens_with_its_first_picture_and_a_dialog_after_its_program() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);
        let mut list = |manager: &mut MultiWindowManager<_>, revision, windows: &[(u64, Rect)]| {
            next_list(manager, &mut controller, stamp, revision, windows);
        };
        let shows = |manager: &MultiWindowManager<FakeWindowBackend>, window, revision| {
            let handle = manager.handle_for(key(window, revision)).unwrap();
            manager.backend().windows[&handle].visible
        };
        let now = Instant::now();

        // The first one opens at once: it also says why there is no picture.
        list(&mut manager, 1, &[(10, EDITOR)]);
        assert!(shows(&manager, 10, 1) && !manager.waits_for_a_new_window());

        // A program opens with a dialog. The one in use keeps the focus as long as they are hidden.
        let three = [(10, EDITOR), (40, BROWSER), (30, DIALOG)];
        list(&mut manager, 2, &three);
        manager.open_new_windows(now, false);
        assert!(!shows(&manager, 40, 2) && !shows(&manager, 30, 2));
        assert_eq!(manager.focused_visible_surface(), Some(key(10, 2)));
        assert!(manager.waits_for_a_new_window());

        // The dialog's picture comes first, then a new list, then the program's picture.
        assert!(manager.present_decoded_frame(key(30, 2), &picture(key(30, 2))));
        manager.open_new_windows(now, false);
        assert!(!shows(&manager, 30, 2), "not behind its program");
        list(&mut manager, 3, &three);
        assert!(manager.upload_decoded_frame(key(40, 3), &picture(key(40, 3))));
        manager.open_new_windows(now, false);
        let [program, dialog] = [40, 30].map(|n| manager.handle_for(key(n, 3)).unwrap());
        assert_eq!(manager.backend().opened, [(program, 1), (dialog, 1)]);
        assert!(manager.backend().opened_in_a_pause.is_empty());
        assert!(!manager.waits_for_a_new_window());

        // Those without a picture open after a while all the same, and all together.
        let two_new = [(10, EDITOR), (50, BROWSER), (55, DIALOG)];
        list(&mut manager, 4, &two_new);
        manager.open_new_windows(now, false);
        assert!(!shows(&manager, 50, 4) && !shows(&manager, 55, 4));
        manager.open_new_windows(now + FIRST_PICTURE_WAIT, false);
        assert!(shows(&manager, 50, 4) && shows(&manager, 55, 4));

        // Black again before it opened, it waits for another picture.
        list(&mut manager, 5, &[(10, EDITOR), (70, BROWSER)]);
        assert!(manager.upload_decoded_frame(key(70, 5), &picture(key(70, 5))));
        manager.clear_all_frames();
        manager.open_new_windows(now, false);
        assert!(!shows(&manager, 70, 5));
        assert!(manager.upload_decoded_frame(key(70, 5), &picture(key(70, 5))));
        manager.open_new_windows(now, false);
        assert!(shows(&manager, 70, 5));

        // And one opens at once when no other window is left.
        list(&mut manager, 6, &[(10, EDITOR), (60, BROWSER)]);
        assert!(!shows(&manager, 60, 6));
        list(&mut manager, 7, &[(60, BROWSER)]);
        manager.open_new_windows(now, false);
        assert!(shows(&manager, 60, 7));
    }

    #[test]
    fn windows_the_pc_still_has_stay_open_while_others_come_and_go() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);
        let list = |manager: &mut MultiWindowManager<_>,
                    controller: &mut WindowController,
                    revision,
                    windows: &[(u64, Rect)]| {
            next_list(manager, controller, stamp, revision, windows)
        };

        let two = [(10, EDITOR), (20, BROWSER)];
        assert_eq!(
            list(&mut manager, &mut controller, 1, &two).created,
            [key(10, 1), key(20, 1)]
        );
        let [editor, browser] = [10, 20].map(|n| manager.handle_for(key(n, 1)).unwrap());
        manager.focus_surface(&mut controller, key(10, 1)).unwrap();
        manager.set_surface_title(key(10, 1), "Nightjar Work · Notepad".to_owned());
        manager.handle_move(key(10, 1), 700, 50);
        manager.update_local_viewport(key(10, 1), 900, 600);
        for window in [10, 20] {
            let surface = key(window, 1);
            assert!(manager.present_decoded_frame(surface, &picture(surface)));
        }
        manager.mark_presented_revision(key(10, 1), 7);
        let raised = manager.backend().windows[&editor].focus_count;

        // A dialog, or another app, opens beside them.
        let three = [(10, EDITOR), (20, BROWSER), (30, DIALOG)];
        let opened = list(&mut manager, &mut controller, 2, &three);
        assert_eq!(opened.created, [key(30, 2)]);
        assert_eq!(opened.destroyed, []);
        assert_eq!(manager.handle_for(key(10, 2)), Some(editor));
        assert_eq!(manager.handle_for(key(20, 2)), Some(browser));
        assert_eq!(manager.surface_for_handle(editor), Some(key(10, 2)));
        assert_eq!(manager.handle_for(key(10, 1)), None);
        let window = &manager.backend().windows[&editor];
        assert_eq!(window.presented_frames, [(640, 400, 7)], "its last picture");
        assert_eq!(window.focus_count, raised, "not over the new window");
        let desc = manager.descriptor(key(10, 2)).unwrap();
        let own = ViewSize {
            width: 900,
            height: 600,
        };
        assert_eq!((desc.key, desc.view_size), (key(10, 2), own));
        assert!(desc.focused && desc.presented_revision.is_none());
        assert_eq!(desc.title, "Nightjar Work · Notepad");

        // It closes, then the browser does.
        let dialog = manager.handle_for(key(30, 2)).unwrap();
        let closed = list(&mut manager, &mut controller, 3, &two);
        assert_eq!(closed.destroyed, [key(30, 2)]);
        let one = [(10, EDITOR)];
        let closed = list(&mut manager, &mut controller, 4, &one);
        assert_eq!(closed.destroyed, [key(20, 3)]);
        assert_eq!(manager.backend().destroyed, [dialog, browser]);
        assert_eq!(manager.handle_for(key(10, 4)), Some(editor));

        // The browser is started again: the PC gives its new window another number.
        let again = [(10, EDITOR), (21, BROWSER)];
        let opened = list(&mut manager, &mut controller, 5, &again);
        assert_eq!(opened.created, [key(21, 5)]);
        assert_ne!(manager.handle_for(key(21, 5)), Some(browser));
        assert_eq!(manager.handle_for(key(10, 5)), Some(editor));

        // A PC with 8.1.0 or older numbers all windows anew with every list.
        let anew = [(110, EDITOR), (121, BROWSER)];
        let replaced = list(&mut manager, &mut controller, 6, &anew);
        assert_eq!(replaced.created, [key(110, 6), key(121, 6)]);
        assert_eq!(replaced.destroyed, [key(10, 5), key(21, 5)]);
        assert_eq!(manager.surface_count(), 2);
    }

    #[test]
    fn remote_geom_update_preserves_locally_resized_view_size() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);

        let initial = Surface {
            key: key(77, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            scale_pct: 100,
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 1,
                    surfaces: vec![initial],
                    focused: Some(initial.key),
                },
            )
            .unwrap();

        let local_size = ViewSize {
            width: 900,
            height: 600,
        };
        manager.update_local_viewport(initial.key, local_size.width, local_size.height);

        let resized_remote = Surface {
            bounds: Rect {
                x: 10,
                y: 20,
                width: 1920,
                height: 1080,
            },
            ..initial
        };
        let report = manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 2,
                    surfaces: vec![resized_remote],
                    focused: Some(initial.key),
                },
            )
            .unwrap();
        assert_eq!(report.updated, vec![initial.key]);
        let desc = manager.descriptor(initial.key).unwrap();
        assert_eq!(desc.view_size, local_size);
        assert_eq!(desc.bounds, resized_remote.bounds);
    }

    /// An app's window with these bounds on the PC, shown in its own size.
    fn window_at(bounds: Rect) -> SurfaceWindowDescriptor {
        SurfaceWindowDescriptor {
            key: key(1, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds,
            scale_pct: 100,
            view_size: ViewSize {
                width: bounds.width,
                height: bounds.height,
            },
            visible: true,
            minimized: false,
            focused: false,
            presented_revision: None,
            frame_cleared: false,
            title: String::new(),
        }
    }

    /// A screen that needs no display. SDL's video and everything made with it belong to `test`.
    #[cfg(not(target_vendor = "apple"))] // There SDL starts its video on the process's main thread only.
    fn on_a_dummy_screen(test: impl FnOnce(SDL_Rect)) {
        use nightjar_desktop_media::sdl;
        let _guard = sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: SDL's video starts and ends here, on one thread.
        unsafe {
            assert!(SDL_SetHintWithPriority(
                SDL_HINT_VIDEO_DRIVER,
                c"dummy".as_ptr(),
                SDL_HINT_OVERRIDE
            ));
            assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", sdl::error());
            let mut screen = SDL_Rect::default();
            assert!(SDL_GetDisplayUsableBounds(
                SDL_GetPrimaryDisplay(),
                &mut screen
            ));
            test(screen);
            SDL_QuitSubSystem(SDL_INIT_VIDEO);
            SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
        }
    }

    #[cfg(not(target_vendor = "apple"))]
    fn place(backend: &SdlWindowBackend, handle: NativeWindowId) -> (i32, i32, i32, i32) {
        let window = backend.raw_window(handle).unwrap();
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        // SAFETY: a live window of this test, on its thread.
        unsafe {
            SDL_GetWindowPosition(window, &mut x, &mut y);
            SDL_GetWindowSize(window, &mut w, &mut h);
        }
        (x, y, w, h)
    }

    /// Moves and resizes a window as a person does.
    #[cfg(not(target_vendor = "apple"))]
    fn put(backend: &SdlWindowBackend, handle: NativeWindowId, (x, y, w, h): (i32, i32, i32, i32)) {
        let window = backend.raw_window(handle).unwrap();
        // SAFETY: a live window of this test, on its thread.
        unsafe {
            assert!(SDL_SetWindowPosition(window, x, y) && SDL_SetWindowSize(window, w, h));
        }
    }

    /// The PC's screens may be larger than this device's, or beside where it has one.
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn a_window_the_screen_has_no_room_for_opens_and_grows_whole_on_it() {
        on_a_dummy_screen(|screen| {
            let (w, h) = (screen.w as u32, screen.h as u32);
            let mut backend = SdlWindowBackend::new();

            // Three screens wide, two high, and all of it beside this device's screen.
            let huge = Rect {
                x: screen.w,
                y: 0,
                width: w * 3,
                height: h * 2,
            };
            let whole = (
                0,
                0,
                screen.w,
                (f64::from(screen.h) * 2.0 / 3.0).round() as i32,
            );
            let opened = backend.create_window(&window_at(huge), None).unwrap();
            assert_eq!(place(&backend, opened), whole);

            // One that fits stays where the PC has it, and has room again when it grows.
            let small = Rect {
                x: 60,
                y: 40,
                width: w / 2,
                height: h / 2,
            };
            let grown = backend.create_window(&window_at(small), None).unwrap();
            let own = (60, 40, screen.w / 2, screen.h / 2);
            assert_eq!(place(&backend, grown), own);
            let mut desc = window_at(small);
            desc.bounds = huge;
            backend.update_window(grown, &desc);
            assert_eq!(place(&backend, grown), (0, 40, whole.2, whole.3));
            // Shown smaller than on the PC, it still follows the PC's next size.
            desc.view_size = ViewSize {
                width: whole.2 as u32,
                height: whole.3 as u32,
            };
            desc.bounds = small;
            backend.update_window(grown, &desc);
            assert_eq!(place(&backend, grown), (0, 40, own.2, own.3));

            // One that the person pushed over the edge is not pulled back when it shrinks.
            put(&backend, grown, (screen.w - 50, 40, own.2, own.3));
            desc.view_size = ViewSize {
                width: own.2 as u32,
                height: own.3 as u32,
            };
            desc.bounds.width = w / 4;
            backend.update_window(grown, &desc);
            assert_eq!(
                place(&backend, grown),
                (screen.w - 50, 40, screen.w / 4, own.3)
            );
        });
    }

    /// SDL asks its hint while it shows a window, and tells of the window right then.
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn only_a_window_that_opens_in_a_pause_leaves_the_keyboard_alone() {
        unsafe extern "C" fn shown(asks: *mut std::ffi::c_void, event: *mut SDL_Event) -> bool {
            // SAFETY: a live event of SDL's, and the test's own list.
            unsafe {
                if (*event).event_type() == SDL_EVENT_WINDOW_SHOWN {
                    let asked = SDL_GetHintBoolean(SDL_HINT_WINDOW_ACTIVATE_WHEN_SHOWN, true);
                    (*asks.cast::<Vec<bool>>()).push(asked);
                }
            }
            true
        }
        on_a_dummy_screen(|screen| {
            let mut asks = Vec::<bool>::new();
            let list = (&raw mut asks).cast();
            // SAFETY: the list is there until the watch is gone, and all of it is on this thread.
            unsafe { assert!(SDL_AddEventWatch(Some(shown), list)) };
            let mut backend = SdlWindowBackend::new();
            let mut hidden = window_at(Rect {
                x: 0,
                y: 0,
                width: screen.w as u32 / 2,
                height: screen.h as u32 / 2,
            });
            hidden.visible = false;
            for paused in [true, false] {
                let window = backend.create_window(&hidden, None).unwrap();
                backend.open_window(window, paused);
            }
            // SAFETY: the same watch as above.
            unsafe { SDL_RemoveEventWatch(Some(shown), list) };
            assert_eq!(asks, [false, true]);
        });
    }

    /// SDL puts another display to the right of the last one. Only on Linux is SDL part of the program,
    /// so that a test reaches this function of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_window_that_grows_stays_on_its_own_screen() {
        unsafe extern "C" {
            fn SDL_AddBasicVideoDisplay(mode: *const SDL_DisplayMode) -> SDL_DisplayID;
        }
        on_a_dummy_screen(|screen| {
            // SAFETY: SDL's video runs, and SDL copies the mode of the display it has.
            let second = unsafe {
                let mode = SDL_GetDesktopDisplayMode(SDL_GetPrimaryDisplay());
                assert!(!mode.is_null());
                SDL_AddBasicVideoDisplay(mode)
            };
            assert_ne!(second.0, 0);
            let mut backend = SdlWindowBackend::new();
            // Once grown, the middle of the first one would lie on the second screen.
            for (at, grown) in [(screen.w / 2 + 20, 0), (screen.w + 100, screen.w)] {
                let small = Rect {
                    x: at,
                    y: 40,
                    width: 480,
                    height: 300,
                };
                let window = backend.create_window(&window_at(small), None).unwrap();
                assert_eq!(place(&backend, window), (at, 40, 480, 300));
                let mut desc = window_at(small);
                desc.bounds.width = screen.w as u32;
                backend.update_window(window, &desc);
                assert_eq!(place(&backend, window), (grown, 40, screen.w, 300));
            }
        });
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn a_window_that_was_moved_and_resized_stays_so_when_another_one_opens() {
        on_a_dummy_screen(|_| {
            let (mut controller, stamp) = attached_controller();
            let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
            manager.set_presentation_mode(PresentationMode::AppWindows);
            let two = [(10, EDITOR), (20, BROWSER)];
            next_list(&mut manager, &mut controller, stamp, 1, &two);
            let [editor, browser] = [10, 20].map(|n| manager.handle_for(key(n, 1)).unwrap());
            let theirs = place(manager.backend(), browser);
            let mine = (300, 200, 500, 300);
            put(manager.backend(), editor, mine);
            manager.handle_move(key(10, 1), mine.0, mine.1);
            manager.update_local_viewport(key(10, 1), mine.2 as u32, mine.3 as u32);

            // A dialog opens, and the editor's window on the PC grows meanwhile.
            let grown = Rect {
                width: EDITOR.width + 100,
                ..EDITOR
            };
            let three = [(10, grown), (20, BROWSER), (30, DIALOG)];
            next_list(&mut manager, &mut controller, stamp, 2, &three);
            assert_eq!(manager.handle_for(key(10, 2)), Some(editor));
            assert_eq!(place(manager.backend(), editor), mine);
            assert_eq!(place(manager.backend(), browser), theirs);
            next_list(&mut manager, &mut controller, stamp, 3, &two);
            assert_eq!(place(manager.backend(), editor), mine);
        });
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn a_new_window_is_hidden_until_it_has_a_picture_and_opens_where_the_pc_has_it() {
        on_a_dummy_screen(|_| {
            let (mut controller, stamp) = attached_controller();
            let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
            manager.set_presentation_mode(PresentationMode::AppWindows);
            let two = [(10, EDITOR), (30, DIALOG)];
            next_list(&mut manager, &mut controller, stamp, 1, &two);
            let [editor, dialog] = [10, 30].map(|n| manager.handle_for(key(n, 1)).unwrap());
            let hidden = |manager: &MultiWindowManager<SdlWindowBackend>, handle| {
                let window = manager.backend().raw_window(handle).unwrap();
                // SAFETY: a live window of this test, on its thread.
                unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_HIDDEN != 0 }
            };
            let now = Instant::now();
            manager.open_new_windows(now, false);
            assert!(!hidden(&manager, editor) && hidden(&manager, dialog));
            assert!(manager.present_decoded_frame(key(30, 1), &picture(key(30, 1))));
            manager.open_new_windows(now, false);
            assert!(!hidden(&manager, dialog));
            let own = (120, 90, DIALOG.width as i32, DIALOG.height as i32);
            assert_eq!(place(manager.backend(), dialog), own);
        });
    }

    const fn size(width: u32, height: u32) -> ViewSize {
        ViewSize { width, height }
    }

    /// Red, green, blue and white: a window's quarters from its top left to its bottom right.
    #[cfg(not(target_vendor = "apple"))]
    const QUARTERS: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]];

    #[cfg(not(target_vendor = "apple"))]
    fn quarter(x: f32, y: f32, window: ViewSize) -> [u8; 3] {
        let right = usize::from(x >= window.width as f32 / 2.0);
        let low = usize::from(y >= window.height as f32 / 2.0);
        QUARTERS[low * 2 + right]
    }

    /// A 1280x720 frame as the PC's shader fills it (`content` in color.hlsl): the window in its own
    /// shape and in the middle, black around it.
    #[cfg(not(target_vendor = "apple"))]
    fn from_the_pc(surface: SurfaceKey, window: ViewSize) -> DecodedWorkFrame {
        let (width, height) = (1280, 720);
        let (w, h) = (window.width as f32, window.height as f32);
        let scale = (width as f32 / w).min(height as f32 / h);
        let bars = (
            (width as f32 - w * scale) / 2.0,
            (height as f32 - h * scale) / 2.0,
        );
        let mut bytes = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let (x, y) = (x as f32 + 0.5 - bars.0, y as f32 + 0.5 - bars.1);
                let inside = x >= 0.0 && y >= 0.0 && x < w * scale && y < h * scale;
                let [r, g, b] = if inside {
                    quarter(x / scale, y / scale, window)
                } else {
                    [0; 3]
                };
                bytes.extend([r, g, b, 255]);
            }
        }
        DecodedWorkFrame {
            window,
            width: width as u32,
            height: height as u32,
            pixels: DecodedWorkPixels::Rgba32 {
                bytes,
                pitch: width * 4,
            },
            ..picture(surface)
        }
    }

    /// Draws the window again and reads its pixels, row by row.
    #[cfg(not(target_vendor = "apple"))]
    fn shown(
        manager: &mut MultiWindowManager<SdlWindowBackend>,
        handle: NativeWindowId,
    ) -> Vec<[u8; 3]> {
        let (_, _, w, h) = place(manager.backend(), handle);
        let mut shown = Vec::new();
        assert!(
            manager
                .backend_mut()
                .render_overlay_pass(handle, |_, renderer| {
                    // SAFETY: the live renderer of this window, on this test's thread.
                    unsafe {
                        let pixels = SDL_RenderReadPixels(renderer, std::ptr::null());
                        assert!(!pixels.is_null());
                        assert_eq!(((*pixels).w, (*pixels).h), (w, h));
                        for y in 0..h {
                            for x in 0..w {
                                let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
                                assert!(SDL_ReadSurfacePixel(
                                    pixels, x, y, &mut r, &mut g, &mut b, &mut a
                                ));
                                shown.push([r, g, b]);
                            }
                        }
                        SDL_DestroySurface(pixels);
                    }
                })
        );
        shown
    }

    /// Compares each spot with what a click there would hit.
    #[cfg(not(target_vendor = "apple"))]
    fn what_shows_is_what_a_click_hits(
        manager: &mut MultiWindowManager<SdlWindowBackend>,
        controller: &WindowController,
        surface: SurfaceKey,
        window: ViewSize,
    ) {
        let handle = manager.handle_for(surface).unwrap();
        let (_, _, w, h) = place(manager.backend(), handle);
        let shown = shown(manager, handle);
        let hits = |x: i32, y: i32| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            match manager.map_pointer(controller, surface, x, y).unwrap() {
                Some(at) => quarter(at.physical_x as f32, at.physical_y as f32, window),
                None => [0; 3],
            }
        };
        let mut seen = BTreeSet::new();
        for (x, y) in (0..h)
            .step_by(5)
            .flat_map(|y| (0..w).step_by(5).map(move |x| (x, y)))
        {
            let hit = hits(x, y);
            // Two pixels from a border a smooth picture has mixed colors.
            let near = [(-2, 0), (2, 0), (0, -2), (0, 2)];
            if near.iter().any(|(dx, dy)| {
                let (x, y) = (x + dx, y + dy);
                x >= 0 && y >= 0 && x < w && y < h && hits(x, y) != hit
            }) {
                continue;
            }
            seen.insert(hit);
            let drawn = shown[(y * w + x) as usize];
            assert!(
                drawn.iter().zip(hit).all(|(a, b)| a.abs_diff(b) < 32),
                "{window:?} in {w}x{h}: {drawn:?} shows at {x}, {y}, and a click hits {hit:?}"
            );
        }
        assert!(QUARTERS.iter().all(|color| seen.contains(color)));
        // Only a window of another shape than the picture may have bars.
        let same = size(w as u32, h as u32) == window;
        assert_eq!(seen.contains(&[0; 3]), !same, "{window:?} in {w}x{h}");
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn a_window_shows_its_content_alone_and_undistorted_at_every_size() {
        on_a_dummy_screen(|_| {
            for (window, kind) in [
                (size(640, 480), SurfaceKind::Application),
                (size(624, 441), SurfaceKind::Application),
                (size(900, 150), SurfaceKind::Application),
                (size(200, 700), SurfaceKind::Application),
                (size(640, 360), SurfaceKind::Application),
                // The full desktop in another shape than the stream.
                (size(800, 500), SurfaceKind::Monitor),
            ] {
                let (mut controller, stamp) = attached_controller();
                let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
                if kind == SurfaceKind::Application {
                    manager.set_presentation_mode(PresentationMode::AppWindows);
                }
                let list = |revision, window: ViewSize| SurfaceSnapshot {
                    stamp,
                    revision,
                    surfaces: vec![Surface {
                        key: key(10, revision),
                        kind,
                        parent: None,
                        modal: false,
                        bounds: Rect {
                            x: 40,
                            y: 30,
                            width: window.width,
                            height: window.height,
                        },
                        scale_pct: 100,
                    }],
                    focused: Some(key(10, revision)),
                };
                manager
                    .reconcile_snapshot(&mut controller, list(1, window))
                    .unwrap();
                let first = key(10, 1);
                assert!(manager.present_decoded_frame(first, &from_the_pc(first, window)));
                what_shows_is_what_a_click_hits(&mut manager, &controller, first, window);

                // Somebody drags its edge, and no new picture comes.
                let handle = manager.handle_for(first).unwrap();
                for (w, h) in [(700, 300), (300, 700), (555, 555)] {
                    put(manager.backend(), handle, (40, 30, w, h));
                    manager.update_local_viewport(first, w as u32, h as u32);
                    what_shows_is_what_a_click_hits(&mut manager, &controller, first, window);
                }
            }
        });
    }

    /// A window as high as the frame arrives pixel for pixel. Text would go soft if any were mixed.
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn lines_of_one_pixel_stay_sharp_in_a_window_as_high_as_the_frame() {
        on_a_dummy_screen(|_| {
            let (mut controller, stamp) = attached_controller();
            let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
            manager.set_presentation_mode(PresentationMode::AppWindows);
            let bounds = Rect {
                x: 40,
                y: 0,
                width: 300,
                height: 720,
            };
            next_list(&mut manager, &mut controller, stamp, 1, &[(10, bounds)]);
            let mut frame = from_the_pc(key(10, 1), size(300, 720));
            let DecodedWorkPixels::Rgba32 { bytes, .. } = &mut frame.pixels else {
                unreachable!()
            };
            for (at, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = at % 1280;
                let light = (490..790).contains(&x) && x % 2 == 0;
                pixel[..3].fill(if light { 255 } else { 0 });
            }
            assert!(manager.present_decoded_frame(key(10, 1), &frame));
            let handle = manager.handle_for(key(10, 1)).unwrap();
            assert_eq!(place(manager.backend(), handle), (40, 0, 300, 720));
            for (at, pixel) in shown(&mut manager, handle).into_iter().enumerate() {
                let light = if at % 300 % 2 == 0 { 255 } else { 0 };
                assert_eq!(pixel, [light; 3], "column {}", at % 300);
            }
        });
    }

    /// The old picture stays until the new one is there, and has to keep its shape so long.
    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn a_window_that_changes_its_shape_on_the_pc_distorts_neither_picture() {
        on_a_dummy_screen(|_| {
            let (mut controller, stamp) = attached_controller();
            let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
            manager.set_presentation_mode(PresentationMode::AppWindows);
            let (before, after) = (size(640, 480), size(400, 600));
            let bounds = |window: ViewSize| Rect {
                x: 40,
                y: 30,
                width: window.width,
                height: window.height,
            };
            next_list(
                &mut manager,
                &mut controller,
                stamp,
                1,
                &[(10, bounds(before))],
            );
            let (old, new) = (key(10, 1), key(10, 2));
            assert!(manager.present_decoded_frame(old, &from_the_pc(old, before)));
            next_list(
                &mut manager,
                &mut controller,
                stamp,
                2,
                &[(10, bounds(after))],
            );
            let handle = manager.handle_for(new).unwrap();
            assert_eq!(place(manager.backend(), handle), (40, 30, 400, 600));
            assert_eq!(manager.descriptor(new).unwrap().view_size, after);

            // 400 by 300 in the middle.
            let mut colors = Vec::new();
            assert!(
                manager
                    .backend_mut()
                    .render_overlay_pass(handle, |_, renderer| {
                        // SAFETY: the live renderer of this window, on this test's thread.
                        unsafe {
                            let pixels = SDL_RenderReadPixels(renderer, std::ptr::null());
                            for (x, y) in [
                                (5, 140),
                                (5, 160),
                                (395, 160),
                                (5, 440),
                                (395, 440),
                                (395, 460),
                            ] {
                                let (mut r, mut g, mut b, mut a) = (0, 0, 0, 0);
                                assert!(SDL_ReadSurfacePixel(
                                    pixels, x, y, &mut r, &mut g, &mut b, &mut a
                                ));
                                colors.push([r, g, b]);
                            }
                            SDL_DestroySurface(pixels);
                        }
                    })
            );
            let [red, green, blue, white] = QUARTERS;
            assert_eq!(colors, [[0; 3], red, green, blue, white, [0; 3]]);
            assert_eq!(manager.picture_window(new), Some(before));

            assert!(manager.present_decoded_frame(new, &from_the_pc(new, after)));
            assert_eq!(manager.picture_window(new), Some(after));
            what_shows_is_what_a_click_hits(&mut manager, &controller, new, after);
        });
    }

    /// 800x600 on the PC, in a frame of 1280x720.
    #[test]
    fn a_picture_fills_its_window_on_a_scaled_screen_too() {
        let (window, frame) = (size(800, 600), size(1280, 720));
        for (view, output) in [
            (size(800, 600), (800, 600)),
            (size(640, 480), (800, 600)),
            (size(400, 300), (800, 600)),
        ] {
            let (part, place) = picture_rects(window, frame, view, output).unwrap();
            let part = part.expect("the frame has bars");
            assert_eq!((part.x, part.y, part.w, part.h), (160.0, 0.0, 960.0, 720.0));
            assert_eq!(
                (place.x, place.y, place.w, place.h),
                (0.0, 0.0, 800.0, 600.0)
            );
        }
        // A maximised window, at 100, 125 and 200 %: each pixel of the PC's is one here.
        for view in [size(1280, 640), size(1024, 512), size(640, 320)] {
            let (part, _) = picture_rects(size(1280, 640), frame, view, (1280, 640)).unwrap();
            let part = part.unwrap();
            assert_eq!((part.x, part.y, part.w, part.h), (0.0, 40.0, 1280.0, 640.0));
        }
        // 125 %, and wider than the window on the PC.
        let (_, place) = picture_rects(window, frame, size(800, 480), (1000, 600)).unwrap();
        assert_eq!(
            (place.x, place.y, place.w, place.h),
            (100.0, 0.0, 800.0, 600.0)
        );
        assert!(
            picture_rects(size(1920, 1080), frame, frame, (1280, 720))
                .unwrap()
                .0
                .is_none()
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn both_work_windows_draw_new_pictures_after_device_loss() {
        on_a_dummy_screen(|_| {
            let (mut controller, stamp) = attached_controller();
            let mut manager = MultiWindowManager::new(SdlWindowBackend::new());
            manager.set_presentation_mode(PresentationMode::AppWindows);
            next_list(
                &mut manager,
                &mut controller,
                stamp,
                1,
                &[(10, EDITOR), (20, BROWSER)],
            );
            let windows = [key(10, 1), key(20, 1)].map(|surface| {
                let handle = manager.handle_for(surface).unwrap();
                let window = manager.backend().raw_window(handle).unwrap();
                let frame = from_the_pc(surface, size(640, 400));
                assert!(manager.present_decoded_frame(surface, &frame));
                (surface, handle, window, frame)
            });
            manager.open_new_windows(Instant::now(), false);
            let recovery = nightjar_desktop_media::render_device::Recovery::default();
            for kind in [SDL_EVENT_RENDER_DEVICE_LOST, SDL_EVENT_RENDER_DEVICE_RESET] {
                // SAFETY: this test owns SDL video and its queue, and only sets the event type.
                unsafe {
                    let mut event: SDL_Event = std::mem::zeroed();
                    event.r#type = kind.0;
                    assert!(SDL_PushEvent(&mut event));
                    assert!(recovery.is_lost());
                    SDL_FlushEvent(kind.0);
                }
                let blank = manager
                    .backend_mut()
                    .rebuild_renderers(Instant::now(), false);
                assert_eq!(blank, windows.each_ref().map(|(_, handle, ..)| *handle));
                for (surface, handle, window, frame) in &windows {
                    assert_eq!(manager.backend().raw_window(*handle), Some(*window));
                    assert!(manager.backend().picture_window(*handle).is_none());
                    assert!(manager.present_decoded_frame(*surface, frame));
                    assert!(shown(&mut manager, *handle).contains(&QUARTERS[0]));
                }
            }
        });
    }

    /// While the driver restarts there is no renderer, or only the processor's.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_work_window_tries_for_its_graphics_renderer_again_but_not_at_every_picture() {
        on_a_dummy_screen(|_| {
            let mut backend = SdlWindowBackend::new();
            let bounds = Rect {
                x: 0,
                y: 0,
                width: 640,
                height: 400,
            };
            let handle = backend.create_window(&window_at(bounds), None).unwrap();
            let frame = from_the_pc(key(10, 1), size(640, 400));
            let mut now = Instant::now();
            // This screen only has the processor's, which was the window's own.
            assert!(backend.rebuild_renderers(now, false).is_empty());
            assert!(!backend.renderer_due(now + Duration::from_secs(60)));

            // The PC is asked for a picture once the window can draw it, and only then.
            let none = |_: *mut SDL_Window| std::ptr::null_mut();
            assert!(backend.present_window_frame(handle, &frame));
            assert!(backend.rebuild_renderers_with(now, false, none).is_empty());
            now += Duration::from_secs(4);
            assert!(backend.rebuild_renderers_with(now, true, none).is_empty());
            now += Duration::from_secs(4);
            assert_eq!(backend.rebuild_renderers(now, true), [handle]);
            assert!(backend.rebuild_renderers(now, false).is_empty());

            backend.rebuild_renderers_with(now, false, none);
            for _ in 0..3 {
                assert!(!backend.present_window_frame(handle, &frame));
                assert!(backend.windows[&handle].renderer.is_null());
            }
            assert!(!backend.renderer_due(now + Duration::from_millis(249)));
            for _ in 0..20 {
                now += Duration::from_secs(4);
                assert!(backend.renderer_due(now), "without one it never gives up");
                backend.rebuild_renderers_with(now, true, none);
            }

            // Its own was a graphics one: it draws with the processor's meanwhile, a few tries long.
            backend.windows.get_mut(&handle).unwrap().software = false;
            backend.rebuild_renderers(now, false);
            assert!(backend.present_window_frame(handle, &frame));
            let mut tries = 0;
            while backend.renderer_due(now + Duration::from_secs(4)) {
                now += Duration::from_secs(4);
                assert_eq!(backend.rebuild_renderers(now, true), [handle]);
                assert!(backend.present_window_frame(handle, &frame));
                tries += 1;
            }
            assert_eq!(tries, RENDERER_TRIES);
        });
    }

    /// The desktop here may resize one that nobody uses, and its picture may stand still.
    #[test]
    fn a_window_beside_the_one_in_use_is_drawn_again_when_its_size_changes() {
        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(FakeWindowBackend::default());
        manager.set_presentation_mode(PresentationMode::AppWindows);
        let two = [(10, EDITOR), (20, BROWSER)];
        next_list(&mut manager, &mut controller, stamp, 1, &two);
        let now = Instant::now();
        manager.open_new_windows(now, false);
        manager.open_new_windows(now + FIRST_PICTURE_WAIT, false);
        let used = manager.focused_visible_surface().unwrap();
        let other = [key(10, 1), key(20, 1)]
            .into_iter()
            .find(|k| *k != used)
            .unwrap();
        manager.update_local_viewport(used, 500, 300);
        assert!(
            manager.backend().redrawn.is_empty(),
            "its toolbar would flicker"
        );
        manager.update_local_viewport(other, 500, 300);
        assert_eq!(
            manager.backend().redrawn,
            [manager.handle_for(other).unwrap()]
        );
    }

    #[test]
    fn hidpi_bounds_and_update_window_resize_guards() {
        let base = Rect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert_eq!(logical_window_size(base, 2.0), (1280, 720));
        assert_eq!(logical_window_size(base, 1.0), (2560, 1440));
        assert_eq!(logical_window_size(base, 0.0), (2560, 1440));

        let mut desc = window_at(base);
        // Modal/scale_pct change with unchanged bounds must not resize.
        desc.modal = true;
        desc.scale_pct = 150;
        assert!(!should_resize_on_update(
            base,
            (1280, 720),
            &desc,
            Some((1280, 720)),
        ));

        // Ordinary remote bounds change where viewport still matches previous remote logical
        // (or previous physical bounds) resizes cleanly instead of comparing against new bounds!
        let grown = Rect {
            x: 0,
            y: 0,
            width: 3200,
            height: 1800,
        };
        desc.bounds = grown;
        // Case A: viewport still equals previous physical bounds (before SDL resize event).
        desc.view_size = ViewSize {
            width: 2560,
            height: 1440,
        };
        assert!(should_resize_on_update(
            base,
            (1280, 720),
            &desc,
            Some((1280, 720)),
        ));
        // Case B: viewport equals previous HiDPI logical size (after SDL resize event).
        desc.view_size = ViewSize {
            width: 1280,
            height: 720,
        };
        assert!(should_resize_on_update(
            base,
            (1280, 720),
            &desc,
            Some((1280, 720)),
        ));

        // Locally resized window keeps its user-chosen size even when remote bounds change.
        assert!(!should_resize_on_update(
            base,
            (1280, 720),
            &desc,
            Some((1100, 650)),
        ));
        desc.view_size = ViewSize {
            width: 900,
            height: 600,
        };
        assert!(!should_resize_on_update(
            base,
            (1280, 720),
            &desc,
            Some((1280, 720)),
        ));
    }

    #[test]
    fn reconcile_successive_snapshots_applies_remote_resize_and_preserves_local_resize() {
        /// Simulates `SdlWindowBackend`'s per-window `last_remote_bounds` + `last_remote_logical`
        /// + current SDL logical window size driven end-to-end by `MultiWindowManager`.
        struct TrackedWindow {
            last_bounds: Rect,
            last_logical: (i32, i32),
            cur_logical: (i32, i32),
            resizes: u32,
        }

        struct ResizeTrackingBackend {
            density: f32,
            next: u64,
            windows: BTreeMap<NativeWindowId, TrackedWindow>,
        }

        impl ResizeTrackingBackend {
            fn new(density: f32) -> Self {
                Self {
                    density,
                    next: 0,
                    windows: BTreeMap::new(),
                }
            }

            fn simulate_local_user_resize(&mut self, handle: NativeWindowId, w: i32, h: i32) {
                if let Some(entry) = self.windows.get_mut(&handle) {
                    entry.cur_logical = (w, h);
                }
            }

            fn logical_size(&self, handle: NativeWindowId) -> (i32, i32) {
                self.windows[&handle].cur_logical
            }

            fn resize_count(&self, handle: NativeWindowId) -> u32 {
                self.windows[&handle].resizes
            }
        }

        impl NativeWindowBackend for ResizeTrackingBackend {
            fn create_window(
                &mut self,
                desc: &SurfaceWindowDescriptor,
                _parent: Option<NativeWindowId>,
            ) -> Result<NativeWindowId, String> {
                self.next += 1;
                let id = NativeWindowId(self.next);
                let logical = logical_window_size(desc.bounds, self.density);
                self.windows.insert(
                    id,
                    TrackedWindow {
                        last_bounds: desc.bounds,
                        last_logical: logical,
                        cur_logical: logical,
                        resizes: 0,
                    },
                );
                Ok(id)
            }

            fn update_window(&mut self, handle: NativeWindowId, desc: &SurfaceWindowDescriptor) {
                if let Some(win) = self.windows.get_mut(&handle) {
                    if should_resize_on_update(
                        win.last_bounds,
                        win.last_logical,
                        desc,
                        Some(win.cur_logical),
                    ) {
                        let next_logical = logical_window_size(desc.bounds, self.density);
                        win.cur_logical = next_logical;
                        win.last_logical = next_logical;
                        win.resizes += 1;
                    }
                    win.last_bounds = desc.bounds;
                }
            }

            fn set_parent(&mut self, _handle: NativeWindowId, _parent: Option<NativeWindowId>) {}
            fn set_visible(&mut self, _handle: NativeWindowId, _visible: bool) {}
            fn focus_window(&mut self, _handle: NativeWindowId) {}
            fn clear_window_frame(&mut self, _handle: NativeWindowId) {}
            fn destroy_window(&mut self, handle: NativeWindowId) {
                self.windows.remove(&handle);
            }
        }

        let (mut controller, stamp) = attached_controller();
        let mut manager = MultiWindowManager::new(ResizeTrackingBackend::new(2.0));
        manager.set_presentation_mode(PresentationMode::AppWindows);

        // Snapshot 1: initial 2560x1440 surface on 2x HiDPI -> logical (1280, 720).
        let s1 = Surface {
            key: key(88, 1),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            },
            scale_pct: 200,
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 1,
                    surfaces: vec![s1],
                    focused: Some(s1.key),
                },
            )
            .unwrap();
        let handle = manager.handle_for(s1.key).unwrap();
        assert_eq!(manager.backend().logical_size(handle), (1280, 720));
        // SDL delivers the initial logical window size back into `update_local_viewport`.
        manager.update_local_viewport(s1.key, 1280, 720);

        // Snapshot 2: ordinary remote resize to 3200x1800 -> MUST recognize as remote and resize to (1600, 900)!
        let s2 = Surface {
            bounds: Rect {
                x: 0,
                y: 0,
                width: 3200,
                height: 1800,
            },
            ..s1
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 2,
                    surfaces: vec![s2],
                    focused: Some(s1.key),
                },
            )
            .unwrap();
        assert_eq!(
            manager.backend().logical_size(handle),
            (1600, 900),
            "ordinary remote resize must update native window logical size"
        );
        assert_eq!(manager.backend().resize_count(handle), 1);
        manager.update_local_viewport(s1.key, 1600, 900);

        // User locally resizes window to (1024, 640).
        manager
            .backend_mut()
            .simulate_local_user_resize(handle, 1024, 640);
        manager.update_local_viewport(s1.key, 1024, 640);

        // Snapshot 3: unchanged remote bounds (only scale_pct change) -> MUST preserve local resize!
        let s3 = Surface {
            scale_pct: 175,
            ..s2
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 3,
                    surfaces: vec![s3],
                    focused: Some(s1.key),
                },
            )
            .unwrap();
        assert_eq!(manager.backend().logical_size(handle), (1024, 640));
        assert_eq!(manager.backend().resize_count(handle), 1);
        assert_eq!(
            manager.descriptor(s1.key).unwrap().view_size,
            ViewSize {
                width: 1024,
                height: 640
            }
        );

        // Snapshot 4: subsequent remote bounds change -> STILL preserves genuine local user resize!
        let s4 = Surface {
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            ..s3
        };
        manager
            .reconcile_snapshot(
                &mut controller,
                SurfaceSnapshot {
                    stamp,
                    revision: 4,
                    surfaces: vec![s4],
                    focused: Some(s1.key),
                },
            )
            .unwrap();
        assert_eq!(manager.backend().logical_size(handle), (1024, 640));
        assert_eq!(manager.backend().resize_count(handle), 1);
        assert_eq!(
            manager.descriptor(s1.key).unwrap().view_size,
            ViewSize {
                width: 1024,
                height: 640
            }
        );
    }
}
