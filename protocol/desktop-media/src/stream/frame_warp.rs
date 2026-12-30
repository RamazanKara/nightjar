//! Frame Warp on the desktop's presenter (docs/frame-warp.md). `nightjar_core::frame_warp`
//! predicts how far the picture's content has to move for the mouse and right-stick input the
//! host had not seen when it rendered the picture; this module applies that shift on every
//! present path, keeps the HUD mask's cells in place, and presents the held picture again when
//! the shift moves between pictures.
//!
//! What every path does, in fractions of the visible picture: the output point `uv` samples the
//! picture at `uv - shift`, or, when the host knows the game's lens, where a camera turned by
//! that shift at the picture's centre shows it (`nightjar_core::frame_warp::source`: the edges
//! move farther than the centre), with the edge fill where that is outside the picture (a
//! squeezed reflection, darkened, `nightjar_core::frame_warp_v2::edge_v2`), unless the HUD mask
//! cell `floor(uv * (width, height))` is set, or the cell that sample lands on is: then the HUD
//! probe looks back along the shift for the scene beside the HUD
//! (`nightjar_core::frame_warp_v2::hud_probe`), else it samples at `uv` as it is. The HUD stays
//! in place and isn't drawn a second time beside itself, a shift away. The shader paths share
//! `frame_warp.hlsl` (`hlsl`) and read the mask as bytes (byte `x / 8` of row `y`, bit `x % 8`:
//! `Mask::words` in little-endian order) through three rows of their constants, `warp`
//! `(shift x, shift y, mask width, mask height)`, `warpLens` (the lens terms) and `warpV2` (the
//! fill's strength and the probe's reach, `frame_warp_v2`); the SDL renderer path draws the same
//! mapping as triangles (`Mesh`, `render_texture`), without the probe. An identity shift takes
//! each path's draw as it was.
//!
//! Motion cover (`nightjar_core::motion_cover`) goes the same way: while pictures are missing the
//! predictor's shift moves the held one on to where they would be, and the presenter looks at it
//! every refresh from when the next one is late.

#[cfg(any(windows, test))]
use std::borrow::Cow;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use nightjar_core::frame_warp::{FLAT, FrameWarp, Mask, Model, Scanout, Status, Warp};
#[cfg(test)]
use nightjar_core::frame_warp::{MIN_DEPTH, source_homography};
#[cfg(test)]
use sdl3_sys::everything::SDL_FRect;

use super::frame_warp_v2::Refusal;
use super::overlay::Wording;
use crate::config::{HostRecord, NOTICE_FRAME_WARP_UNAVAILABLE};
use crate::strings::{en, tr};

/// The HUD masks the presenter draws, the most the protocol sends (`MAX_MASK_EDGE` cells a side).
pub const MASK_EDGE: u16 = rubylight_protocol::frame_warp::MAX_MASK_EDGE;
/// The least move of the shift, in picture pixels, that presents the held picture again.
pub const REPEAT_STEP: f32 = 0.25;
/// The least move of the off-diagonal homography cross terms (`[h01, h10]`) that presents the
/// held picture again, matching Android's `kFrameWarpRedrawCross`.
pub const REPEAT_CROSS: f32 = 1e-4;
/// The most HUD rectangles the SDL renderer path draws; a finer mask is drawn coarser.
pub const MAX_HUD_RECTS: usize = 1024;
/// Frame Warp's HLSL, which the HLSL shaders include as `frame_warp.hlsl` (`hlsl`).
#[cfg(any(windows, test))]
pub const HLSL: &str = include_str!("../frame_warp.hlsl");
#[cfg(any(windows, test))]
const HLSL_INCLUDE: &[u8] = b"#include \"frame_warp.hlsl\"";

/// `source` with each line that includes `frame_warp.hlsl` replaced by the file, as glslang finds
/// it beside the shader: Direct3D 11 compiles from memory, with no file to include from.
#[cfg(any(windows, test))]
pub fn hlsl(source: &[u8]) -> Cow<'_, [u8]> {
    let find = |text: &[u8]| {
        text.windows(HLSL_INCLUDE.len())
            .position(|window| window == HLSL_INCLUDE)
    };
    let Some(mut at) = find(source) else {
        return Cow::Borrowed(source);
    };
    let mut out = Vec::with_capacity(source.len() + HLSL.len());
    let mut rest = source;
    loop {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(HLSL.as_bytes());
        rest = &rest[at + HLSL_INCLUDE.len()..];
        match find(rest) {
            Some(next) => at = next,
            None => break,
        }
    }
    out.extend_from_slice(rest);
    Cow::Owned(out)
}

/// A HUD mask and, made on first use, its rectangles for the SDL renderer path.
#[derive(Debug)]
pub struct Hud {
    pub mask: Arc<Mask>,
    areas: OnceLock<Vec<[f32; 4]>>,
}

impl Hud {
    pub fn new(mask: Arc<Mask>) -> Self {
        Self {
            mask,
            areas: OnceLock::new(),
        }
    }

