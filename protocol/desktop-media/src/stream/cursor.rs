//! Remote cursor shape caching, debounced hiding, and overlay sprite rendering.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use image::{Rgba, RgbaImage};
use nightjar_core::control::events::CursorShape;
use rubylight_protocol::cursor_shape::{CursorPosition, CursorState};
use sdl3_sys::everything::*;

/// How long a hide from the PC waits for a show that cancels it. Windows hides the cursor for a
/// moment while it changes it, and hiding at once made it flicker. Moonlight V+'s
/// `REMOTE_CURSOR_HIDE_DEBOUNCE_MS` (https://github.com/qiin2333/moonlight-qt, GPL-3.0).
/// Automatic mouse mode never waits for it: there the PC's cursor state says what shows.
pub const HIDE_DELAY: Duration = Duration::from_millis(150);

/// Converts straight-alpha RGBA bytes to premultiplied RGBA in place so GPU bilinear scaling
/// does not darken transparent edges and `ui_pq` encodes cursors identically to egui's textures.
fn premultiply_rgba(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
        px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
        px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
    }
}

/// One cached cursor image for overlay sprite rendering in Captured mouse (relative) mode,
/// where SDL hides the OS cursor during `SDL_SetWindowRelativeMouseMode(true)`.
struct OverlaySprite {
    /// Compact pixel buffer dimensions (at most 127x127) uploaded to the GPU texture.
    width: u32,
    height: u32,
    /// Logical extent in stream pixels (`original_width` x `original_height` when shrunk).
    logical_size: (u32, u32),
    /// Hotspot in logical stream pixels.
    hotspot: (f32, f32),
    /// Built-in fallback arrow keeps a minimum scale of 1.0 so it does not shrink below 12x18.
    min_scale_one: bool,
    rgba: Vec<u8>,
    texture: *mut SDL_Texture,
}

impl OverlaySprite {
    fn new(
        width: u32,
        height: u32,
        logical_size: (u32, u32),
        hotspot: (f32, f32),
        mut rgba: Vec<u8>,
    ) -> Self {
        premultiply_rgba(&mut rgba);
        Self {
            width,
            height,
            logical_size,
            hotspot,
            min_scale_one: false,
            rgba,
            texture: std::ptr::null_mut(),
        }
    }

    /// Where the sprite lands on `renderer`, in the renderer's units. `factor` is the
    /// streamed picture's scale (displayed size / stream size), so the pointer keeps the
    /// size the host drew it relative to the picture rather than either display's scale.
    fn draw_rect(&self, wx: f32, wy: f32, factor: f32) -> SDL_FRect {
        let factor = if self.min_scale_one {
            factor.max(1.0)
        } else {
            factor.max(f32::MIN_POSITIVE)
        };
        SDL_FRect {
            x: wx - self.hotspot.0 * factor,
            y: wy - self.hotspot.1 * factor,
            w: self.logical_size.0 as f32 * factor,
            h: self.logical_size.1 as f32 * factor,
        }
    }

    fn destroy(&mut self) {
        if !self.texture.is_null() {
            // SAFETY: texture was created by SDL_CreateTexture on the stream's renderer.
            unsafe { SDL_DestroyTexture(self.texture) };
            self.texture = std::ptr::null_mut();
        }
    }

    /// Ensures the premultiplied RGBA bitmap is uploaded to `renderer` and returns the texture, or null.
    unsafe fn ensure_texture(&mut self, renderer: *mut SDL_Renderer) -> *mut SDL_Texture {
        if !self.texture.is_null() || self.width == 0 || self.height == 0 {
            return self.texture;
        }
        // SAFETY: caller guarantees `renderer` is a live `SDL_Renderer` on the main thread.
        let tex = unsafe {
            SDL_CreateTexture(
                renderer,
                SDL_PIXELFORMAT_RGBA32,
                SDL_TEXTUREACCESS_STATIC,
                self.width as i32,
                self.height as i32,
            )
        };
        if tex.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: `tex` is a live `SDL_Texture` of `width * height` RGBA32 pixels and `self.rgba`
        // holds `width * height * 4` bytes.
        unsafe {
            SDL_SetTextureBlendMode(tex, SDL_BLENDMODE_BLEND_PREMULTIPLIED);
            if !SDL_UpdateTexture(
                tex,
                std::ptr::null(),
                self.rgba.as_ptr().cast(),
                (self.width * 4) as i32,
            ) {
                SDL_DestroyTexture(tex);
                return std::ptr::null_mut();
            }
        }
        self.texture = tex;
        tex
    }
}

/// Whether SDL sizes `SDL_CreateColorCursor` surfaces in logical points rather than physical
/// pixels: macOS/iOS (`NSImage` points) and Linux Wayland (`Wayland_ShowCursor` sets
/// `wp_viewport_set_destination` to the custom surface's dimensions in logical surface units when
/// the window uses `SDL_WINDOW_HIGH_PIXEL_DENSITY`). Windows and X11 draw them in physical pixels.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn os_cursor_in_points() -> bool {
    true
}

#[cfg(target_os = "linux")]
fn os_cursor_in_points() -> bool {
    crate::sdl::video_driver_is("wayland")
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    target_os = "linux"
)))]
fn os_cursor_in_points() -> bool {
    false
}

/// The OS cursor surface's scale: surface pixels per stream pixel. `dst_w` is the picture's width
/// in render pixels, and `in_points` is true when SDL interprets the cursor surface in logical
/// points (macOS/iOS and Linux Wayland) so it must be divided by `pixel_density`.
fn os_cursor_scale_for(dst_w: f32, stream_w: i32, pixel_density: f32, in_points: bool) -> f32 {
    let pixels = dst_w / stream_w as f32;
    if in_points {
        // Render pixels per logical point: macOS NSImage and Wayland wp_viewport cursors are sized in points.
        let density = if pixel_density.is_finite() {
            pixel_density.clamp(1.0, 4.0)
        } else {
            1.0
        };
        pixels / density
    } else {
        pixels
    }
}

fn os_cursor_scale(dst_w: f32, stream_w: i32, pixel_density: f32) -> f32 {
    os_cursor_scale_for(dst_w, stream_w, pixel_density, os_cursor_in_points())
}

/// One cached OS cursor (`SDL_CreateColorCursor`) with the compact received image it was made
/// from, so a resize, fullscreen change or another video scale can make it again in a single
/// resample pass at the size the picture draws it.
struct OsSprite {
    /// Logical extent in stream pixels (`original_width` x `original_height` when shrunk).
    logical_size: (u32, u32),
    /// Hotspot in logical stream pixels.
    hotspot: (u16, u16),
    /// Compact received RGBA pixels (at most 127x127).
    source: RgbaImage,
    cursor: *mut SDL_Cursor,
    /// The surface size and hotspot the shown cursor was made at.
    made: (u32, u32, u32, u32),
    /// Target surface size that last failed to create, so `set_picture` does not retry every frame.
    failed_target: Option<(u32, u32, u32, u32)>,
}

impl OsSprite {
    fn size_at(&self, factor: f32) -> (u32, u32, u32, u32) {
        // A stream far smaller than the window would make an enormous surface; keep the
        // allocation bounded while still scaling with the picture.
        let (lw, lh) = self.logical_size;
        let edge = lw.max(lh).max(1) as f32;
        let factor = factor.min(1024.0 / edge);
        geometry(lw, lh, self.hotspot.0, self.hotspot.1, factor)
    }

    fn destroy(&mut self) {
        if !self.cursor.is_null() {
            // SAFETY: the cursor was created by SDL_CreateColorCursor.
            unsafe { SDL_DestroyCursor(self.cursor) };
            self.cursor = std::ptr::null_mut();
        }
    }
}

/// Low-level OS cursor lifecycle operations, abstracted so unit tests can verify ordering
/// (new cursor set before old cursor destroyed) and failure retry suppression deterministically.
trait OsOps {
    fn create_cursor(
        &mut self,
        pixels: &mut [u8],
        w: u32,
        h: u32,
        x: u32,
        y: u32,
        hidpi: Option<(&[u8], u32, u32)>,
    ) -> Result<*mut SDL_Cursor, String>;
    fn set_cursor(&mut self, cursor: *mut SDL_Cursor);
    fn destroy_cursor(&mut self, cursor: *mut SDL_Cursor);
    /// SDL's own arrow as the current cursor; whether it shows is [`Self::show_cursor`]'s.
    fn set_default(&mut self);
    /// Shows or hides the OS cursor (relative mouse mode hides it whatever this says).
    fn show_cursor(&mut self, show: bool);
}

struct SdlOsOps;

