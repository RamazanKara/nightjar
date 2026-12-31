//! What a picture needs beside itself: a small copy made with its decode off the UI thread, and from
//! that the soft copy a stage puts behind it and whether an app's icon cover has plain margins.
//! Pure CPU work on small images.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage, Context, Id, TextureId};

/// The thumbnail grid of a cover.
const COVER_SIZE: [usize; 2] = [96, 144];
/// The thumbnail grid of wide art.
const WIDE_SIZE: [usize; 2] = [96, 54];
/// How soft the copy behind a stage is, in pixels of half a thumbnail: about 45 points on a window 1280 wide.
const SOFT_SIGMA: f32 = 1.5;

/// A picture's thumbnail, made by the worker that decoded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCover {
    /// The thumbnail's size: [`COVER_SIZE`] for a cover, [`WIDE_SIZE`] for wide art.
    size: [usize; 2],
    thumb: Arc<[[u8; 3]]>,
    plain_margins: bool,
}

impl PreparedCover {
    /// What a stage and an app's card need of a cover beside the cover itself, off the UI thread.
    pub fn from_cover(cover: &ColorImage) -> Self {
        let thumb = bytes_of(&squash_to(cover, COVER_SIZE));
        Self {
            size: COVER_SIZE,
            plain_margins: plain_margins(&thumb),
            thumb: thumb.into(),
        }
    }

    /// What a stage needs of wide art beside the art itself, off the UI thread.
    pub fn from_wide(art: &ColorImage) -> Self {
        Self {
            size: WIDE_SIZE,
            thumb: bytes_of(&squash_to(art, WIDE_SIZE)).into(),
            plain_margins: false,
        }
    }

    /// The picture out of focus, in its own colours.
    fn soft(&self) -> ColorImage {
        let small: Vec<[f32; 3]> = self
            .thumb
            .iter()
            .map(|c| c.map(|v| f32::from(v) / 255.0))
            .collect();
        let half = [self.size[0] / 2, self.size[1] / 2];
        let blurred = gaussian(&downsample(&small, self.size, 2), half, SOFT_SIGMA);
        finish(&blurred, half)
    }
}

/// Only extend a cover's background if the sides and the bands we would crop
/// are smooth. Test the existing thumbnail once, off the rendering path.
fn plain_margins(thumb: &[[u8; 3]]) -> bool {
    let [w, h] = COVER_SIZE;
    let smooth = |a: [u8; 3], b: [u8; 3]| a.into_iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 8);
    thumb.iter().enumerate().all(|(i, &color)| {
        let (x, y) = (i % w, i / w);
        if (w / 12..w - w / 12).contains(&x) && (h / 8..3 * h / 4).contains(&y) {
            return true;
        }
        (x == 0 || smooth(color, thumb[i - 1])) && (y == 0 || smooth(color, thumb[i - w]))
    })
}

/// Desktop and the other generated icon covers are 3:4. Custom posters can
/// have that shape too, so require known plain margins before stretching them.
pub(crate) fn is_app_cover(ctx: &Context, texture: &egui::TextureHandle) -> bool {
    let size = texture.size_vec2();
    (size.x / size.y - 0.75).abs() < 0.01
        && cover_cache(ctx)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_art
            .get(&texture.id())
            .is_some_and(|cover| cover.plain_margins)
}

#[derive(Default)]
struct CoverThumbs {
    /// What the workers prepared, by the `TextureId` of the picture.
    by_art: HashMap<TextureId, Arc<PreparedCover>>,
    /// The soft copies stages have shown, by the `TextureId` of their picture.
    softs: HashMap<TextureId, egui::TextureHandle>,
    /// The frame that made the last one for a cover.
    made: Option<u64>,
}

fn bytes_of(pixels: &[[f32; 3]]) -> Vec<[u8; 3]> {
    pixels
        .iter()
        .map(|c| c.map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8))
        .collect()
}