    /// The set cells as at most `MAX_HUD_RECTS` rectangles, `[x0, y0, x1, y1]` in fractions of the
    /// picture (`hud_areas`).
    pub fn areas(&self) -> &[[f32; 4]] {
        self.areas
            .get_or_init(|| hud_areas(&self.mask, MAX_HUD_RECTS))
    }
}

/// What one present draws the picture with.
#[derive(Clone, Debug)]
pub struct WarpDraw {
    /// How far the picture's centre moves, in fractions of the visible picture: a flat picture
    /// samples at `uv - shift`.
    pub shift: [f32; 2],
    /// How the rest of the picture follows (`Warp::lens`): the point `uv` samples at
    /// `source(uv, shift, lens)`. `FLAT` for a picture that moves alike everywhere.
    pub lens: [f32; 4],
    /// The cells that stay in place; None for none.
    pub hud: Option<Arc<Hud>>,
    /// The edge fill's strength, the HUD probe's reach in mask cells, and the off-diagonal 3x3
    /// rotational homography cross terms `[h01, h10]`, as the predictor gave them (`Warp::v2`,
    /// drawn as `v2_row`).
    pub v2: [f32; 4],
}

impl Default for WarpDraw {
    fn default() -> Self {
        Self {
            shift: [0.0; 2],
            lens: FLAT,
            hud: None,
            v2: Warp::default().v2,
        }
    }
}

impl WarpDraw {
    /// The draw for `warp`, with `hud` while the shift is on and the predictor knows a mask.
    pub fn of(warp: &Warp, hud: Option<&Arc<Hud>>) -> Self {
        if !warp.active {
            return Self::default();
        }
        Self {
            shift: warp.uv,
            lens: warp.lens,
            hud: hud.filter(|_| warp.mask_generation.is_some()).cloned(),
            v2: warp.v2,
        }
    }

    /// Nothing moves: every path draws as it does without Frame Warp.
    pub fn is_identity(&self) -> bool {
        self.shift == [0.0, 0.0]
            && (!self.v2[2].is_finite() || self.v2[2] == 0.0)
            && (!self.v2[3].is_finite() || self.v2[3] == 0.0)
    }

    /// The shaders' `warp` row: the shift, then the mask's size in cells when `mask` (its texture
    /// is bound), else 0 for no mask. All zero for an identity draw, which the shaders skip.
    pub fn row(&self, mask: bool) -> [f32; 4] {
        if self.is_identity() {
            return [0.0; 4];
        }
        let cells = self.hud.as_ref().filter(|_| mask).map_or([0.0; 2], |hud| {
            [f32::from(hud.mask.width), f32::from(hud.mask.height)]
        });
        [self.shift[0], self.shift[1], cells[0], cells[1]]
    }

    /// The shaders' `warpLens` row, which they read only beside a `warp` row that shifts.
    pub fn lens_row(&self) -> [f32; 4] {
        if self.is_identity() { FLAT } else { self.lens }
    }

    /// The HUD mask whose texture a shader path binds, when the draw shifts at all.
    pub fn mask(&self) -> Option<&Arc<Hud>> {
        self.hud
            .as_ref()
            .filter(|hud| !self.is_identity() && hud.mask.width > 0 && hud.mask.height > 0)
    }
}

/// The mask as the shaders read it: rows of `Mask::stride(width) * 4` bytes, byte `x / 8` of row
/// `y` holding cell `x` in bit `x % 8`. Returns the row's bytes and the rows.
pub fn mask_bytes(mask: &Mask) -> (usize, Vec<u8>) {
    let row = Mask::stride(mask.width) * 4;
    let total = row * usize::from(mask.height);
    let copy_words = mask.words.len().min(total / 4);
    let mut bytes = Vec::with_capacity(total);
    #[cfg(target_endian = "little")]
    {
        let copied = copy_words * 4;
        if copied > 0 {
            // SAFETY: `mask.words[..copy_words]` is valid for `copied` bytes and `bytes` has
            // capacity `total >= copied`; on little-endian targets `u32` has identical byte
            // representation to `u32::to_le_bytes()`.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    mask.words.as_ptr().cast::<u8>(),
                    bytes.as_mut_ptr(),
                    copied,
                );
            }
        }
        if copied < total {
            // SAFETY: `bytes` has capacity `total`, so `copied..total` is a valid writable tail.
            unsafe {
                std::ptr::write_bytes(bytes.as_mut_ptr().add(copied), 0, total - copied);
            }
        }
        // SAFETY: both `0..copied` and `copied..total` were initialized above.
        unsafe { bytes.set_len(total) };
    }
    #[cfg(not(target_endian = "little"))]
    {
        for &word in &mask.words[..copy_words] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.resize(total, 0);
    }
    (row, bytes)
}

/// A rectangle of mask cells: its top left cell and its size in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