impl OsOps for SdlOsOps {
    fn create_cursor(
        &mut self,
        pixels: &mut [u8],
        w: u32,
        h: u32,
        x: u32,
        y: u32,
        hidpi: Option<(&[u8], u32, u32)>,
    ) -> Result<*mut SDL_Cursor, String> {
        // SAFETY: `pixels` holds `w * h * 4` RGBA32 bytes and outlives `surface`, which is
        // destroyed right after `SDL_CreateColorCursor` copies its pixels.
        let surface = unsafe {
            SDL_CreateSurfaceFrom(
                w as i32,
                h as i32,
                SDL_PIXELFORMAT_RGBA32,
                pixels.as_mut_ptr().cast(),
                (w * 4) as i32,
            )
        };
        if surface.is_null() {
            return Err(crate::sdl::error());
        }
        // On HiDPI logical-point backends (Wayland, macOS), attach the higher-resolution source
        // image as an SDL alternate surface so the compositor renders a crisp native-DPI cursor
        // while keeping `(w, h)` as the logical pointer extent.
        let mut alt_copy: Vec<u8> = Vec::new();
        let alt_surface =
            if let Some((alt_pixels, aw, ah)) = hidpi.filter(|&(_, aw, ah)| aw > w || ah > h) {
                alt_copy.extend_from_slice(alt_pixels);
                // SAFETY: `alt_copy` holds `aw * ah * 4` RGBA32 bytes and outlives `alt_surface`.
                let alt = unsafe {
                    SDL_CreateSurfaceFrom(
                        aw as i32,
                        ah as i32,
                        SDL_PIXELFORMAT_RGBA32,
                        alt_copy.as_mut_ptr().cast(),
                        (aw * 4) as i32,
                    )
                };
                if !alt.is_null() {
                    // SAFETY: both `surface` and `alt` are live SDL surfaces on the main thread.
                    unsafe {
                        let _ = SDL_AddSurfaceAlternateImage(surface, alt);
                    }
                }
                alt
            } else {
                std::ptr::null_mut()
            };
        // SAFETY: `surface` (and any alternate image) is live and backed by slices until destroyed below.
        let cursor = unsafe { SDL_CreateColorCursor(surface, x as i32, y as i32) };
        // SAFETY: destroy `surface` before `alt_surface` and before `pixels`/`alt_copy` drop.
        unsafe {
            SDL_DestroySurface(surface);
            if !alt_surface.is_null() {
                SDL_DestroySurface(alt_surface);
            }
        }
        if cursor.is_null() {
            return Err(crate::sdl::error());
        }
        Ok(cursor)
    }

    fn set_cursor(&mut self, cursor: *mut SDL_Cursor) {
        // SAFETY: the cursor was made by SDL.
        unsafe { SDL_SetCursor(cursor) };
    }

    fn destroy_cursor(&mut self, cursor: *mut SDL_Cursor) {
        // SAFETY: the cursor was created by SDL_CreateColorCursor.
        unsafe { SDL_DestroyCursor(cursor) };
    }

    fn set_default(&mut self) {
        // SAFETY: SDL's own cursor, on the main thread.
        unsafe { SDL_SetCursor(SDL_GetDefaultCursor()) };
    }

    fn show_cursor(&mut self, show: bool) {
        // SAFETY: SDL's cursor state, on the main thread.
        unsafe {
            if show != SDL_CursorVisible() {
                if show {
                    SDL_ShowCursor();
                } else {
                    SDL_HideCursor();
                }
            }
        }
    }
}

/// Makes `sprite` an SDL cursor at `factor` (surface pixels per stream pixel), scaling once
/// directly from the compact source pixels. When `activate` is true, installs the new cursor
/// before destroying the old one so SDL does not briefly revert to the default OS cursor.
fn remake_os_with(
    sprite: &mut OsSprite,
    factor: f32,
    activate: bool,
    ops: &mut impl OsOps,
) -> Result<(), String> {
    let target @ (w, h, x, y) = sprite.size_at(factor);
    let mut pixels = scale(&sprite.source, w, h);
    let hidpi = os_cursor_in_points().then(|| {
        (
            sprite.source.as_raw().as_slice(),
            sprite.source.width(),
            sprite.source.height(),
        )
    });
    let cursor = ops.create_cursor(pixels.as_mut(), w, h, x, y, hidpi)?;
    let old = std::mem::replace(&mut sprite.cursor, cursor);
    sprite.made = target;
    sprite.failed_target = None;
    if activate {
        ops.set_cursor(cursor);
    }
    if !old.is_null() {
        ops.destroy_cursor(old);
    }
    Ok(())
}

/// `width` by `height` at `factor` (surface pixels per stream pixel) and its hotspot, which
/// stays inside.
fn geometry(width: u32, height: u32, x: u16, y: u16, factor: f32) -> (u32, u32, u32, u32) {
    let factor = factor.max(f32::MIN_POSITIVE);
    let w = ((width as f32 * factor).round() as u32).max(1);
    let h = ((height as f32 * factor).round() as u32).max(1);
    (
        w,
        h,
        ((x as f32 * factor).round() as u32).min(w - 1),
        ((y as f32 * factor).round() as u32).min(h - 1),
    )
}

/// Logical cursor extent and hotspot in stream pixels: when the host shrank a large cursor to
/// fit the wire limit, scales the hotspot to the original extent without upscaling the pixel
/// buffer (which would amplify RAM/VRAM up to 128 MB across 32 cached entries and double-resample).
fn logical_geometry(
    width: u16,
    height: u16,
    hotspot_x: u16,
    hotspot_y: u16,
    original_width: u16,
    original_height: u16,
) -> (u32, u32, u16, u16) {
    if original_width == 0 || original_height == 0 {
        return (
            u32::from(width),
            u32::from(height),
            hotspot_x.min(width.saturating_sub(1)),
            hotspot_y.min(height.saturating_sub(1)),
        );
    }
    let at = |point: u16, from: u16, to: u16| {
        if from == 0 {
            return 0;
        }
        ((u32::from(point) * u32::from(to) + u32::from(from) / 2) / u32::from(from))
            .min(u32::from(to).saturating_sub(1)) as u16
    };
    (
        u32::from(original_width),
        u32::from(original_height),
        at(hotspot_x, width, original_width),
        at(hotspot_y, height, original_height),
    )
}

