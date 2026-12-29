//! SDL3 PQ/scRGB test-pattern renderer for Nightjar Desktop's HDR display calibration screen.
//!
//! Draws unobstructed three-region clip patterns (surround, 10%-area or full-frame outer
//! patch, and centered inner clip target) directly behind the translucent calibration HUD.
//! When an HDR swapchain is active (`sdl::hdr_available`), uploads exact 10-bit ST 2084 PQ
//! codes (`SDL_PIXELFORMAT_ABGR2101010` + `SDL_COLORSPACE_HDR10`) — falling back to 16-bit
//! floating-point linear scRGB (`SDL_PIXELFORMAT_RGBA64_FLOAT` + `SDL_COLORSPACE_SRGB_LINEAR`)
//! if PQ textures are unsupported — and otherwise renders an 8-bit SDR preview.

use nightjar_policy::hdr_calibration::PatternLevels;
use sdl3_sys::everything::*;

/// Packs a grayscale 10-bit PQ code (`0..=1023`) into `SDL_PIXELFORMAT_ABGR2101010` (`A2 B10 G10 R10`).
#[must_use]
pub(crate) const fn pack_pq10_abgr2101010(pq10: u16) -> u32 {
    let v = (pq10 & 0x3FF) as u32;
    (0x3 << 30) | (v << 20) | (v << 10) | v
}

/// Converts a non-negative finite `f32` into IEEE-754 binary16 bits for `SDL_PIXELFORMAT_RGBA64_FLOAT`.
#[must_use]
pub(crate) fn f32_to_f16(value: f32) -> u16 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    let bits = value.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127;
    let frac = bits & 0x007F_FFFF;
    if exp > 15 {
        return 0x7BFF; // max finite f16 (65504.0)
    }
    if exp < -14 {
        let shift = -14 - exp;
        if shift > 10 {
            return 0;
        }
        let mant = (0x0080_0000 | frac) >> (shift + 13);
        return mant as u16;
    }
    let h_exp = ((exp + 15) as u16) << 10;
    let h_frac = ((frac + 0x0000_1000) >> 13) as u16;
    h_exp.wrapping_add(h_frac)
}

/// Pixel-space geometry for the outer comparison patch and inner clip target.
#[derive(Clone, Copy)]
pub(crate) struct PatternRects {
    pub(crate) full: SDL_FRect,
    pub(crate) outer: SDL_FRect,
    pub(crate) inner: SDL_FRect,
}