/// The runs of set cells in one row of `mask` (`stride` words), as (first cell, length).
fn row_runs(words: &[u32], width: u16, out: &mut Vec<(u16, u16)>) {
    out.clear();
    let width = u32::from(width);
    let mut start: Option<u32> = None;
    for (index, &word) in words.iter().enumerate() {
        let base = index as u32 * 32;
        if base >= width {
            break;
        }
        let rem = width - base;
        // Cells past the width are clear, so a run ends at the width at the latest.
        let bits = if rem >= 32 {
            word
        } else {
            word & ((1u32 << rem) - 1)
        };
        if bits == 0 {
            if let Some(first) = start.take() {
                out.push((first as u16, (base - first) as u16));
            }
            continue;
        }
        if bits == u32::MAX && start.is_some() {
            continue;
        }
        let mut at = 0u32;
        while at < 32 {
            let looking = if start.is_none() { bits } else { !bits };
            let rest = looking >> at;
            if rest == 0 {
                break;
            }
            at += rest.trailing_zeros();
            if at >= 32 {
                break;
            }
            match start.take() {
                None => start = Some(base + at),
                Some(first) => out.push((first as u16, (base + at - first) as u16)),
            }
        }
    }
    if let Some(first) = start {
        out.push((first as u16, (width - first) as u16));
    }
}

/// The set cells of `mask` as rectangles: each row's runs, a run below one of the same columns
/// growing that rectangle down. Every set cell is in exactly one rectangle.
pub fn cell_rects(mask: &Mask) -> Vec<CellRect> {
    let stride = Mask::stride(mask.width);
    let row_cap = usize::from(mask.width / 2).clamp(8, 128);
    let mut done = Vec::with_capacity(row_cap * 2);
    // Rectangles that reach the row above, by first column.
    let mut open: Vec<CellRect> = Vec::with_capacity(row_cap);
    let mut next: Vec<CellRect> = Vec::with_capacity(row_cap);
    let mut runs: Vec<(u16, u16)> = Vec::with_capacity(row_cap);
    for y in 0..mask.height {
        let start = usize::from(y) * stride;
        let Some(words) = mask.words.get(start..start + stride) else {
            break;
        };
        row_runs(words, mask.width, &mut runs);
        next.clear();
        let mut idx = 0usize;
        let open_len = open.len();
        for &(x, w) in &runs {
            // The open rectangles left of this run end above it.
            while idx < open_len && open[idx].x < x {
                done.push(open[idx]);
                idx += 1;
            }
            if idx < open_len && open[idx].x == x && open[idx].w == w {
                let mut grown = open[idx];
                idx += 1;
                grown.h += 1;
                next.push(grown);
            } else {
                next.push(CellRect { x, y, w, h: 1 });
            }
        }
        if idx < open_len {
            done.extend_from_slice(&open[idx..open_len]);
        }
        std::mem::swap(&mut open, &mut next);
    }
    done.extend_from_slice(&open);
    done
}

/// The HUD of `mask` as at most `limit` rectangles, `[x0, y0, x1, y1]` in fractions of the
/// picture: exact when that many are enough, else from the mask halved (`Mask::halved`) until they
/// are, which keeps a little more around the HUD in place.
pub fn hud_areas(mask: &Mask, limit: usize) -> Vec<[f32; 4]> {
    if mask.width == 0 || mask.height == 0 {
        return Vec::new();
    }
    let (width, height) = (f32::from(mask.width), f32::from(mask.height));
    let mut level = std::borrow::Cow::Borrowed(mask);
    let mut scale = 1u32;
    loop {
        let rects = cell_rects(&level);
        if rects.len() <= limit || (level.width <= 1 && level.height <= 1) {
            let edge =
                |cells: u16, scale: u32, size: f32| (cells as f32 * scale as f32 / size).min(1.0);
            return rects
                .iter()
                .map(|r| {
                    [
                        edge(r.x, scale, width),
                        edge(r.y, scale, height),
                        edge(r.x + r.w, scale, width),
                        edge(r.y + r.h, scale, height),
                    ]
                })
                .collect();
        }
        level = std::borrow::Cow::Owned(level.halved());
        scale *= 2;
    }
}

mod mesh;
pub use mesh::{Corner, Mesh, render_texture, unshifted};
#[cfg(test)]
use mesh::{LENS_ERROR, MAX_LENS_CELLS, lens_bend, lens_cells};

/// When the display waits and when the next picture is expected, for `Repeat::decide`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// Object motion on screen, when this refresh can update it.
    pub residual_shown: Option<f32>,
    pub refresh_us: u64,
    /// The present waits for the refresh (V-Sync): a repeat must leave the next picture's refresh to it.
    pub vsync: bool,
    /// The display check confirmed that the panel refreshes on present: a repeat starts a scan of
    /// its own, which must end before the next picture.
    pub vrr: bool,
    /// When the next picture is expected: a waiting one's due time, else the held one's arrival plus a frame.
    pub next_picture_us: Option<u64>,
}

/// Presents the held picture again when the shift moved by `REPEAT_STEP` (or off-diagonal
/// homography cross terms moved by `REPEAT_CROSS`) since the last present: at most once a
/// refresh, and never into the refresh the next picture is expected for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Repeat {
    last_present_us: Option<u64>,
    last_pixels: [f32; 2],
    last_cross: [f32; 2],
    /// h00 and h11 relative to the identity, for a turn along the panel's scan.
    last_diagonal: [f32; 2],
    /// A check that found nothing to present waits until then.
    next_check_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RepeatDecision {
    NotDue,
    Unchanged,
    WaitNextPicture,
    Redraw,
}