/// Crisp built-in 12x18 white arrow with black outline, used in overlay mode when the host
/// asks for `Default` or before the first `Image` arrives. Keeps a minimum scale of 1.0 so a
/// 4K stream in a 1080p window does not shrink the fallback arrow to 6x9 px.
fn default_arrow_sprite() -> OverlaySprite {
    const ROWS: [&str; 18] = [
        "B...........",
        "BB..........",
        "BWB.........",
        "BWWB........",
        "BWWWB.......",
        "BWWWWB......",
        "BWWWWWB.....",
        "BWWWWWWB....",
        "BWWWWWWWB...",
        "BWWWWWWWWB..",
        "BWWWWWWWWWB.",
        "BWWWWBBBBBBB",
        "BWWBWWB.....",
        "BWB.BWWB....",
        "BB..BWWB....",
        "B....BWWB...",
        ".....BWWB...",
        "......BB....",
    ];
    let (w, h) = (12u32, ROWS.len() as u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for row in ROWS {
        for ch in row.bytes() {
            match ch {
                b'B' => rgba.extend_from_slice(&[0, 0, 0, 255]),
                b'W' => rgba.extend_from_slice(&[255, 255, 255, 255]),
                _ => rgba.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }
    let mut sprite = OverlaySprite::new(w, h, (w, h), (0.0, 0.0), rgba);
    sprite.min_scale_one = true;
    sprite
}

#[derive(Default)]
pub struct Cursor {
    cache: VecDeque<(u32, OsSprite)>,
    overlay_cache: VecDeque<(u32, OverlaySprite)>,
    default_sprite: Option<OverlaySprite>,
    /// Active cached shape id in overlay mode (`None` draws the built-in default arrow).
    overlay_current: Option<u32>,
    /// Active cached shape id as the OS cursor (`None` shows the OS default arrow).
    os_current: Option<u32>,
    /// The picture's scale in surface units per stream pixel, set by the render loop. An OS
    /// cursor is a point-sized surface on macOS, so it is made at this scale and made again
    /// when it changes.
    picture_scale: Option<f32>,
    /// Cursor ids whose image creation failed, so later `Show { id }` falls back quietly to default.
    failed: HashSet<u32>,
    pub enabled: bool,
    /// Render the host cursor as a lightweight SDL overlay sprite (Captured mouse / relative mode)
    /// rather than modifying the OS cursor.
    pub overlay_mode: bool,
    /// Automatic mouse mode: each image is kept as an OS cursor and as a sprite, since either may
    /// show it next, and `0x5541` gives only images; the PC's cursor state says which shows
    /// ([`Self::show_automatic`]), never a `Hide`, so no `HIDE_DELAY` either.
    pub automatic: bool,
    /// Automatic mode: the sprite draws at the state's position (relative input with a visible
    /// cursor the PC left out of the video).
    auto_sprite: bool,
    /// Whether this cursor session opted into host cursor position sync (`0x5542`).
    pub want_position: bool,
    /// Latest authoritative host cursor position (`0x5542`), when `want_position` is active.
    pub host_position: Option<CursorPosition>,
    /// Whether the host hid the cursor in overlay mode (after `HIDE_DELAY`).
    overlay_hidden: bool,
    /// When a hide from the PC takes effect, unless a show comes first.
    hide_at: Option<Instant>,
    /// The system shows no pointer of its own (Apple TV): the sprite stands for the PC's cursor in
    /// absolute input too, and no OS cursor is ever made or set. Outlives [`Self::clear`].
    pub overlay_only: bool,
    /// The Siri Remote sends keys and nothing here moves the pointer: no sprite, in any mouse mode.
    /// Outlives [`Self::clear`].
    remote_hides: bool,
    /// With `overlay_only` in absolute input: this device's pointer, normalized like the PC's. The
    /// sprite draws there; until it is known, at the PC's position.
    local_position: Option<(u16, u16)>,
    /// The sprite's first draw, or its failure, was logged since the last request.
    draw_logged: bool,
}

/// What a hide from the PC does: when it takes effect, if it waits for one.
fn hide_due(pending: Option<Instant>, visible: bool, now: Instant) -> Option<Instant> {
    match pending {
        Some(at) => Some(at),
        None if visible => Some(now + HIDE_DELAY),
        None => None,
    }
}

impl Cursor {
    /// UIKit has no pointer on Apple TV, whether or not the remote moves one.
    pub fn for_system() -> Self {
        let mut cursor = Self::default();
        cursor.overlay_only = cfg!(target_os = "tvos");
        cursor
    }

    /// Applies a host cursor shape (`0x5541`). Returns `Ok(true)` when overlay rendering needs a
    /// redraw (only in `overlay_mode`).
    pub fn apply(&mut self, shape: CursorShape) -> Result<bool, String> {
        if !self.enabled {
            return Ok(false);
        }
        if self.automatic {
            return self.apply_automatic(shape, &mut SdlOsOps);
        }
        if !matches!(shape, CursorShape::Hide) {
            self.hide_at = None;
        }
        if self.overlay_mode {
            return self.apply_overlay(shape);
        }
        match shape {
            CursorShape::Hide => {
                // SAFETY: querying SDL cursor visibility on the main thread.
                let visible = unsafe { SDL_CursorVisible() };
                self.hide_at = hide_due(self.hide_at, visible, Instant::now());
            }
            CursorShape::Default => {
                self.default_cursor();
            }
            CursorShape::Show { id } => {
                if self.failed.contains(&id) {
                    self.default_cursor();
                    return Ok(false);
                }
                let Some(index) = self.cache.iter().position(|(key, _)| *key == id) else {
                    self.default_cursor();
                    return Err("The PC referenced an unknown cursor.".into());
                };
                let factor = self.picture_scale.unwrap_or(1.0);
                let mut entry = self.cache.remove(index).unwrap();
                let target = entry.1.size_at(factor);
                let active = self.os_current == Some(id);
                if entry.1.made != target
                    && entry.1.failed_target != Some(target)
                    && let Err(error) = remake_os_with(&mut entry.1, factor, active, &mut SdlOsOps)
                {
                    entry.1.destroy();
                    self.failed.insert(id);
                    self.default_cursor();
                    return Err(error);
                }
                // SAFETY: the cursor was made by SDL.
                unsafe {
                    SDL_SetCursor(entry.1.cursor);
                    SDL_ShowCursor();
                }
                self.os_current = Some(id);
                self.cache.push_back(entry);
            }
            CursorShape::Image {
                id,
                width,
                height,
                hotspot_x,
                hotspot_y,
                scale_percent: _,
                original_width,
                original_height,
                rgba,
            } => {
                let (logical_w, logical_h, hx, hy) = logical_geometry(
                    width,
                    height,
                    hotspot_x,
                    hotspot_y,
                    original_width,
                    original_height,
                );
                let source = RgbaImage::from_raw(u32::from(width), u32::from(height), rgba)
                    .expect("validated cursor image");
                let mut sprite = OsSprite {
                    logical_size: (logical_w, logical_h),
                    hotspot: (hx, hy),
                    source,
                    cursor: std::ptr::null_mut(),
                    made: (0, 0, 0, 0),
                    failed_target: None,
                };
                if let Err(error) = remake_os_with(
                    &mut sprite,
                    self.picture_scale.unwrap_or(1.0),
                    false,
                    &mut SdlOsOps,
                ) {
                    self.failed.insert(id);
                    self.default_cursor();
                    return Err(error);
                }
                self.failed.remove(&id);
                // SAFETY: the cursor was made by SDL.
                unsafe {
                    SDL_SetCursor(sprite.cursor);
                    SDL_ShowCursor();
                }
                // The old image with this id is no longer the current cursor.
                if let Some(index) = self.cache.iter().position(|(key, _)| *key == id) {
                    let (_, mut old) = self.cache.remove(index).unwrap();
                    old.destroy();
                }
                self.os_current = Some(id);
                self.cache.push_back((id, sprite));
                if self.cache.len() > 32 {
                    let (_, mut old) = self.cache.pop_front().unwrap();
                    old.destroy();
                }
            }
        }
        Ok(false)
    }

    fn apply_overlay(&mut self, shape: CursorShape) -> Result<bool, String> {
        match shape {
            CursorShape::Hide => {
                self.hide_at = hide_due(self.hide_at, !self.overlay_hidden, Instant::now());
                Ok(false)
            }
            CursorShape::Default => {
                self.overlay_hidden = false;
                self.overlay_current = None;
                Ok(true)
            }
            CursorShape::Show { id } => {
                self.overlay_hidden = false;
                if self.failed.contains(&id) {
                    self.overlay_current = None;
                    return Ok(true);
                }
                let Some(index) = self.overlay_cache.iter().position(|(key, _)| *key == id) else {
                    self.overlay_current = None;
                    return Err("The PC referenced an unknown cursor.".into());
                };
                let entry = self.overlay_cache.remove(index).unwrap();
                self.overlay_cache.push_back(entry);
                self.overlay_current = Some(id);
                Ok(true)
            }
            CursorShape::Image {
                id,
                width,
                height,
                hotspot_x,
                hotspot_y,
                scale_percent: _,
                original_width,
                original_height,
                rgba,
            } => {
                self.overlay_hidden = false;
                let (logical_w, logical_h, hx, hy) = logical_geometry(
                    width,
                    height,
                    hotspot_x,
                    hotspot_y,
                    original_width,
                    original_height,
                );
                if let Some(index) = self.overlay_cache.iter().position(|(key, _)| *key == id) {
                    let (_, mut old) = self.overlay_cache.remove(index).unwrap();
                    old.destroy();
                }
                self.failed.remove(&id);
                self.overlay_cache.push_back((
                    id,
                    OverlaySprite::new(
                        u32::from(width),
                        u32::from(height),
                        (logical_w, logical_h),
                        (f32::from(hx), f32::from(hy)),
                        rgba,
                    ),
                ));
                if self.overlay_cache.len() > 32 {
                    let (_, mut old) = self.overlay_cache.pop_front().unwrap();
                    old.destroy();
                }
                self.overlay_current = Some(id);
                Ok(true)
            }
        }
    }

    /// A shape in automatic mode. A `Hide` changes nothing (the state says what shows); `Default`,
    /// `Show` and `Image` set the OS cursor's and the sprite's image alike. Returns `Ok(true)` when
    /// the sprite shows and needs a redraw.
    fn apply_automatic(
        &mut self,
        shape: CursorShape,
        ops: &mut impl OsOps,
    ) -> Result<bool, String> {
        let redraw = self.auto_sprite;
        if self.overlay_only {
            // The state says what shows, never a hide.
            if matches!(shape, CursorShape::Hide) {
                return Ok(false);
            }
            return self.apply_overlay(shape).map(|_| redraw);
        }
        match shape {
            CursorShape::Hide => Ok(false),
            CursorShape::Default => {
                self.automatic_default(ops);
                Ok(redraw)
            }
            CursorShape::Show { id } => {
                if self.failed.contains(&id) {
                    self.automatic_default(ops);
                    return Ok(redraw);
                }
                let sprite = self.overlay_cache.iter().position(|(key, _)| *key == id);
                let os = self.cache.iter().position(|(key, _)| *key == id);
                let (Some(sprite), Some(os)) = (sprite, os) else {
                    self.automatic_default(ops);
                    return Err("The PC referenced an unknown cursor.".into());
                };
                let entry = self.overlay_cache.remove(sprite).unwrap();
                self.overlay_cache.push_back(entry);
                self.overlay_current = Some(id);
                let factor = self.picture_scale.unwrap_or(1.0);
                let mut entry = self.cache.remove(os).unwrap();
                let target = entry.1.size_at(factor);
                if entry.1.made != target
                    && entry.1.failed_target != Some(target)
                    && let Err(error) = remake_os_with(&mut entry.1, factor, false, ops)
                {
                    entry.1.destroy();
                    self.failed.insert(id);
                    self.automatic_default(ops);
                    return Err(error);
                }
                ops.set_cursor(entry.1.cursor);
                self.os_current = Some(id);
                self.cache.push_back(entry);
                Ok(redraw)
            }
            CursorShape::Image {
                id,
                width,
                height,
                hotspot_x,
                hotspot_y,
                scale_percent: _,
                original_width,
                original_height,
                rgba,
            } => {
                let (logical_w, logical_h, hx, hy) = logical_geometry(
                    width,
                    height,
                    hotspot_x,
                    hotspot_y,
                    original_width,
                    original_height,
                );
                if let Some(index) = self.overlay_cache.iter().position(|(key, _)| *key == id) {
                    let (_, mut old) = self.overlay_cache.remove(index).unwrap();
                    old.destroy();
                }
                let source = RgbaImage::from_raw(u32::from(width), u32::from(height), rgba.clone())
                    .expect("validated cursor image");
                let mut os = OsSprite {
                    logical_size: (logical_w, logical_h),
                    hotspot: (hx, hy),
                    source,
                    cursor: std::ptr::null_mut(),
                    made: (0, 0, 0, 0),
                    failed_target: None,
                };
                if let Err(error) =
                    remake_os_with(&mut os, self.picture_scale.unwrap_or(1.0), false, ops)
                {
                    self.failed.insert(id);
                    self.automatic_default(ops);
                    return Err(error);
                }
                self.failed.remove(&id);
                // The new cursor first: SDL puts its arrow up for a current cursor that goes.
                ops.set_cursor(os.cursor);
                if let Some(index) = self.cache.iter().position(|(key, _)| *key == id) {
                    let (_, mut old) = self.cache.remove(index).unwrap();
                    old.destroy();
                }
                self.os_current = Some(id);
                self.cache.push_back((id, os));
                if self.cache.len() > 32 {
                    let (_, mut old) = self.cache.pop_front().unwrap();
                    old.destroy();
                }
                self.overlay_cache.push_back((
                    id,
                    OverlaySprite::new(
                        u32::from(width),
                        u32::from(height),
                        (logical_w, logical_h),
                        (f32::from(hx), f32::from(hy)),
                        rgba,
                    ),
                ));
                if self.overlay_cache.len() > 32 {
                    let (_, mut old) = self.overlay_cache.pop_front().unwrap();
                    old.destroy();
                }
                self.overlay_current = Some(id);
                Ok(redraw)
            }
        }
    }

    /// Automatic mode: SDL's arrow and the built-in sprite stand for the PC's cursor.
    fn automatic_default(&mut self, ops: &mut impl OsOps) {
        self.os_current = None;
        self.overlay_current = None;
        if !self.overlay_only {
            ops.set_default();
        }
    }

    /// Automatic mode: whether the OS cursor shows the PC's shape (absolute input with a visible
    /// cursor the PC left out of the video, `AutomaticMouse::draws_local_cursor`; hidden
    /// otherwise, never SDL's own arrow instead) and whether the sprite draws
    /// (`AutomaticMouse::draws_sprite`). Both follow the PC's state at once. With `overlay_only` the
    /// sprite draws for both. True when the sprite appeared or went, for a redraw.
    pub fn show_automatic(&mut self, os: bool, sprite: bool) -> bool {
        self.show_automatic_with(os, sprite, &mut SdlOsOps)
    }

    fn show_automatic_with(&mut self, os: bool, sprite: bool, ops: &mut impl OsOps) -> bool {
        if !self.enabled || !self.automatic {
            return false;
        }
        if self.overlay_only {
            let redraw = (os || sprite) != self.auto_sprite;
            self.auto_sprite = os || sprite;
            return redraw;
        }
        if os {
            // The PC's shape, should anything have set another one meanwhile.
            let current = self
                .os_current
                .and_then(|id| self.cache.iter().find(|(key, _)| *key == id))
                .map(|(_, sprite)| sprite.cursor)
                .filter(|cursor| !cursor.is_null());
            match current {
                Some(cursor) => ops.set_cursor(cursor),
                None => ops.set_default(),
            }
        }
        ops.show_cursor(os);
        let redraw = sprite != self.auto_sprite;
        self.auto_sprite = sprite;
        redraw
    }

    /// Automatic mode: the PC's cursor state (`0x5542` version 2) places the sprite; a cursor in
    /// the video is not drawn again. True when a drawn sprite moved, appeared or went.
    pub fn apply_state(&mut self, state: &CursorState) -> bool {
        if !self.enabled || !self.automatic {
            return false;
        }
        let position = CursorPosition {
            visible: state.visible && !state.composited,
            x_norm: state.x_norm,
            y_norm: state.y_norm,
            seq: state.seq,
        };
        let changed = self.position_shows(position);
        self.host_position = Some(position);
        self.auto_sprite && changed
    }

    /// Resets the cursor back to the default arrow. Returns `true` when overlay mode cleared
    /// state and needs a redraw.
    pub fn default_cursor(&mut self) -> bool {
        if self.automatic {
            self.automatic_default(&mut SdlOsOps);
            return self.auto_sprite;
        }
        self.os_current = None;
        if self.overlay_mode {
            self.overlay_current = None;
            self.overlay_hidden = false;
            self.hide_at = None;
            return true;
        }
        self.hide_at = None;
        if self.overlay_only {
            return false;
        }
        // SAFETY: restoring SDL's default cursor and visibility on the main thread.
        unsafe {
            SDL_SetCursor(SDL_GetDefaultCursor());
            SDL_ShowCursor();
        }
        false
    }

    /// Tells the cursor how the streamed picture is displayed: `dst` is the picture's rectangle
    /// in render pixels, `stream` the picture's own size, and `pixel_density` the window's
    /// render pixels per point. An OS cursor is made at the picture's surface scale and made
    /// again when a resize or scaling change moves it.
    pub fn set_picture(&mut self, dst: &SDL_FRect, stream: (i32, i32), pixel_density: f32) {
        self.set_picture_with(dst, stream, pixel_density, &mut SdlOsOps);
    }

    fn set_picture_with(
        &mut self,
        dst: &SDL_FRect,
        stream: (i32, i32),
        pixel_density: f32,
        ops: &mut impl OsOps,
    ) {
        if stream.0 <= 0 || stream.1 <= 0 || dst.w <= 0.0 || !dst.w.is_finite() {
            return;
        }
        let factor = os_cursor_scale(dst.w, stream.0, pixel_density);
        self.picture_scale = Some(factor);
        if !self.enabled || self.overlay_mode || self.overlay_only {
            return;
        }
        let Some(id) = self.os_current else {
            return;
        };
        let Some((_, sprite)) = self.cache.iter_mut().find(|(key, _)| *key == id) else {
            return;
        };
        let target = sprite.size_at(factor);
        if sprite.made == target || sprite.failed_target == Some(target) {
            return;
        }
        if let Err(error) = remake_os_with(sprite, factor, true, ops) {
            sprite.failed_target = Some(target);
            eprintln!("nightjar: host cursor at the new picture scale: {error}");
        }
    }

    /// Whether [`Self::draw_overlay`] will issue a texture draw this frame.
    pub fn draws_overlay(&self) -> bool {
        self.enabled && self.sprite_shown() && self.sprite_position().is_some()
    }

    /// Takes the sprite off the picture for the Siri Remote's keys, or gives it back. True for a
    /// redraw.
    pub fn remote_hides(&mut self, hides: bool) -> bool {
        let was_drawn = self.draws_overlay();
        self.remote_hides = hides;
        was_drawn != self.draws_overlay()
    }

    /// Whether the sprite is on: in automatic mode as its state says, otherwise in overlay mode
    /// until a hide has waited out [`HIDE_DELAY`].
    fn sprite_shown(&self) -> bool {
        if self.remote_hides {
            false
        } else if self.automatic {
            self.auto_sprite
        } else {
            self.overlay_mode && !self.overlay_hidden
        }
    }

    /// How long until a hide from the PC takes effect, for the loop's wait.
    pub fn hide_in(&self, now: Instant) -> Option<Duration> {
        self.hide_at.map(|at| at.saturating_duration_since(now))
    }

    /// Hides the cursor once a hide from the PC has waited out [`HIDE_DELAY`]. Returns `true`
    /// when overlay mode hid its sprite and needs a redraw.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.hide_at.is_some_and(|at| at <= now) {
            self.hide_at = None;
            if self.overlay_mode {
                self.overlay_hidden = true;
                return true;
            }
            // SAFETY: hiding SDL's OS cursor on the main thread.
            unsafe { SDL_HideCursor() };
        }
        false
    }

    /// Records an authoritative host cursor position (`0x5542`) while position sync is active.
    /// Returns `true` when overlay rendering needs a redraw.
    pub fn apply_position(&mut self, pos: CursorPosition) -> bool {
        if !self.enabled || !self.want_position {
            return false;
        }
        let visual_changed = self.position_shows(pos);
        self.host_position = Some(pos);
        self.overlay_mode && visual_changed
    }

    /// Whether a position from the PC changes what a drawn sprite looks like. One that follows
    /// this device's own pointer only appears or goes with the PC's.
    fn position_shows(&self, pos: CursorPosition) -> bool {
        self.host_position.is_none_or(|prev| {
            prev.visible != pos.visible
                || (self.local_position.is_none()
                    && (prev.x_norm != pos.x_norm || prev.y_norm != pos.y_norm))
        })
    }

    /// Puts the sprite on this device's pointer (absolute input with `overlay_only`), or back on
    /// the PC's position with None. True when a drawn sprite moved, for a redraw.
    pub fn follow_local(&mut self, at: Option<(u16, u16)>) -> bool {
        // Manual absolute mode has no automatic warp updates. Follow the host so a
        // move on the PC also moves the sprite before the next button press.
        let at = at.filter(|_| self.overlay_only && self.automatic);
        let was_drawn = self.draws_overlay();
        let moved = at != self.local_position;
        self.local_position = at;
        moved && (was_drawn || self.draws_overlay())
    }

    /// Where the sprite draws, normalized: nowhere while the PC hides its cursor.
    fn sprite_position(&self) -> Option<(u16, u16)> {
        match self.host_position {
            Some(pos) if !pos.visible => None,
            Some(pos) => self.local_position.or(Some((pos.x_norm, pos.y_norm))),
            None => self.local_position,
        }
    }

    /// Maps the sprite's position ([`Self::sprite_position`]: the synced host cursor's, or this
    /// device's own pointer) onto the video destination rectangle `(x, y, w, h)`
    /// when visible.
    pub fn synced_window_point(&self, dest: (f32, f32, f32, f32)) -> Option<(f32, f32)> {
        let (x_norm, y_norm) = self.sprite_position()?;
        let (x, y, w, h) = dest;
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some((
            x + f32::from(x_norm) / f32::from(u16::MAX) * w,
            y + f32::from(y_norm) / f32::from(u16::MAX) * h,
        ))
    }

    /// Draws the synced host cursor sprite onto `renderer` inside `dst` when Captured mouse
    /// (relative) mode is active and the host cursor is visible (e.g. an in-game pause/inventory
    /// menu while SDL hides the OS cursor). `picture` is the streamed picture's size; the sprite
    /// is drawn at the picture's displayed scale, like the video, so neither display's DPI
    /// changes its size. On Linux HDR10 PQ video-only frames, `render_state` carries the PQ UI
    /// state so SDL encodes the cursor into the PQ target without dropping it.
    pub fn draw_overlay(
        &mut self,
        renderer: *mut SDL_Renderer,
        dst: &SDL_FRect,
        picture: (i32, i32),
        // The picture is drawn turned half round ("Flip screen").
        flipped: bool,
        render_state: *mut SDL_GPURenderState,
    ) {
        if !self.enabled
            || !self.sprite_shown()
            || renderer.is_null()
            || picture.0 <= 0
            || dst.w <= 0.0
            || !dst.w.is_finite()
        {
            return;
        }
        let Some((wx, wy)) = self.synced_window_point((dst.x, dst.y, dst.w, dst.h)) else {
            return;
        };
        let factor = dst.w / picture.0 as f32;
        let sprite = match self.overlay_current {
            Some(id) => self
                .overlay_cache
                .iter_mut()
                .find(|(key, _)| *key == id)
                .map(|(_, s)| s),
            None => None,
        };
        let sprite = match sprite {
            Some(s) => s,
            None => self.default_sprite.get_or_insert_with(default_arrow_sprite),
        };
        // SAFETY: `renderer` is live on the main rendering thread.
        unsafe {
            let tex = sprite.ensure_texture(renderer);
            if self.overlay_only && !std::mem::replace(&mut self.draw_logged, true) {
                eprintln!(
                    "nightjar: cursor overlay: {}, {}",
                    if tex.is_null() {
                        "no texture for it"
                    } else {
                        "first drawn"
                    },
                    if self.local_position.is_some() {
                        "at this device's pointer"
                    } else {
                        "at the PC's position"
                    }
                );
            }
            if tex.is_null() {
                return;
            }
            let mut rect = sprite.draw_rect(wx, wy, factor);
            if flipped {
                rect = half_turned(rect, (wx, wy), dst);
            }
            if !render_state.is_null() {
                SDL_SetGPURenderState(renderer, render_state);
            }
            if flipped {
                SDL_RenderTextureRotated(
                    renderer,
                    tex,
                    std::ptr::null(),
                    &rect,
                    180.0,
                    std::ptr::null(),
                    SDL_FLIP_NONE,
                );
            } else {
                SDL_RenderTexture(renderer, tex, std::ptr::null(), &rect);
            }
            if !render_state.is_null() {
                SDL_SetGPURenderState(renderer, std::ptr::null_mut());
            }
        }
    }

    pub fn clear(&mut self) {
        self.hide_at = None;
        // SDL's arrow shows again below, whatever automatic mode had hidden.
        self.automatic = false;
        self.auto_sprite = false;
        let was_overlay = self.overlay_mode;
        self.overlay_mode = false;
        if !was_overlay {
            self.default_cursor();
        }
        for (_, mut cursor) in self.cache.drain(..) {
            cursor.destroy();
        }
        for (_, mut sprite) in self.overlay_cache.drain(..) {
            sprite.destroy();
        }
        if let Some(mut sprite) = self.default_sprite.take() {
            sprite.destroy();
        }
        self.overlay_current = None;
        self.os_current = None;
        self.picture_scale = None;
        self.overlay_hidden = false;
        self.failed.clear();
        self.enabled = false;
        self.want_position = false;
        self.host_position = None;
        self.local_position = None;
        self.draw_logged = false;
    }
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.clear();
    }
}