/// The picture uploaded as `art` out of focus, for the stage it stands on: baked once, from the thumbnail
/// its worker made. None for a picture nobody prepared.
pub fn soft_texture(ctx: &Context, art: TextureId) -> Option<egui::TextureHandle> {
    let cache = cover_cache(ctx);
    let prepared = {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(soft) = guard.softs.get(&art) {
            return Some(soft.clone());
        }
        guard.by_art.get(&art).cloned()?
    };
    let soft = ctx.load_texture("stage-soft", prepared.soft(), egui::TextureOptions::LINEAR);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.softs.insert(art, soft.clone());
    Some(soft)
}

/// [`soft_texture`] for one of many covers: a frame makes at most one new one, so a page of them scrolls on without a stop.
/// None until it is this one's turn.
pub fn soft_in_turn(ctx: &Context, art: TextureId) -> Option<egui::TextureHandle> {
    let cache = cover_cache(ctx);
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(soft) = guard.softs.get(&art) {
            return Some(soft.clone());
        }
        if !guard.by_art.contains_key(&art) {
            return None;
        }
        let frame = ctx.cumulative_frame_nr();
        if guard.made.replace(frame) == Some(frame) {
            ctx.request_repaint();
            return None;
        }
    }
    soft_texture(ctx, art)
}

fn cover_cache(ctx: &Context) -> Arc<Mutex<CoverThumbs>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<CoverThumbs>>>(Id::unique("nj-cover-thumbs"))
            .clone()
    })
}

/// Keeps what a worker prepared for the picture uploaded as `art`.
pub fn register_prepared(ctx: &Context, art: TextureId, prepared: PreparedCover) {
    let cache = cover_cache(ctx);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.by_art.insert(art, Arc::new(prepared));
}

/// Hands what was prepared for `old` to the sharper picture uploaded in its place as `new`, without
/// going over the picture again. Whether there was anything.
pub fn rebind_art(ctx: &Context, old: TextureId, new: TextureId) -> bool {
    let cache = cover_cache(ctx);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let Some(prepared) = guard.by_art.get(&old).cloned() else {
        return false;
    };
    guard.by_art.insert(new, prepared);
    true
}

/// [`register_prepared`] of a cover at hand, for the demo and the tests.
#[cfg(any(test, feature = "demo-library"))]
pub fn register_cover(ctx: &Context, art: TextureId, cover: &ColorImage) {
    register_prepared(ctx, art, PreparedCover::from_cover(cover));
}

/// Lets go of what was prepared for the pictures `keep` does not want.
pub fn retain_covers(ctx: &Context, mut keep: impl FnMut(TextureId) -> bool) {
    let cache = cover_cache(ctx);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.by_art.retain(|&id, _| keep(id));
    guard.softs.retain(|&id, _| keep(id));
}

/// Clears all registered cover thumbnails in `ctx` (e.g. on renderer swap).
pub fn clear_covers(ctx: &Context) {
    let cache = cover_cache(ctx);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = CoverThumbs::default();
}

/// The area average of `cover` over each cell of a `[tw, th]` thumbnail: all of the cover, squashed.
fn squash_to(cover: &ColorImage, [tw, th]: [usize; 2]) -> Vec<[f32; 3]> {
    let [w, h] = cover.size;
    let mut out = vec![[0.0f32; 3]; tw * th];
    if w == 0 || h == 0 || tw == 0 || th == 0 {
        return out;
    }
    let mut counts = vec![0u32; tw * th];
    for y in 0..h {
        let ty = y * th / h;
        for x in 0..w {
            let at = ty * tw + x * tw / w;
            let c = cover.pixels[y * w + x];
            out[at][0] += f32::from(c.r());
            out[at][1] += f32::from(c.g());
            out[at][2] += f32::from(c.b());
            counts[at] += 1;
        }
    }
    // A cover smaller than the thumbnail leaves cells empty: they take the nearest source pixel.
    for ty in 0..th {
        for tx in 0..tw {
            let at = ty * tw + tx;
            if counts[at] == 0 {
                let c = cover.pixels[(ty * h / th) * w + tx * w / tw];
                out[at] = [f32::from(c.r()), f32::from(c.g()), f32::from(c.b())];
                counts[at] = 1;
            }
            out[at] = out[at].map(|v| v / counts[at] as f32 / 255.0);
        }
    }
    out
}