impl Repeat {
    /// A present went out at `at_us` with the shift `pixels`.
    pub fn presented(&mut self, at_us: u64, pixels: [f32; 2]) {
        self.presented_with_cross(at_us, pixels, [0.0; 2]);
    }

    /// A present went out at `at_us` with the shift `pixels` and off-diagonal homography cross
    /// terms `cross` (`[h01, h10]`).
    pub fn presented_with_cross(&mut self, at_us: u64, pixels: [f32; 2], cross: [f32; 2]) {
        self.last_present_us = Some(at_us);
        self.last_pixels = pixels;
        self.last_cross = cross;
        self.last_diagonal = [0.0; 2];
        // Clear any late-picture deferral left over from an earlier picture so a fresh present
        // is eligible on its very next refresh.
        self.next_check_us = 0;
    }

    pub fn last_pixels(&self) -> [f32; 2] {
        self.last_pixels
    }

    pub fn last_cross(&self) -> [f32; 2] {
        self.last_cross
    }

    /// When to look again: a refresh after the last present, or the later check.
    pub fn due_us(&self, refresh_us: u64) -> Option<u64> {
        self.last_present_us
            .map(|last| last.saturating_add(refresh_us).max(self.next_check_us))
    }

    /// Whether to present the held picture again now, its shift `pixels` now.
    pub fn decide(&mut self, now_us: u64, pixels: [f32; 2], timing: Timing) -> bool {
        self.decide_with_cross(now_us, pixels, [0.0; 2], timing)
    }

    /// Whether to present the held picture again now, its shift `pixels` and cross terms `cross`
    /// now.
    pub fn decide_with_cross(
        &mut self,
        now_us: u64,
        pixels: [f32; 2],
        cross: [f32; 2],
        timing: Timing,
    ) -> bool {
        self.decide_outcome(now_us, pixels, cross, [0.0; 2], false, timing)
            == RepeatDecision::Redraw
    }

    fn decide_outcome(
        &mut self,
        now_us: u64,
        pixels: [f32; 2],
        cross: [f32; 2],
        diagonal: [f32; 2],
        objects_changed: bool,
        timing: Timing,
    ) -> RepeatDecision {
        let refresh = timing.refresh_us.max(1);
        let Some(due) = self.due_us(refresh) else {
            return RepeatDecision::NotDue;
        };
        if now_us < due {
            return RepeatDecision::NotDue;
        }
        // Returning from a non-identity presentation (even a sub-step 0.1 px displacement) to exact
        // identity once the predictor becomes inactive gets one final redraw so the held frame does
        // not stay shifted or spin repeat wakes forever.
        let returning_to_identity = pixels == [0.0, 0.0]
            && cross == [0.0, 0.0]
            && (self.last_pixels != [0.0, 0.0] || self.last_cross != [0.0, 0.0]);
        let dx = pixels[0] - self.last_pixels[0];
        let dy = pixels[1] - self.last_pixels[1];
        let moved_within = dx * dx + dy * dy < REPEAT_STEP * REPEAT_STEP;
        let cdx = cross[0] - self.last_cross[0];
        let cdy = cross[1] - self.last_cross[1];
        let cross_within = cdx * cdx + cdy * cdy < REPEAT_CROSS * REPEAT_CROSS;
        let diagonal_within = (diagonal[0] - self.last_diagonal[0]).abs() < REPEAT_CROSS
            && (diagonal[1] - self.last_diagonal[1]).abs() < REPEAT_CROSS;
        if !objects_changed
            && !returning_to_identity
            && moved_within
            && cross_within
            && diagonal_within
        {
            self.next_check_us = now_us + refresh;
            return RepeatDecision::Unchanged;
        }
        if let Some(next) = timing.next_picture_us {
            let guard = match (timing.vsync, timing.vrr) {
                (true, _) => refresh,
                // The repeat's own scan, and room for a picture that comes a little early.
                (false, true) => refresh + (refresh / 4).max(VRR_EARLY_US),
                (false, false) => refresh / 2,
            };
            // An overdue picture can come at any moment, into a VRR repeat's scan.
            let late = !timing.vrr && now_us > next + refresh / 2;
            if !late && next < now_us + guard {
                // The next picture takes this refresh; look again once it is late.
                self.next_check_us = next + refresh / 2 + 1;
                return RepeatDecision::WaitNextPicture;
            }
        }
        RepeatDecision::Redraw
    }
}

/// How much earlier than expected a picture may come without meeting a repeat's scan on a VRR
/// panel, where a quarter of its shortest refresh is less.
const VRR_EARLY_US: u64 = 1_000;

/// The picture on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    number: u32,
    ready_us: u64,
}

/// Maximum mid-scanout forward prediction lead applied on desktop displays (half a refresh,
/// capped at 8 ms).
pub const MAX_DESKTOP_SCANOUT_LEAD: Duration = nightjar_core::frame_warp::MAX_MIDPOINT;