/// `source` at `w` by `h`. The colours are premultiplied by their alpha for the filter, so the
/// colour of fully transparent pixels (black, mostly) does not bleed into the edges and darken
/// them; SDL takes straight alpha again. Moonlight V+'s scaling of host cursors.
fn scale(source: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if source.dimensions() == (w, h) {
        return source.clone();
    }
    let premultiplied = image::Rgba32FImage::from_fn(source.width(), source.height(), |x, y| {
        let [r, g, b, a] = source.get_pixel(x, y).0.map(|c| f32::from(c) / 255.0);
        Rgba([r * a, g * a, b * a, a])
    });
    let scaled =
        image::imageops::resize(&premultiplied, w, h, image::imageops::FilterType::Triangle);
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    RgbaImage::from_fn(w, h, |x, y| {
        let [r, g, b, a] = scaled.get_pixel(x, y).0;
        if a <= 0.0 {
            return Rgba([0, 0, 0, 0]);
        }
        Rgba([byte(r / a), byte(g / a), byte(b / a), byte(a)])
    })
}

/// Where `sprite`, drawn with its hotspot at `point`, lies once the picture in `dst` is turned
/// half round; drawn turned in there, the hotspot stays on the same spot of the picture.
fn half_turned(sprite: SDL_FRect, point: (f32, f32), dst: &SDL_FRect) -> SDL_FRect {
    let turned = (2.0 * dst.x + dst.w - point.0, 2.0 * dst.y + dst.h - point.1);
    SDL_FRect {
        x: turned.0 - (sprite.x + sprite.w - point.0),
        y: turned.1 - (sprite.y + sprite.h - point.1),
        ..sprite
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_picture_turns_the_cursor_with_it() {
        let dst = SDL_FRect {
            x: 100.0,
            y: 50.0,
            w: 1000.0,
            h: 500.0,
        };
        // Hotspot 2,3 inside a 20 by 30 sprite, at 20 % across and 30 % down.
        let sprite = SDL_FRect {
            x: 298.0,
            y: 197.0,
            w: 20.0,
            h: 30.0,
        };
        let turned = half_turned(sprite, (300.0, 200.0), &dst);
        // The hotspot, now 2,3 from the far corner, is at 80 % across and 70 % down.
        assert_eq!(
            (turned.x + turned.w - 2.0, turned.y + turned.h - 3.0),
            (900.0, 400.0)
        );
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Op {
        Create {
            w: u32,
            h: u32,
            x: u32,
            y: u32,
            ptr: usize,
        },
        Set(usize),
        Destroy(usize),
        Default,
        Show(bool),
    }

    struct MockOsOps {
        next_ptr: usize,
        fail: bool,
        log: Vec<Op>,
    }

    impl MockOsOps {
        fn new() -> Self {
            Self {
                next_ptr: 0x1000,
                fail: false,
                log: Vec::new(),
            }
        }
    }

    impl OsOps for MockOsOps {
        fn create_cursor(
            &mut self,
            _pixels: &mut [u8],
            w: u32,
            h: u32,
            x: u32,
            y: u32,
            _hidpi: Option<(&[u8], u32, u32)>,
        ) -> Result<*mut SDL_Cursor, String> {
            if self.fail {
                self.log.push(Op::Create { w, h, x, y, ptr: 0 });
                return Err("mock create failed".into());
            }
            let ptr = self.next_ptr;
            self.next_ptr += 0x10;
            self.log.push(Op::Create { w, h, x, y, ptr });
            Ok(ptr as *mut SDL_Cursor)
        }

        fn set_cursor(&mut self, cursor: *mut SDL_Cursor) {
            self.log.push(Op::Set(cursor as usize));
        }

        fn destroy_cursor(&mut self, cursor: *mut SDL_Cursor) {
            self.log.push(Op::Destroy(cursor as usize));
        }

        fn set_default(&mut self) {
            self.log.push(Op::Default);
        }

        fn show_cursor(&mut self, show: bool) {
            self.log.push(Op::Show(show));
        }
    }

    fn clear_mock_cursors(cursor: &mut Cursor) {
        for (_, sprite) in &mut cursor.cache {
            sprite.cursor = std::ptr::null_mut();
        }
        cursor.os_current = None;
        cursor.enabled = false;
    }

    #[test]
    fn a_shrunk_host_cursor_is_drawn_at_its_original_extent() {
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        cursor.overlay_mode = true;
        let rgba = [0u8, 0, 0, 255].repeat(127 * 127);
        cursor
            .apply(CursorShape::Image {
                id: 1,
                width: 127,
                height: 127,
                hotspot_x: 50,
                hotspot_y: 40,
                scale_percent: 198,
                original_width: 256,
                original_height: 256,
                rgba,
            })
            .unwrap();
        let sprite = &cursor.overlay_cache[0].1;
        // Compact texture pixels are stored without eager 4 MB upscaling; logical_size holds the
        // host's original extent for GPU scaling.
        assert_eq!((sprite.width, sprite.height), (127, 127));
        assert_eq!(sprite.logical_size, (256, 256));
        assert_eq!(sprite.rgba.len(), 127 * 127 * 4);
        assert_eq!(sprite.hotspot, (101.0, 81.0));
        // Half the picture's size: the original 256 px, not the 127 the host shrank it to.
        let rect = sprite.draw_rect(0.0, 0.0, 0.5);
        assert_eq!((rect.w, rect.h), (128.0, 128.0));
    }

    #[test]
    fn asymmetric_shrunk_cursor_keeps_compact_pixels_and_clamps_hotspot() {
        // 127x1 shrunk from 1024x1: hotspot_x scales to 1016 (<= 1023), hotspot_y stays 0.
        let (lw, lh, hx, hy) = logical_geometry(127, 1, 126, 0, 1024, 1);
        assert_eq!((lw, lh, hx, hy), (1024, 1, 1016, 0));
        // Hotspot at the very edge clamps to original - 1 even if rounding reaches original.
        let (lw, lh, hx, hy) = logical_geometry(2, 1, 2, 0, 1024, 1);
        assert_eq!((lw, lh, hx, hy), (1024, 1, 1023, 0));

        // Verify OverlaySprite stores compact 127x1 pixels (508 B, not 1024*1*4) and draws at 1024x1.
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        cursor.overlay_mode = true;
        cursor
            .apply(CursorShape::Image {
                id: 1,
                width: 127,
                height: 1,
                hotspot_x: 126,
                hotspot_y: 0,
                scale_percent: 100,
                original_width: 1024,
                original_height: 1,
                rgba: [255, 255, 255, 255].repeat(127),
            })
            .unwrap();
        let sprite = &cursor.overlay_cache[0].1;
        assert_eq!((sprite.width, sprite.height), (127, 1));
        assert_eq!(sprite.rgba.len(), 127 * 4);
        assert_eq!(sprite.logical_size, (1024, 1));
        assert_eq!(sprite.hotspot, (1016.0, 0.0));
        let rect = sprite.draw_rect(1016.0, 10.0, 1.0);
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, 10.0, 1024.0, 1.0));
    }

    #[test]
    fn set_picture_sets_new_active_cursor_before_destroying_old_and_skips_unchanged() {
        let mut ops = MockOsOps::new();
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        let old_ptr = 0x0800 as *mut SDL_Cursor;
        cursor.cache.push_back((
            1,
            OsSprite {
                logical_size: (64, 64),
                hotspot: (4, 8),
                source: RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255])),
                cursor: old_ptr,
                made: (64, 64, 4, 8),
                failed_target: None,
            },
        ));
        // Second entry to verify cache order is not churned when size is unchanged.
        cursor.cache.push_back((
            2,
            OsSprite {
                logical_size: (32, 32),
                hotspot: (0, 0),
                source: RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 255])),
                cursor: std::ptr::null_mut(),
                made: (32, 32, 0, 0),
                failed_target: None,
            },
        ));
        cursor.os_current = Some(1);

        // Same scale as `made`: no remake and no cache reordering.
        let same = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1080.0,
        };
        cursor.set_picture_with(&same, (1920, 1080), 1.0, &mut ops);
        assert!(ops.log.is_empty(), "unchanged target size must not remake");
        assert_eq!(
            cursor.cache[0].0, 1,
            "unchanged target size must not churn cache order"
        );

        // Half scale: creates new cursor, sets it active BEFORE destroying old_ptr.
        let half = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 960.0,
            h: 540.0,
        };
        cursor.set_picture_with(&half, (1920, 1080), 1.0, &mut ops);
        assert_eq!(
            ops.log,
            vec![
                Op::Create {
                    w: 32,
                    h: 32,
                    x: 2,
                    y: 4,
                    ptr: 0x1000
                },
                Op::Set(0x1000),
                Op::Destroy(0x0800),
            ]
        );
        assert_eq!(cursor.cache[0].1.cursor as usize, 0x1000);
        assert_eq!(cursor.cache[0].1.made, (32, 32, 2, 4));
        clear_mock_cursors(&mut cursor);
    }

    #[test]
    fn set_picture_failure_does_not_retry_until_target_size_changes() {
        let mut ops = MockOsOps::new();
        ops.fail = true;
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        let old_ptr = 0x0800 as *mut SDL_Cursor;
        cursor.cache.push_back((
            1,
            OsSprite {
                logical_size: (64, 64),
                hotspot: (4, 8),
                source: RgbaImage::from_pixel(64, 64, Rgba([255, 255, 255, 255])),
                cursor: old_ptr,
                made: (64, 64, 4, 8),
                failed_target: None,
            },
        ));
        cursor.os_current = Some(1);

        let half = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 960.0,
            h: 540.0,
        };
        cursor.set_picture_with(&half, (1920, 1080), 1.0, &mut ops);
        assert_eq!(ops.log.len(), 1, "first failure attempts once");
        assert_eq!(
            cursor.cache[0].1.cursor, old_ptr,
            "old cursor stays intact on failure"
        );
        assert_eq!(cursor.cache[0].1.failed_target, Some((32, 32, 2, 4)));

        // Repeated frames at the same target size must NOT retry.
        cursor.set_picture_with(&half, (1920, 1080), 1.0, &mut ops);
        cursor.set_picture_with(&half, (1920, 1080), 1.0, &mut ops);
        assert_eq!(
            ops.log.len(),
            1,
            "same failed target size must not retry per frame"
        );

        // Resizing to a different target size retries and succeeds when SDL recovers.
        ops.fail = false;
        let quarter = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 480.0,
            h: 270.0,
        };
        cursor.set_picture_with(&quarter, (1920, 1080), 1.0, &mut ops);
        assert_eq!(
            ops.log[1..],
            [
                Op::Create {
                    w: 16,
                    h: 16,
                    x: 1,
                    y: 2,
                    ptr: 0x1000
                },
                Op::Set(0x1000),
                Op::Destroy(0x0800),
            ]
        );
        assert_eq!(cursor.cache[0].1.failed_target, None);
        clear_mock_cursors(&mut cursor);
    }

    #[test]
    fn cursor_size_follows_the_picture_and_keeps_hotspot_inside() {
        // Issue 232: a 96 px pointer from a 3456-wide, 300%-scale virtual display shown in a
        // 1728-point-wide window is 48 points, not 96 * 100 / 300 = 32 or 32 * 2 = 64.
        assert_eq!(geometry(96, 96, 12, 3, 0.5), (48, 48, 6, 2));
        // The full-resolution image at 1:1 stays its own size, including the new 127 px edge.
        assert_eq!(geometry(96, 96, 95, 95, 1.0), (96, 96, 95, 95));
        assert_eq!(geometry(127, 64, 126, 63, 1.0), (127, 64, 126, 63));
        // A tiny scale still makes a cursor and keeps its hotspot inside it.
        assert_eq!(geometry(1, 1, 0, 0, 4.0), (4, 4, 0, 0));
        assert_eq!(geometry(96, 96, 0, 0, 0.01), (1, 1, 0, 0));
        assert_eq!(geometry(2, 2, 1, 1, 0.4), (1, 1, 0, 0));
    }

    #[test]
    fn the_picture_sets_the_os_cursor_scale() {
        let mut cursor = Cursor::default();
        let dst = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 3456.0,
            h: 2234.0,
        };
        // macOS and Wayland cursors are surfaces in logical points; elsewhere they are physical pixels.
        let in_points = os_cursor_in_points();
        let expected = |width: f32| {
            if in_points {
                width / 2.0 / 3456.0
            } else {
                width / 3456.0
            }
        };
        cursor.set_picture(&dst, (3456, 2234), 2.0);
        assert_eq!(cursor.picture_scale, Some(expected(3456.0)));
        // A window half the picture's size at the same display scale is half as large again.
        let windowed = SDL_FRect { w: 1728.0, ..dst };
        cursor.set_picture(&windowed, (3456, 2234), 2.0);
        assert_eq!(cursor.picture_scale, Some(expected(1728.0)));
        // No picture: the last scale stays.
        cursor.set_picture(&dst, (0, 0), 2.0);
        assert_eq!(cursor.picture_scale, Some(expected(1728.0)));
        // Logical-point backends (macOS, Linux Wayland HiDPI) divide by pixel density so fractional
        // or integer Wayland scales (e.g. 2.65x on 4K) do not double-scale the host cursor.
        assert!((os_cursor_scale_for(3840.0, 3840, 2.65, true) - (1.0 / 2.65)).abs() < 1e-6);
        assert_eq!(os_cursor_scale_for(3840.0, 3840, 2.65, false), 1.0);
    }

    #[test]
    fn the_fallback_arrow_keeps_a_minimum_scale_of_one() {
        let arrow = default_arrow_sprite();
        // A 4K stream in a 1080p window (factor 0.5) must not shrink the 12x18 fallback arrow to 6x9.
        let at_half = arrow.draw_rect(100.0, 200.0, 0.5);
        assert_eq!(
            (at_half.x, at_half.y, at_half.w, at_half.h),
            (100.0, 200.0, 12.0, 18.0)
        );
        // Above 1.0, the fallback arrow scales up with the picture.
        let at_double = arrow.draw_rect(100.0, 200.0, 2.0);
        assert_eq!(
            (at_double.x, at_double.y, at_double.w, at_double.h),
            (100.0, 200.0, 24.0, 36.0)
        );
        // A host-sent image still scales down with the picture.
        let image = OverlaySprite::new(12, 18, (12, 18), (0.0, 0.0), vec![0; 12 * 18 * 4]);
        let rect = image.draw_rect(100.0, 200.0, 0.5);
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (100.0, 200.0, 6.0, 9.0));
    }

    #[test]
    fn scaling_keeps_the_edges_of_a_cursor_their_colour() {
        // A white cursor on fully transparent black, halved: the edge pixels mix the two.
        let source = RgbaImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                Rgba([255, 255, 255, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        let scaled = scale(&source, 4, 4);
        for pixel in scaled.pixels() {
            if pixel[3] > 0 {
                assert_eq!(&pixel.0[..3], &[255, 255, 255], "{pixel:?}");
            }
        }
        let edge = scaled.get_pixel(2, 1);
        assert!(edge[3] > 0 && edge[3] < 255, "{edge:?}");
        // A cursor at its size stays as it came.
        let same = RgbaImage::from_fn(3, 2, |x, y| Rgba([x as u8, y as u8, 9, 100]));
        assert_eq!(scale(&same, 3, 2), same);
    }

    #[test]
    fn a_hide_waits_and_a_second_hide_does_not_put_it_off() {
        let now = Instant::now();
        assert_eq!(hide_due(None, true, now), Some(now + HIDE_DELAY));
        let pending = Some(now + HIDE_DELAY);
        assert_eq!(hide_due(pending, true, now + HIDE_DELAY / 2), pending);
        // Already hidden: nothing to wait for.
        assert_eq!(hide_due(None, false, now), None);
    }

    #[test]
    fn a_show_before_the_hide_is_due_keeps_the_cursor() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        let now = Instant::now();
        cursor.hide_at = Some(now + HIDE_DELAY);
        assert_eq!(cursor.hide_in(now), Some(HIDE_DELAY));
        assert_eq!(cursor.hide_in(now + HIDE_DELAY * 2), Some(Duration::ZERO));
        cursor.tick(now);
        assert!(cursor.hide_at.is_some(), "not yet due");
        // The PC's own arrow (or any shape) cancels the hide.
        cursor.apply(CursorShape::Default).unwrap();
        assert_eq!(cursor.hide_in(now), None);
        cursor.hide_at = Some(now);
        cursor.tick(now);
        assert_eq!(cursor.hide_at, None);
        cursor.hide_at = Some(now + HIDE_DELAY);
        cursor.clear();
        assert_eq!(cursor.hide_in(now), None);
    }

    #[test]
    fn host_position_maps_onto_video_rect_when_visible_and_opted_in() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        let mut cursor = Cursor::default();
        let pos = CursorPosition {
            visible: true,
            x_norm: 32768,
            y_norm: 65535,
            seq: 1,
        };
        // Ignored until enabled with want_position.
        cursor.apply_position(pos);
        assert_eq!(cursor.host_position, None);
        cursor.enabled = true;
        cursor.want_position = true;
        cursor.apply_position(pos);
        let (x, y) = cursor
            .synced_window_point((100.0, 50.0, 1000.0, 500.0))
            .unwrap();
        assert!((x - 600.0).abs() < 0.05, "x={x}");
        assert!((y - 550.0).abs() < 0.05, "y={y}");
        cursor.apply_position(CursorPosition {
            visible: false,
            ..pos
        });
        assert_eq!(
            cursor.synced_window_point((100.0, 50.0, 1000.0, 500.0)),
            None
        );
        cursor.clear();
        assert!(!cursor.want_position);
        assert_eq!(cursor.host_position, None);
    }

    #[test]
    fn overlay_mode_caches_sprites_debounces_hide_and_signals_redraws() {
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        cursor.overlay_mode = true;
        cursor.want_position = true;
        assert!(!cursor.draws_overlay(), "no host position yet");
        let rgba = [200u8, 100, 50, 128].repeat(4 * 4);
        assert!(
            cursor
                .apply(CursorShape::Image {
                    id: 7,
                    width: 4,
                    height: 4,
                    hotspot_x: 1,
                    hotspot_y: 2,
                    scale_percent: 200,
                    original_width: 0,
                    original_height: 0,
                    rgba,
                })
                .unwrap()
        );
        assert_eq!(cursor.overlay_current, Some(7));
        assert_eq!(cursor.overlay_cache.len(), 1);
        let sprite = &cursor.overlay_cache[0].1;
        // The full-resolution image is kept; the picture's scale is applied when it is drawn.
        assert_eq!((sprite.width, sprite.height), (4, 4));
        // Uploaded RGBA is premultiplied for `SDL_BLENDMODE_BLEND_PREMULTIPLIED` and `ui_pq`.
        assert_eq!(&sprite.rgba[..4], &[100, 50, 25, 128]);
        let r1 = sprite.draw_rect(100.0, 200.0, 0.5);
        assert_eq!((r1.x, r1.y, r1.w, r1.h), (99.5, 199.0, 2.0, 2.0));
        let r2 = sprite.draw_rect(100.0, 200.0, 1.0);
        assert_eq!((r2.x, r2.y, r2.w, r2.h), (99.0, 198.0, 4.0, 4.0));
        assert!(!cursor.overlay_hidden);

        let pos = CursorPosition {
            visible: true,
            x_norm: 16384,
            y_norm: 32768,
            seq: 1,
        };
        assert!(cursor.apply_position(pos));
        assert!(cursor.draws_overlay());
        // Duplicate position does not force a redraw.
        assert!(!cursor.apply_position(CursorPosition { seq: 2, ..pos }));

        // Hide debounces via hide_at, then hides on tick and signals a redraw.
        assert!(!cursor.apply(CursorShape::Hide).unwrap());
        assert!(!cursor.overlay_hidden);
        assert!(cursor.hide_at.is_some());
        let due = cursor.hide_at.unwrap();
        assert!(cursor.tick(due));
        assert!(cursor.overlay_hidden);
        assert!(!cursor.draws_overlay());

        // `default_cursor` (e.g. on `CursorShapeRejected`) resets overlay sprite, hidden flag, and pending hide.
        cursor.hide_at = Some(Instant::now() + HIDE_DELAY);
        assert!(cursor.default_cursor());
        assert_eq!(cursor.overlay_current, None);
        assert!(!cursor.overlay_hidden);
        assert_eq!(cursor.hide_at, None);
        assert!(cursor.draws_overlay());

        // Show cached id brings it back immediately.
        assert!(cursor.apply(CursorShape::Show { id: 7 }).unwrap());
        assert!(!cursor.overlay_hidden);
        cursor.clear();
        assert!(!cursor.overlay_mode);
        assert!(cursor.overlay_cache.is_empty());
        assert!(!cursor.draws_overlay());
    }

    /// Automatic mode keeps each image for both cursors, takes no visibility from a hide (and
    /// waits out no `HIDE_DELAY`), and shows the OS cursor or the sprite as the PC's state says.
    #[test]
    fn automatic_mode_keeps_both_images_and_shows_what_the_state_says() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        let mut ops = MockOsOps::new();
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        cursor.want_position = true;
        cursor.automatic = true;
        let image = |id| CursorShape::Image {
            id,
            width: 4,
            height: 4,
            hotspot_x: 1,
            hotspot_y: 1,
            scale_percent: 100,
            original_width: 0,
            original_height: 0,
            rgba: [255u8, 255, 255, 255].repeat(16),
        };
        assert_eq!(
            cursor.apply_automatic(image(3), &mut ops),
            Ok(false),
            "no sprite drawn yet"
        );
        assert_eq!(
            ops.log,
            vec![
                Op::Create {
                    w: 4,
                    h: 4,
                    x: 1,
                    y: 1,
                    ptr: 0x1000
                },
                Op::Set(0x1000)
            ]
        );
        assert_eq!(
            (cursor.os_current, cursor.overlay_current),
            (Some(3), Some(3))
        );
        assert_eq!((cursor.cache.len(), cursor.overlay_cache.len()), (1, 1));
        // A hide changes nothing and waits for nothing.
        assert_eq!(
            cursor.apply_automatic(CursorShape::Hide, &mut ops),
            Ok(false)
        );
        assert_eq!(cursor.hide_in(Instant::now()), None);
        // Absolute input with a visible cursor: the OS cursor shows the PC's shape.
        ops.log.clear();
        assert!(!cursor.show_automatic_with(true, false, &mut ops));
        assert_eq!(ops.log, vec![Op::Set(0x1000), Op::Show(true)]);
        // Relative input with a visible cursor: the sprite draws at the state's position.
        let state = CursorState {
            visible: true,
            composited: false,
            x_norm: 100,
            y_norm: 200,
            clip: None,
            seq: 1,
        };
        assert!(!cursor.apply_state(&state), "the sprite is not on yet");
        ops.log.clear();
        assert!(
            cursor.show_automatic_with(false, true, &mut ops),
            "the sprite appears"
        );
        assert_eq!(ops.log, vec![Op::Show(false)]);
        assert!(cursor.draws_overlay());
        assert!(
            cursor.apply_state(&CursorState {
                x_norm: 101,
                seq: 2,
                ..state
            }),
            "a drawn sprite moved"
        );
        // A cursor in the video is not drawn again.
        assert!(cursor.apply_state(&CursorState {
            composited: true,
            seq: 3,
            ..state
        }));
        assert!(!cursor.draws_overlay());
        // A known image sets both cursors; an unknown one leaves SDL's arrow.
        ops.log.clear();
        assert_eq!(
            cursor.apply_automatic(CursorShape::Show { id: 3 }, &mut ops),
            Ok(true)
        );
        assert_eq!(ops.log, vec![Op::Set(0x1000)]);
        assert!(
            cursor
                .apply_automatic(CursorShape::Show { id: 9 }, &mut ops)
                .is_err()
        );
        assert_eq!((cursor.os_current, cursor.overlay_current), (None, None));
        assert_eq!(ops.log.last(), Some(&Op::Default));
        clear_mock_cursors(&mut cursor);
        cursor.clear();
        assert!(!cursor.automatic && !cursor.draws_overlay());
    }

    fn overlay_only_cursor() -> Cursor {
        let mut cursor = Cursor::default();
        cursor.enabled = true;
        cursor.want_position = true;
        cursor.overlay_only = true;
        cursor
    }

    fn small_image(id: u32) -> CursorShape {
        CursorShape::Image {
            id,
            width: 4,
            height: 4,
            hotspot_x: 1,
            hotspot_y: 1,
            scale_percent: 100,
            original_width: 0,
            original_height: 0,
            rgba: [255u8, 255, 255, 255].repeat(16),
        }
    }

    #[test]
    fn the_remotes_keys_hide_the_sprite_in_every_mouse_mode() {
        for automatic in [true, false] {
            let mut cursor = overlay_only_cursor();
            cursor.automatic = automatic;
            cursor.auto_sprite = automatic;
            cursor.overlay_mode = !automatic;
            cursor.apply_position(CursorPosition {
                visible: true,
                x_norm: 1,
                y_norm: 1,
                seq: 1,
            });
            assert!(cursor.draws_overlay(), "automatic: {automatic}");
            assert!(cursor.remote_hides(true), "a redraw");
            assert!(!cursor.draws_overlay());
            assert!(!cursor.remote_hides(true));
            assert!(cursor.remote_hides(false));
            assert!(cursor.draws_overlay());
        }
    }

    /// Apple TV: absolute input used to turn on an OS cursor that UIKit never shows.
    #[test]
    fn without_a_system_pointer_automatic_mode_draws_the_sprite_in_absolute_input() {
        let mut ops = MockOsOps::new();
        // Making an OS cursor would fail: nothing may depend on one.
        ops.fail = true;
        let mut cursor = overlay_only_cursor();
        cursor.automatic = true;
        assert_eq!(cursor.apply_automatic(small_image(3), &mut ops), Ok(false));
        assert_eq!(cursor.overlay_current, Some(3));
        // Absolute input, before the PC's first position: nothing until a pointer is known.
        assert!(cursor.show_automatic_with(true, false, &mut ops));
        assert!(!cursor.draws_overlay());
        assert!(cursor.follow_local(Some((10, 20))), "the pointer appears");
        assert!(
            cursor.follow_local(None),
            "clear the last sprite before host sync"
        );
        assert!(cursor.follow_local(Some((10, 20))));
        let state = CursorState {
            visible: true,
            composited: false,
            x_norm: 100,
            y_norm: 200,
            clip: None,
            seq: 1,
        };
        assert!(cursor.apply_state(&state));
        assert_eq!(cursor.sprite_position(), Some((10, 20)));
        // The PC's echo of this device's moves draws nothing anew.
        assert!(!cursor.apply_state(&CursorState {
            x_norm: 101,
            ..state
        }));
        assert!(cursor.follow_local(Some((11, 20))), "motion redraws");
        assert!(!cursor.follow_local(Some((11, 20))));
        // Without a pointer of its own the PC's position serves.
        assert!(cursor.follow_local(None));
        assert_eq!(cursor.sprite_position(), Some((101, 200)));
        cursor.follow_local(Some((11, 20)));
        // A hidden cursor, and one in the video, are not drawn, wherever the pointer is.
        for gone in [
            CursorState {
                visible: false,
                ..state
            },
            CursorState {
                composited: true,
                ..state
            },
        ] {
            assert!(cursor.apply_state(&gone));
            assert!(!cursor.draws_overlay());
            assert!(!cursor.follow_local(Some((12, 20))));
            assert!(cursor.apply_state(&state));
            assert!(cursor.draws_overlay());
            cursor.follow_local(Some((11, 20)));
        }
        // Relative input keeps the sprite, now at the PC's position.
        assert!(!cursor.show_automatic_with(false, true, &mut ops));
        // A known shape is found without an OS cursor; hide and default behave as elsewhere.
        for shape in [
            CursorShape::Show { id: 3 },
            CursorShape::Hide,
            CursorShape::Default,
        ] {
            assert!(cursor.apply_automatic(shape, &mut ops).is_ok());
            assert_eq!(cursor.hide_in(Instant::now()), None);
        }
        assert_eq!(cursor.overlay_current, None);
        assert!(
            cursor
                .apply_automatic(CursorShape::Show { id: 9 }, &mut ops)
                .is_err()
        );
        assert!(cursor.show_automatic_with(false, false, &mut ops));
        assert!(!cursor.draws_overlay());
        assert!(ops.log.is_empty(), "no OS cursor call: {:?}", ops.log);
        cursor.clear();
        assert!(cursor.overlay_only && cursor.sprite_position().is_none());
    }

    #[test]
    fn without_a_system_pointer_the_desktop_pointer_sprite_keeps_the_hide_delay() {
        let mut cursor = overlay_only_cursor();
        cursor.overlay_mode = true;
        assert_eq!(cursor.apply(small_image(3)), Ok(true));
        let pos = CursorPosition {
            visible: true,
            x_norm: 100,
            y_norm: 200,
            seq: 1,
        };
        assert!(cursor.apply_position(pos));
        assert!(!cursor.follow_local(Some((10, 20))));
        assert!(cursor.apply_position(CursorPosition { x_norm: 9, ..pos }));
        assert_eq!(cursor.sprite_position(), Some((9, 200)));
        cursor.apply(CursorShape::Hide).unwrap();
        assert!(cursor.draws_overlay());
        assert!(cursor.tick(cursor.hide_at.unwrap()));
        assert!(!cursor.draws_overlay());
        cursor.apply(CursorShape::Show { id: 3 }).unwrap();
        assert!(cursor.draws_overlay());
        assert!(cursor.apply_position(CursorPosition {
            visible: false,
            ..pos
        }));
        assert!(!cursor.draws_overlay());
    }

    #[test]
    fn a_system_pointer_never_moves_the_sprite() {
        let mut cursor = overlay_only_cursor();
        cursor.overlay_only = false;
        cursor.overlay_mode = true;
        assert!(!cursor.follow_local(Some((10, 20))));
        assert!(!cursor.draws_overlay());
    }
}