/// Computes centered pattern rects inside a `(width, height)` render output.
///
/// For steps 1 & 2 (`full_frame == false`), the outer patch has ~10% of viewport area so OLED
/// panels measure true peak brightness without triggering full-screen ABL, positioned slightly
/// above the bottom HUD strip. For step 3 (`full_frame == true`), the outer patch fills the
/// whole output and the inner clip target sits centered inside it.
#[must_use]
pub(crate) fn pattern_rects(width: i32, height: i32, full_frame: bool) -> PatternRects {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    let full = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w,
        h,
    };
    // Shift pattern center slightly above the floating bottom control bar.
    let cx = w * 0.5;
    let cy = h * 0.44;
    if full_frame {
        let inner_side = (w.min(h) * 0.18).clamp(48.0, 260.0);
        let inner = SDL_FRect {
            x: cx - inner_side * 0.5,
            y: cy - inner_side * 0.5,
            w: inner_side,
            h: inner_side,
        };
        PatternRects {
            full,
            outer: full,
            inner,
        }
    } else {
        // 10% area square: side = sqrt(0.10 * w * h), bounded so it clears the HUD cleanly.
        let max_side = (h * 0.54).min(w * 0.65).max(80.0);
        let outer_side = (0.10 * w * h).sqrt().clamp(80.0, max_side);
        let inner_side = (outer_side * 0.44).max(32.0);
        let outer = SDL_FRect {
            x: cx - outer_side * 0.5,
            y: cy - outer_side * 0.5,
            w: outer_side,
            h: outer_side,
        };
        let inner = SDL_FRect {
            x: cx - inner_side * 0.5,
            y: cy - inner_side * 0.5,
            w: inner_side,
            h: inner_side,
        };
        PatternRects { full, outer, inner }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TextureMode {
    Pq10,
    ScRgb16,
}

/// Owns the tiny `3x1` HDR calibration swatch texture on the active SDL3 renderer.
#[derive(Default)]
pub(crate) struct Painter {
    texture: Option<*mut SDL_Texture>,
    mode: Option<TextureMode>,
    renderer: usize,
    white_nits: u32,
}

impl Painter {
    /// Destroys any texture bound to the current renderer (must run before destroying `renderer`).
    pub(crate) fn release(&mut self) {
        if let Some(tex) = self.texture.take() {
            // SAFETY: texture was created by this painter on the live renderer being released.
            unsafe { SDL_DestroyTexture(tex) };
        }
        self.mode = None;
        self.renderer = 0;
        self.white_nits = 0;
    }

    fn ensure_hdr_texture(
        &mut self,
        renderer: *mut SDL_Renderer,
        hdr_white_nits: u32,
    ) -> Option<(*mut SDL_Texture, TextureMode)> {
        let key = renderer as usize;
        let white_nits = hdr_white_nits.clamp(
            nightjar_policy::hdr_white::MIN_NITS,
            nightjar_policy::hdr_white::MAX_NITS,
        );
        if self.renderer != key || self.white_nits != white_nits {
            self.release();
            self.renderer = key;
            self.white_nits = white_nits;
        }
        if let (Some(tex), Some(mode)) = (self.texture, self.mode) {
            return Some((tex, mode));
        }
        let created = create_swatch_texture(renderer, TextureMode::Pq10, white_nits)
            .map(|t| (t, TextureMode::Pq10))
            .or_else(|| {
                create_swatch_texture(renderer, TextureMode::ScRgb16, white_nits)
                    .map(|t| (t, TextureMode::ScRgb16))
            });
        if let Some((tex, mode)) = created {
            self.texture = Some(tex);
            self.mode = Some(mode);
            Some((tex, mode))
        } else {
            None
        }
    }

    /// Paints `pattern` across the full render target, returning whether true HDR output was used.
    pub(crate) fn paint(
        &mut self,
        renderer: *mut SDL_Renderer,
        pattern: &PatternLevels,
        hdr_white_nits: u32,
    ) -> bool {
        let (mut w, mut h) = (0, 0);
        // SAFETY: live renderer with valid out-pointers.
        unsafe { SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h) };
        let rects = pattern_rects(w, h, pattern.full_frame);
        let hdr_live = crate::sdl::hdr_available(renderer);
        if hdr_live && let Some((tex, mode)) = self.ensure_hdr_texture(renderer, hdr_white_nits) {
            upload_swatches(tex, mode, pattern);
            let px = |idx: usize| SDL_FRect {
                x: idx as f32,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            };
            // SAFETY: `tex` is a live `3x1` swatch texture belonging to `renderer`.
            unsafe {
                let s0 = px(0);
                let s1 = px(1);
                let s2 = px(2);
                SDL_RenderTexture(renderer, tex, &s0, &rects.full);
                if !pattern.full_frame {
                    SDL_RenderTexture(renderer, tex, &s1, &rects.outer);
                }
                SDL_RenderTexture(renderer, tex, &s2, &rects.inner);
            }
            return true;
        }
        // SDR fallback preview when HDR is disabled on this display.
        // SAFETY: live renderer with valid rectangles.
        unsafe {
            let s = pattern.surround.sdr_preview;
            SDL_SetRenderDrawColor(renderer, s, s, s, 255);
            SDL_RenderClear(renderer);
            if !pattern.full_frame {
                let o = pattern.outer_patch.sdr_preview;
                SDL_SetRenderDrawColor(renderer, o, o, o, 255);
                SDL_RenderFillRect(renderer, &rects.outer);
            }
            let i = pattern.inner_target.sdr_preview;
            SDL_SetRenderDrawColor(renderer, i, i, i, 255);
            SDL_RenderFillRect(renderer, &rects.inner);
        }
        false
    }
}

/// The pattern's SDR white (nits) and the headroom it claims. A headroom above the screen's makes
/// SDL's Metal renderer tone map the pattern: both levels then land below the screen's limit and the
/// inner square never disappears. iPhone Duo claims none, so the screen itself clips the pattern,
/// and takes the stream's SDR white, so the step ends at the brightest level a stream can show.
/// Apple TV claims none either: the TV maps the PQ it is sent.
fn pattern_reference(pass_through: bool, hdr_white_nits: u32) -> (f32, f32) {
    if pass_through {
        let white = hdr_white_nits.clamp(
            nightjar_policy::hdr_white::MIN_NITS,
            nightjar_policy::hdr_white::MAX_NITS,
        ) as f32;
        (white, 1.0)
    } else {
        (80.0, 125.0)
    }
}