fn rotation(
    natural: sdl3_sys::everything::SDL_DisplayOrientation,
    current: sdl3_sys::everything::SDL_DisplayOrientation,
) -> Option<u8> {
    use sdl3_sys::everything::SDL_DisplayOrientation as Orientation;
    let turns = |orientation| match orientation {
        Orientation::PORTRAIT => Some(0u8),
        Orientation::LANDSCAPE => Some(1),
        Orientation::PORTRAIT_FLIPPED => Some(2),
        Orientation::LANDSCAPE_FLIPPED => Some(3),
        _ => None,
    };
    Some((turns(current)? + 4 - turns(natural)?) % 4)
}

/// Frame Warp on the presenting thread for one stream.
pub struct Presenter {
    warp: Arc<FrameWarp>,
    held: Option<Held>,
    /// The shift of the last draw, for `presented`.
    drawn: Shift,
    /// The input count (`FrameWarp::input_seq`) the last present's shift saw.
    presented_seq: u32,
    hud: Option<Arc<Hud>>,
    mask_known: Option<u16>,
    repeat: Repeat,
    locked: bool,
    /// Consistent forward prediction lead toward mid-scanout applied across normal draws and
    /// repeat checks so none of them jump backwards relative to another.
    scanout: Scanout,
    display_changed: bool,
    /// `(input_seq, locked)` snapshot at which repeat checks proved stationary, disarming idle
    /// repeat wakeups until new input, stick deflection, lock-state change, or a new picture.
    stationary: Option<(u32, bool)>,
    /// Previous unchanged sub-step peek `(pixels, cross, input_seq)` so a stationary sub-step
    /// shift settles and disarms while an in-flight fade continues advancing.
    last_unchanged_peek: Option<([f32; 2], [f32; 2], u32)>,
    /// The held picture has stood in for later ones as long as it may: no more looks for them.
    cover_over: bool,
}

/// A shift and the input count (`FrameWarp::input_seq`) read before it was computed.
#[derive(Clone, Copy, Debug, Default)]
struct Shift {
    warp: Warp,
    input_seq: u32,
}

impl Presenter {
    pub fn new(warp: Arc<FrameWarp>) -> Self {
        Self {
            warp,
            held: None,
            drawn: Shift::default(),
            presented_seq: 0,
            hud: None,
            mask_known: None,
            repeat: Repeat::default(),
            locked: false,
            scanout: Scanout::default(),
            display_changed: true,
            stationary: None,
            last_unchanged_peek: None,
            cover_over: false,
        }
    }

    /// Half a display refresh toward mid-scanout, capped at [`MAX_DESKTOP_SCANOUT_LEAD`].
    pub fn scanout_lead_for_refresh(refresh_hz: f32) -> Duration {
        Scanout::midpoint(refresh_hz)
    }

    /// Configures the consistent scanout prediction lead (clamped to `MAX_SCANOUT_LEAD`) used by
    /// [`Self::draw`] and [`Self::repeat_now`].
    pub fn set_scanout_lead(&mut self, lead: Duration) {
        self.scanout.lead = lead.min(nightjar_core::frame_warp::MAX_SCANOUT_LEAD);
    }

    /// Updates [`Self::scanout_lead`] from the active display's refresh rate.
    pub fn set_refresh_hz(&mut self, refresh_hz: f32) {
        self.scanout.lead = Self::scanout_lead_for_refresh(refresh_hz);
    }

    /// Current forward prediction lead toward display scanout.
    pub fn scanout_lead(&self) -> Duration {
        self.scanout.lead
    }

    pub(super) fn display_changed(&mut self) {
        self.scanout.rotation = None;
        self.display_changed = true;
    }

    /// Ask SDL once per display. Without a physical refresh rate or either orientation
    /// keep the same midpoint prediction for the whole picture.
    ///
    /// # Safety
    /// `window` is the renderer's live window (or null) on the presenting thread.
    pub(super) unsafe fn set_display(
        &mut self,
        window: *mut sdl3_sys::everything::SDL_Window,
        reported: bool,
    ) {
        use sdl3_sys::everything::*;
        if !reported || window.is_null() {
            self.display_changed();
            return;
        }
        if !self.display_changed || !self.warp.warps() {
            return;
        }
        self.display_changed = false;
        // SAFETY: the live window above, and SDL restricts the display queries to the main thread.
        unsafe {
            // SDL substitutes landscape for both answers on drivers that do
            // not report rotation. Those must keep the midpoint prediction.
            if SDL_IsMainThread()
                && matches!(crate::sdl::video_driver().as_str(), "windows" | "wayland")
            {
                let display = SDL_GetDisplayForWindow(window);
                self.scanout.rotation = rotation(
                    SDL_GetNaturalDisplayOrientation(display),
                    SDL_GetCurrentDisplayOrientation(display),
                );
            }
        }
    }

    /// The decoder's picture `number` goes on the screen; `ready_us` is when it was decoded.
    pub fn picture(&mut self, number: u32, ready_us: u64) {
        self.held = Some(Held { number, ready_us });
        self.stationary = None;
        self.last_unchanged_peek = None;
        self.cover_over = false;
    }