/// A separable Gaussian of `sigma` thumbnail pixels; edges repeat. Uses direct slice indexing
/// with pre-normalized weights (no dynamic dispatch) so the workers stay fast.
fn gaussian(pixels: &[[f32; 3]], [w, h]: [usize; 2], sigma: f32) -> Vec<[f32; 3]> {
    if w == 0 || h == 0 || pixels.is_empty() {
        return Vec::new();
    }
    let reach = (sigma * 3.0).ceil() as isize;
    let mut weights: Vec<f32> = (-reach..=reach)
        .map(|i| (-(i as f32).powi(2) / (2.0 * sigma * sigma)).exp())
        .collect();
    let inv_total = 1.0 / weights.iter().sum::<f32>();
    for weight in &mut weights {
        *weight *= inv_total;
    }
    let last_x = (w - 1) as isize;
    let last_y = (h - 1) as isize;
    let mut across = vec![[0.0f32; 3]; pixels.len()];
    for y in 0..h {
        let src_row = &pixels[y * w..(y + 1) * w];
        let dst_row = &mut across[y * w..(y + 1) * w];
        for (x, dst) in dst_row.iter_mut().enumerate() {
            let mut sum = [0.0f32; 3];
            let xi = x as isize;
            for (k, &weight) in weights.iter().enumerate() {
                let c = src_row[(xi + k as isize - reach).clamp(0, last_x) as usize];
                sum[0] += c[0] * weight;
                sum[1] += c[1] * weight;
                sum[2] += c[2] * weight;
            }
            *dst = sum;
        }
    }
    let mut down = vec![[0.0f32; 3]; pixels.len()];
    for y in 0..h {
        let yi = y as isize;
        let dst_row = &mut down[y * w..(y + 1) * w];
        for (k, &weight) in weights.iter().enumerate() {
            let src_row = &across[(yi + k as isize - reach).clamp(0, last_y) as usize * w..];
            for (dst, c) in dst_row.iter_mut().zip(src_row.iter()) {
                dst[0] += c[0] * weight;
                dst[1] += c[1] * weight;
                dst[2] += c[2] * weight;
            }
        }
    }
    down
}

/// Block-averages a grid down by `factor` per side. The grid must divide evenly, as
/// [`COVER_SIZE`] and [`WIDE_SIZE`] do by 2.
fn downsample(pixels: &[[f32; 3]], [w, h]: [usize; 2], factor: usize) -> Vec<[f32; 3]> {
    debug_assert!(w.is_multiple_of(factor) && h.is_multiple_of(factor) && pixels.len() == w * h);
    let (tw, th) = (w / factor, h / factor);
    let area = (factor * factor) as f32;
    let mut out = vec![[0.0f32; 3]; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let mut sum = [0.0f32; 3];
            for dy in 0..factor {
                for dx in 0..factor {
                    let c = pixels[(ty * factor + dy) * w + tx * factor + dx];
                    sum[0] += c[0];
                    sum[1] += c[1];
                    sum[2] += c[2];
                }
            }
            out[ty * tw + tx] = sum.map(|v| v / area);
        }
    }
    out
}

/// To bytes with one level of ordered noise, so wide dark gradients do not band.
fn finish(pixels: &[[f32; 3]], size: [usize; 2]) -> ColorImage {
    let mut image = ColorImage::filled(size, Color32::BLACK);
    for (at, c) in pixels.iter().enumerate() {
        let noise = ((at.wrapping_mul(2_654_435_761)) >> 24 & 0xFF) as f32 / 255.0 - 0.5;
        let [r, g, b] = c.map(|v| (v * 255.0 + noise + 0.5).clamp(0.0, 255.0) as u8);
        image.pixels[at] = Color32::from_rgb(r, g, b);
    }
    image
}

#[cfg(test)]
mod tests;