fn create_swatch_texture(
    renderer: *mut SDL_Renderer,
    mode: TextureMode,
    hdr_white_nits: u32,
) -> Option<*mut SDL_Texture> {
    let (format, space) = match mode {
        TextureMode::Pq10 => (SDL_PIXELFORMAT_ABGR2101010, SDL_COLORSPACE_HDR10),
        TextureMode::ScRgb16 => (SDL_PIXELFORMAT_RGBA64_FLOAT, SDL_COLORSPACE_SRGB_LINEAR),
    };
    // SAFETY: SDL3 property/texture lifecycle on a live renderer.
    unsafe {
        let props = SDL_CreateProperties();
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER,
            i64::from(format.0),
        );
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
            i64::from(SDL_TEXTUREACCESS_STATIC.0),
        );
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER, 3);
        SDL_SetNumberProperty(props, SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER, 1);
        SDL_SetNumberProperty(
            props,
            SDL_PROP_TEXTURE_CREATE_COLORSPACE_NUMBER,
            i64::from(space.0),
        );
        if mode == TextureMode::Pq10 {
            let (white, headroom) = pattern_reference(
                crate::ios_bridge::known_foldable() || cfg!(target_os = "tvos"),
                hdr_white_nits,
            );
            SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT, white);
            SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT, headroom);
        }
        let tex = SDL_CreateTextureWithProperties(renderer, props);
        SDL_DestroyProperties(props);
        if tex.is_null() {
            return None;
        }
        SDL_SetTextureBlendMode(tex, SDL_BLENDMODE_NONE);
        SDL_SetTextureScaleMode(tex, SDL_SCALEMODE_NEAREST);
        Some(tex)
    }
}

fn upload_swatches(texture: *mut SDL_Texture, mode: TextureMode, pattern: &PatternLevels) {
    let samples = [pattern.surround, pattern.outer_patch, pattern.inner_target];
    // SAFETY: pixel buffers match the exact format and 3x1 dimensions of `texture`.
    unsafe {
        match mode {
            TextureMode::Pq10 => {
                let pixels: [u32; 3] = samples.map(|s| pack_pq10_abgr2101010(s.pq10));
                SDL_UpdateTexture(texture, std::ptr::null(), pixels.as_ptr().cast(), 3 * 4);
            }
            TextureMode::ScRgb16 => {
                let one = f32_to_f16(1.0);
                let mut pixels = [0u16; 12];
                for (idx, sample) in samples.iter().enumerate() {
                    let h = f32_to_f16(sample.scrgb);
                    let base = idx * 4;
                    pixels[base] = h;
                    pixels[base + 1] = h;
                    pixels[base + 2] = h;
                    pixels[base + 3] = one;
                }
                SDL_UpdateTexture(texture, std::ptr::null(), pixels.as_ptr().cast(), 3 * 8);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pq10_and_f16_pack_exact_hdr_values() {
        assert_eq!(pack_pq10_abgr2101010(0), 0xC000_0000);
        assert_eq!(pack_pq10_abgr2101010(1023), 0xFFFF_FFFF);
        assert_eq!(
            pack_pq10_abgr2101010(512),
            0xC000_0000 | (512 << 20) | (512 << 10) | 512
        );

        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(1.0), 0x3C00); // 80 nits
        assert_eq!(f32_to_f16(12.5), 0x4A40); // 1000 nits
        assert_eq!(f32_to_f16(50.0), 0x5240); // 4000 nits
        assert_eq!(f32_to_f16(-1.0), 0x0000);
    }

    #[test]
    fn duo_and_apple_tv_show_the_hdr_pattern_without_sdl_tone_mapping() {
        assert_eq!(
            pattern_reference(false, nightjar_policy::hdr_white::DEFAULT_NITS),
            (80.0, 125.0),
            "the author's, on every other device"
        );
        let (white, headroom) = pattern_reference(true, nightjar_policy::hdr_white::DEFAULT_NITS);
        assert!(
            headroom <= 1.0,
            "no screen has less, so SDL leaves the pattern as it is"
        );
        assert_eq!(white, 203.0, "the default white a PQ stream is drawn with");
        assert_eq!(
            pattern_reference(true, 110),
            (110.0, 1.0),
            "custom HDR white level matches the stream's SDR white"
        );
        assert_eq!(pattern_reference(true, 0), (80.0, 1.0));
        assert_eq!(pattern_reference(true, 999), (300.0, 1.0));
    }

    #[test]
    fn pattern_rects_size_10_percent_window_and_full_frame_cleanly() {
        let win = pattern_rects(1920, 1080, false);
        let area_ratio = (win.outer.w * win.outer.h) / (1920.0 * 1080.0);
        assert!((area_ratio - 0.10).abs() < 0.01, "area_ratio={area_ratio}");
        assert!(win.inner.w < win.outer.w && win.inner.w > 30.0);
        assert!(win.outer.y + win.outer.h < 1080.0);

        let full = pattern_rects(3840, 2160, true);
        assert_eq!(full.outer.w, 3840.0);
        assert_eq!(full.outer.h, 2160.0);
        assert!(full.inner.w >= 48.0 && full.inner.w <= 260.0);
    }
}