    /// Takes a new HUD mask, if one came.
    fn poll_mask(&mut self) {
        if let Some(mask) = self.warp.mask_since(self.mask_known) {
            self.mask_known = mask.as_ref().map(|mask| mask.generation);
            self.hud = mask.map(|mask| Arc::new(Hud::new(mask)));
        }
    }

    /// The draw of this present of the held picture, predicted forward by [`Self::scanout_lead`].
    pub fn draw(&mut self) -> WarpDraw {
        self.draw_with_lead(self.scanout.lead)
    }

    /// As [`Self::draw`], predicting forward by `lead` (clamped to `MAX_SCANOUT_LEAD`) toward
    /// the target display scanout instant so stick/gyro turns reflect scanout time.
    pub fn draw_with_lead(&mut self, lead: Duration) -> WarpDraw {
        self.poll_mask();
        self.latch(
            Instant::now(),
            Scanout {
                lead,
                ..self.scanout
            },
        )
    }

    pub fn draw_at(&mut self, now: Instant) -> WarpDraw {
        self.poll_mask();
        self.latch(now, Scanout::default())
    }

    // A repeat check may precede the swap-chain wait. Re-read input after the wait
    // and HUD preparation, and count only this draw.
    fn latch(&mut self, now: Instant, scanout: Scanout) -> WarpDraw {
        self.drawn = Shift {
            input_seq: self.warp.input_seq(),
            warp: self.held.map_or_else(Warp::default, |held| {
                self.warp.warp_for_scanout(held.number, now, scanout)
            }),
        };
        WarpDraw::of(&self.drawn.warp, self.hud.as_ref())
    }

    /// The present of the last draw went out at `at_us`.
    pub fn presented(&mut self, at_us: u64) {
        let (pixels, cross) = if self.drawn.warp.active {
            (
                self.drawn.warp.pixels,
                [self.drawn.warp.v2[2], self.drawn.warp.v2[3]],
            )
        } else {
            ([0.0; 2], [0.0; 2])
        };
        self.repeat.presented_with_cross(at_us, pixels, cross);
        let lens = self.drawn.warp.lens;
        self.repeat.last_diagonal = [lens[2] - 1.0, lens[3] - 1.0];
        self.presented_seq = self.drawn.input_seq;
        self.stationary = None;
        self.last_unchanged_peek = None;
    }

    /// Whether a turn may go out between two pictures. An extra async flip on a fixed refresh
    /// splits the turn across two parts of one scan, and a queued sync flip instead would make the
    /// next picture wait behind it (`pointer_refresh::pointer_goes_first`). On a VRR panel the
    /// repeat scans on its own: `Repeat` sends it only when that scan ends before the next picture.
    pub fn allows_repeat(&self, vsync: bool, vrr: bool) -> bool {
        vsync || vrr || !self.warp.warps()
    }

    /// When the held picture may go out again, for the loop's wait: None while nothing is held,
    /// once a repeat check has proved the held frame stationary (until new input, stick
    /// deflection, lock change, or a new picture arrives), or when the last present was identity
    /// with no new input since (`FrameWarp::input_seq`) and no deflected stick. With motion cover,
    /// also from when the next picture is late.
    pub fn repeat_due_us(&self, refresh_us: u64) -> Option<u64> {
        match (self.input_due_us(refresh_us), self.cover_due_us(refresh_us)) {
            (Some(input), Some(cover)) => Some(input.min(cover)),
            (input, cover) => input.or(cover),
        }
    }

    /// [`Self::repeat_due_us`] for motion cover.
    fn cover_due_us(&self, refresh_us: u64) -> Option<u64> {
        let held = self
            .held
            .filter(|_| !self.cover_over && self.warp.covers())?;
        let late_us = held.ready_us.saturating_add(self.warp.period_us());
        self.repeat.due_us(refresh_us).map(|due| due.max(late_us))
    }

    /// [`Self::repeat_due_us`] for the input.
    fn input_due_us(&self, refresh_us: u64) -> Option<u64> {
        self.held.as_ref()?;
        let locked_now = self.locked || self.warp.gyro_locked();
        if let Some((seq, locked_then)) = self.stationary
            && self.warp.input_seq() == seq
            && locked_now == locked_then
            && !self.warp.stick_deflected()
        {
            return None;
        }
        let moved =
            self.repeat.last_pixels() != [0.0, 0.0] || self.repeat.last_cross() != [0.0, 0.0];
        let input = locked_now
            && (self.warp.input_seq() != self.presented_seq || self.warp.stick_deflected());
        if !moved && !input {
            return None;
        }
        self.repeat.due_us(refresh_us)
    }

    /// Whether the held picture goes out again now with a new shift (`Repeat`). `timing`'s next
    /// picture is one already waiting, if any; the held picture's arrival plus `frame_us` (one
    /// frame of the stream) is expected too.
    pub fn repeat_now(&mut self, now_us: u64, timing: Timing, frame_us: u64) -> bool {
        self.allows_repeat(timing.vsync, timing.vrr)
            && self.repeat_at(now_us, Instant::now(), timing, frame_us)
    }

    fn repeat_at(&mut self, now_us: u64, now: Instant, timing: Timing, frame_us: u64) -> bool {
        let Some(held) = self.held else { return false };
        if self
            .repeat_due_us(timing.refresh_us)
            .is_none_or(|due| now_us < due)
        {
            return false;
        }
        self.cover_over = now_us > held.ready_us.saturating_add(self.warp.longest_cover_us());
        let mut expected = held.ready_us.saturating_add(frame_us);
        // Motion cover alone fills a gap at once, as without VRR.
        let vrr = timing.vrr && self.warp.warps();
        if vrr && frame_us > 0 {
            // Half a frame late it counts as lost, and leaves room only until the one after it.
            let late_us = now_us.saturating_sub(expected.saturating_add(frame_us / 2));
            expected = expected.saturating_add(late_us.div_ceil(frame_us) * frame_us);
        }
        // A queued picture owns its refresh even when the expected one was lost.
        let next_picture_us = timing.next_picture_us.or(Some(expected));
        // Sample `input_seq` BEFORE peeking so concurrent input arriving during or after the peek
        // always invalidates any stationary disarm recorded below.
        let seq_before = self.warp.input_seq();
        let locked_now = self.locked || self.warp.gyro_locked();
        // Deciding counts nothing; only a repeat that goes out is counted as drawn.
        let peeked = self.warp.peek_for_scanout(held.number, now, self.scanout);
        let (peek_pixels, peek_cross) = if peeked.active {
            (peeked.pixels, [peeked.v2[2], peeked.v2[3]])
        } else {
            ([0.0; 2], [0.0; 2])
        };
        let decision = self.repeat.decide_outcome(
            now_us,
            peek_pixels,
            peek_cross,
            [peeked.lens[2] - 1.0, peeked.lens[3] - 1.0],
            timing
                .residual_shown
                .is_some_and(|shown| self.warp.residual_at(now + self.scanout.lead) != shown),
            Timing {
                next_picture_us,
                vrr,
                ..timing
            },
        );
        match decision {
            RepeatDecision::Redraw => {
                self.stationary = None;
                self.last_unchanged_peek = None;
                true
            }
            RepeatDecision::Unchanged => {
                let matches_last_present = peek_pixels == self.repeat.last_pixels()
                    && peek_cross == self.repeat.last_cross();
                let matches_prev_peek =
                    self.last_unchanged_peek == Some((peek_pixels, peek_cross, seq_before));
                if (matches_last_present && (peeked.active || !locked_now)) || matches_prev_peek {
                    self.stationary = Some((seq_before, locked_now));
                    self.last_unchanged_peek = None;
                } else {
                    self.last_unchanged_peek = Some((peek_pixels, peek_cross, seq_before));
                }
                false
            }
            RepeatDecision::NotDue | RepeatDecision::WaitNextPicture => {
                self.stationary = None;
                self.last_unchanged_peek = None;
                false
            }
        }
    }

    /// Whether the picture follows the input: Frame Warp moves the camera now (its model is
    /// locked by mouse, stick, or gyro, or still fading out).
    pub fn leads(&self) -> bool {
        self.warp.leads()
    }

    /// Object motion for the last camera draw.
    pub fn reprojection(&self) -> nightjar_core::reprojection::Plan {
        self.warp.reprojection()
    }

    /// A model from the host: the log line when it locked or unlocked.
    pub fn model(&mut self, model: &Model) -> Option<String> {
        let locked = model.locked();
        if std::mem::replace(&mut self.locked, locked) == locked {
            return None;
        }
        self.stationary = None;
        self.last_unchanged_peek = None;
        Some(if locked {
            format!(
                "nightjar: Frame Warp: locked ({}), the picture follows the input",
                locked_text(Wording::English, model)
            )
        } else {
            "nightjar: Frame Warp: unlocked, learning again".to_owned()
        })
    }

    pub fn status(&self) -> Status {
        self.warp.status()
    }
}

/// The input a locked model follows and its gain.
fn locked_text(say: Wording, model: &Model) -> String {
    let gain = |g: [f32; 2]| g[0].abs().max(g[1].abs());
    let mut parts = Vec::new();
    if model.mouse_locked {
        let gain = format!("{:.2}", gain(model.mouse_gain));
        parts.push(say.fill(en("{} px/count"), &[&gain]));
    }
    if model.stick_locked {
        let gain = format!("{:.0}", gain(model.stick_gain));
        parts.push(say.fill(en("{} px/s"), &[&gain]));
    }
    if let Some(degrees) = nightjar_core::frame_warp::field_of_view(model) {
        parts.push(say.fill(en("{} degree lens"), &[&format!("{degrees:.0}")]));
    }
    parts.join(", ")
}

/// The statistics overlay's line about motion cover, for a stream with the setting on: `None` for
/// `status` when the PC does not offer it.
pub(crate) fn cover_line(
    say: Wording,
    status: Option<nightjar_core::motion_cover::Status>,
) -> String {
    match status {
        None => say.word(en("not offered by the PC")).to_owned(),
        Some(status) => say.fill(
            en("{0} covered in {1} gaps"),
            &[&status.pictures, &status.gaps],
        ),
    }
}

/// The statistics overlay's Frame Warp line: what the host's model locked (with the gyro and how
/// sure the host is, `frame_warp_v2::locked_clauses`), its lag and the shift, "learning" before
/// it locks, or "not offered by the PC".
pub(crate) fn status_line(say: Wording, status: Option<&Status>) -> String {
    let Some(status) = status else {
        return say.word(en("not offered by the PC")).to_owned();
    };
    let gyro_locked = status
        .v2
        .meta
        .is_some_and(|meta| meta.has(nightjar_core::frame_warp_v2::meta_flags::GYRO_LOCKED));
    let Some(model) = status.model.filter(|m| m.locked() || gyro_locked) else {
        return match status.model {
            Some(model) if model.confidence > 0.0 => {
                let fit = format!("{:.0}", model.confidence * 100.0);
                say.fill(en("learning ({}% fit)"), &[&fit])
            }
            _ => say.word(en("learning")).to_owned(),
        };
    };
    let shift = status.pixels[0].hypot(status.pixels[1]);
    let base = locked_text(say, &model);
    let clauses = super::frame_warp_v2::locked_clauses(say, status);
    let summary = if base.is_empty() {
        clauses.trim_start_matches(", ").to_owned()
    } else {
        format!("{base}{clauses}")
    };
    let mut line = say.fill(
        en("locked {0}, lag {1} ms, shift {2} px (peak {3})"),
        &[
            &summary,
            &format!("{:.0}", f64::from(model.lag_us) / 1000.0),
            &format!("{shift:.0}"),
            &format!("{:.0}", status.peak),
        ],
    );
    if status.mask_cells > 0 {
        line.push_str(&say.fill(en(", HUD {} cells"), &[&status.mask_cells]));
    }
    line
}

/// The notice that this PC doesn't offer Frame Warp, or that it needs the current version here and
/// there (`Refusal`), once per PC: the first
/// stream from it with the setting on and Frame Warp refused says it, then nothing until Frame
/// Warp runs there again. Returns the text and whether `record` changed.
pub fn frame_warp_notice(
    record: &mut HostRecord,
    running: bool,
    refused: Refusal,
) -> (Option<String>, bool) {
    let text = match refused {
        Refusal::None => {
            return (
                None,
                running && record.reset_notice(NOTICE_FRAME_WARP_UNAVAILABLE),
            );
        }
        Refusal::NotOffered => {
            tr("This PC doesn’t offer Frame Warp, so Nightjar streams without it.")
        }
        Refusal::UpdateHost => tr(
            "Frame Warp needs the current version of Nightjar and of the PC’s streaming app, so this stream runs without it.",
        ),
    };
    let first = record.claim_notice(NOTICE_FRAME_WARP_UNAVAILABLE);
    (first.then(|| text.to_owned()), first)
}

/// A HUD mask as a Direct3D 11 texture (R8, `mask_bytes`), made again when the mask changes.
#[cfg(windows)]
#[derive(Default)]
pub struct D3d11Mask {
    /// The HUD last asked for and its view, None when it could not be made.
    made: Option<(
        Arc<Hud>,
        Option<windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView>,
    )>,
    failed: bool,
}

#[cfg(windows)]
impl D3d11Mask {
    /// The view of `warp`'s HUD mask on `device`, None without one. A mask that cannot be made is
    /// logged once and drawn as none: the HUD then moves with the picture.
    ///
    /// # Safety
    /// `device` is live, used on this thread.
    pub unsafe fn view(
        &mut self,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        warp: &WarpDraw,
    ) -> Option<windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView> {
        let hud = warp.mask()?;
        if let Some((made, view)) = &self.made
            && Arc::ptr_eq(made, hud)
        {
            return view.clone();
        }
        // SAFETY: caller guarantees `device` is live on this thread.
        let view = match unsafe { Self::make(device, &hud.mask) } {
            Ok(view) => Some(view),
            Err(error) => {
                if !std::mem::replace(&mut self.failed, true) {
                    eprintln!(
                        "nightjar: Frame Warp: the HUD mask cannot be drawn ({error}); the HUD moves with the picture"
                    );
                }
                None
            }
        };
        self.made = Some((hud.clone(), view.clone()));
        view
    }

    unsafe fn make(
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        mask: &Mask,
    ) -> Result<windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView, String> {
        use windows::Win32::Graphics::Direct3D11::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_SAMPLE_DESC};
        let (row, bytes) = mask_bytes(mask);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: bytes.as_ptr().cast(),
            SysMemPitch: row as u32,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: caller guarantees `device` is live; `bytes` outlives `CreateTexture2D`.
        unsafe {
            device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: row as u32,
                        Height: u32::from(mask.height),
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_R8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_IMMUTABLE,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    Some(std::ptr::from_ref(&data)),
                    Some(&mut texture),
                )
                .map_err(|e| format!("its texture: {e}"))?;
            let texture = texture.ok_or("no texture")?;
            let mut view = None;
            device
                .CreateShaderResourceView(&texture, None, Some(&mut view))
                .map_err(|e| format!("its view: {e}"))?;
            view.ok_or_else(|| "no view".to_owned())
        }
    }
}

#[cfg(test)]
mod tests;
