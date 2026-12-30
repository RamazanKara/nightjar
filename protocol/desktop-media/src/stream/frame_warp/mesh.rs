//! SDL renderer triangle mesh and texture draw for Frame Warp (flat and lens warps), with the
//! shaders' edge fill (`Fill`). The HUD probe is not drawn here: a point whose shifted source
//! lands on the HUD keeps its own pixel (`frame_warp_v2`'s module documentation says why).

use nightjar_core::frame_warp::{FLAT, MIN_DEPTH, source_homography};
use sdl3_sys::everything::*;

mod padding;

use super::WarpDraw;
use crate::stream::frame_warp_v2::{Fill, MAX_BENDS};

/// A corner of the triangles the SDL renderer path draws: where it is on the destination and
/// where it samples the picture (fractions of each), and how bright it is (the edge fill's fade).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub at: [f32; 2],
    pub uv: [f32; 2],
    pub fade: f32,
}

/// Where one axis of the destination is cut for the shift `s`: its ends, and each point between
/// where the edge `fill` bends (`Fill::bends`: the picture's edges, where the far edge is held,
/// and the darkening's), so that sampling and darkening are linear between cuts. Returns the cuts
/// in order.
fn edge_cuts(s: f32, fill: Fill) -> ([f32; MAX_BENDS + 2], usize) {
    let mut cuts = [0.0f32; MAX_BENDS + 2];
    cuts[1] = 1.0;
    let mut count = 2;
    let (bends, len) = fill.bends();
    for bend in &bends[..len] {
        let at = s + bend;
        if at > 0.0 && at < 1.0 {
            cuts[count] = at;
            count += 1;
        }
    }
    cuts[..count].sort_by(f32::total_cmp);
    let sorted = cuts;
    let mut kept = 1;
    for &at in &sorted[1..count] {
        if at > cuts[kept - 1] {
            cuts[kept] = at;
            kept += 1;
        }
    }
    (cuts, kept)
}

/// The stretches of one destination axis, under the shift `s` on it, whose point samples inside
/// `a..b` of the picture with the edge `fill` (`Fill::ranges`: `a..b` itself and what reflects
/// into it from past either edge), each moved by the shift and cut to the destination.
fn edge_sources(s: f32, a: f32, b: f32, fill: Fill) -> [Option<(f32, f32)>; 3] {
    fill.ranges(a, b).map(|(lo, hi)| {
        let (lo, hi) = ((lo + s).max(0.0), (hi + s).min(1.0));
        (lo < hi).then_some((lo, hi))
    })
}
/// How far off, in fractions of the picture, the SDL renderer path may draw a point of a picture
/// turned through a lens: a turn bends the mapping and each triangle draws it straight, so the
/// path draws as many cells as keep it this close (`lens_cells`). A fifth of a pixel of 4K.
pub(super) const LENS_ERROR: f32 = 5e-5;
/// The most cells a side it draws: a turn at the limit of both axes through a wide lens bends
/// its stretched corner more than this many keep within `LENS_ERROR`, by half a pixel of 1080p.
pub(super) const MAX_LENS_CELLS: usize = 96;
/// The most corners of a piece of a lens cell: its four, and one for each line that cuts it.
const PIECE: usize = 20;

/// `a x + b y + c` over the destination, in fractions of it.
type Form = [f32; 3];

fn form_at(form: Form, at: [f32; 2]) -> f32 {
    form[0] * at[0] + form[1] * at[1] + form[2]
}

/// A convex polygon on the destination, in fractions of it.
#[derive(Clone, Copy)]
struct Piece {
    at: [[f32; 2]; PIECE],
    len: usize,
}

impl Piece {
    const EMPTY: Self = Self {
        at: [[0.0; 2]; PIECE],
        len: 0,
    };

    fn rect([x0, y0, x1, y1]: [f32; 4]) -> Self {
        let mut out = Self::EMPTY;
        out.set_rect([x0, y0, x1, y1]);
        out
    }

    #[inline]
    fn set_rect(&mut self, [x0, y0, x1, y1]: [f32; 4]) {
        self.at[0] = [x0, y0];
        self.at[1] = [x1, y0];
        self.at[2] = [x1, y1];
        self.at[3] = [x0, y1];
        self.len = 4;
    }

    #[inline]
    fn copy_active_from(&mut self, src: &Self) {
        let len = src.len;
        self.at[..len].copy_from_slice(&src.at[..len]);
        self.len = len;
    }

    #[inline]
    fn corners(&self) -> &[[f32; 2]] {
        &self.at[..self.len]
    }

    /// Writes the part on which `sign * form` is not negative into `out`, touching only the
    /// active prefix `0..out.len` so unused vertex slots are never copied.
    #[inline]
    fn cut_into(&self, form: Form, sign: f32, out: &mut Self) {
        let len = self.len;
        if len == 0 {
            out.len = 0;
            return;
        }
        let mut a = self.at[0];
        let mut va = sign * form_at(form, a);
        let first_a = a;
        let first_va = va;
        let mut out_len = 0usize;
        for i in 0..len {
            let (b, vb) = if i + 1 < len {
                let b = self.at[i + 1];
                (b, sign * form_at(form, b))
            } else {
                (first_a, first_va)
            };
            if va >= 0.0 && out_len < PIECE {
                out.at[out_len] = a;
                out_len += 1;
            }
            if (va < 0.0) != (vb < 0.0) && va != vb {
                let t = va / (va - vb);
                if out_len < PIECE {
                    out.at[out_len] = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                    out_len += 1;
                }
            }
            a = b;
            va = vb;
        }
        out.len = out_len;
    }

    /// Splits `self` along a form whose signed values at `self.at[..self.len]` are in `vals`,
    /// writing the `+1.0` side into `pos` and the `-1.0` side into `neg` without copying unused
    /// slots or re-evaluating `form_at`.
    #[inline]
    fn split_with_values(&self, vals: &[f32; PIECE], pos: &mut Self, neg: &mut Self) {
        let len = self.len;
        if len == 0 {
            pos.len = 0;
            neg.len = 0;
            return;
        }
        let mut a = self.at[0];
        let first_v = vals[0];
        let mut va_pos = first_v;
        let mut va_neg = -first_v;
        let first_a = a;
        let first_va_pos = va_pos;
        let first_va_neg = va_neg;
        let mut pos_len = 0usize;
        let mut neg_len = 0usize;
        for i in 0..len {
            let (b, vb_pos, vb_neg) = if i + 1 < len {
                let v = vals[i + 1];
                (self.at[i + 1], v, -v)
            } else {
                (first_a, first_va_pos, first_va_neg)
            };
            if va_pos >= 0.0 && pos_len < PIECE {
                pos.at[pos_len] = a;
                pos_len += 1;
            }
            if va_neg >= 0.0 && neg_len < PIECE {
                neg.at[neg_len] = a;
                neg_len += 1;
            }
            let pos_cross = (va_pos < 0.0) != (vb_pos < 0.0) && va_pos != vb_pos;
            let neg_cross = (va_neg < 0.0) != (vb_neg < 0.0) && va_neg != vb_neg;
            if pos_cross || neg_cross {
                let t = va_pos / (va_pos - vb_pos);
                let mid = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                if pos_cross && pos_len < PIECE {
                    pos.at[pos_len] = mid;
                    pos_len += 1;
                }
                if neg_cross && neg_len < PIECE {
                    neg.at[neg_len] = mid;
                    neg_len += 1;
                }
            }
            a = b;
            va_pos = vb_pos;
            va_neg = vb_neg;
        }
        pos.len = pos_len;
        neg.len = neg_len;
    }
}

#[derive(Clone, Copy)]
struct LensParams {
    shift: [f32; 2],
    lens: [f32; 4],
    cross: [f32; 2],
    fill: Fill,
}

/// Conservative UV margin for skipping bend forms guaranteed not to cross a cell.
const BEND_CULL_MARGIN: f32 = 2e-3;
/// Maximum sum of absolute warp terms for which `BEND_CULL_MARGIN` safely bounds f32 rounding.
const BEND_CULL_MAX_TERMS: f32 = 16.0;

#[inline]
fn filter_cell_bends(
    fill_bends: &[f32],
    bends: &[Form],
    u_min: f32,
    u_max: f32,
    v_min: f32,
    v_max: f32,
    out: &mut [Form; 2 * MAX_BENDS],
) -> usize {
    let len = fill_bends.len();
    let mut count = 0usize;
    if u_min <= BEND_CULL_MARGIN || u_max >= 1.0 - BEND_CULL_MARGIN {
        let lo = u_min - BEND_CULL_MARGIN;
        let hi = u_max + BEND_CULL_MARGIN;
        for (i, &b) in fill_bends.iter().enumerate() {
            if b >= lo && b <= hi {
                out[count] = bends[i];
                count += 1;
            }
        }
    }
    if v_min <= BEND_CULL_MARGIN || v_max >= 1.0 - BEND_CULL_MARGIN {
        let lo = v_min - BEND_CULL_MARGIN;
        let hi = v_max + BEND_CULL_MARGIN;
        for (i, &b) in fill_bends.iter().enumerate() {
            if b >= lo && b <= hi {
                out[count] = bends[len + i];
                count += 1;
            }
        }
    }
    count
}

/// The most a picture turned through `lens` and `cross` under `shift` bends: a bound on the
/// second derivative of `source_homography` along any line across the destination.
pub(super) fn lens_bend(shift: [f32; 2], lens: [f32; 4], cross: [f32; 2]) -> f32 {
    // source = 0.5 + n / d with n = [q.x * lens.z + q.y * cross.x, q.x * cross.y + q.y * lens.w] - shift
    // and d = 1 + dot(q, lens.xy); its second derivative along a line is at most 2 k (scale + |n| k / d) / d².
    let k = lens[0].abs() + lens[1].abs();
    let d = (1.0 - 0.5 * k).max(MIN_DEPTH);
    let scale = (lens[2].abs() + cross[0].abs()).max(cross[1].abs() + lens[3].abs());
    let n = 0.5 * scale + shift[0].abs().max(shift[1].abs());
    2.0 * k * (scale + n * k / d) / (d * d)
}

/// How many cells a side draw a picture turned through `lens` and `cross` under `shift` within
/// `LENS_ERROR` of the mapping, from how much it bends at most (`lens_bend`): 4 to `MAX_LENS_CELLS`.
pub(super) fn lens_cells(shift: [f32; 2], lens: [f32; 4], cross: [f32; 2]) -> usize {
    // A chord of length h is off by bend h² / 8 at most.
    let cells = (lens_bend(shift, lens, cross) / (8.0 * LENS_ERROR))
        .sqrt()
        .ceil();
    if cells.is_finite() {
        (cells as usize).clamp(4, MAX_LENS_CELLS)
    } else {
        MAX_LENS_CELLS
    }
}

/// The triangles that draw a shifted picture on the SDL renderer path, and the buffers they are
/// made in: the presenter keeps one, so a shifted present allocates nothing once they have grown.
#[derive(Default)]
pub struct Mesh {
    pub corners: Vec<Corner>,
    /// Each triangle's three corners.
    pub indices: Vec<i32>,
    pub(super) vertices: Vec<SDL_Vertex>,
    edge_indices: Vec<i32>,
    cached_shift: [u32; 2],
    cached_lens: [u32; 4],
    cached_cross: [u32; 2],
    cached_areas: Vec<[u32; 4]>,
    cached_fill: Fill,
    built: bool,
    lens_sampled: Vec<[f32; 2]>,
    lens_corners: Vec<Corner>,
    lens_interior: Vec<u8>,
    lens_ahead: Vec<f32>,
    lens_piece_pool: Vec<Piece>,
    lens_work_stack: Vec<(usize, usize)>,
}

impl std::fmt::Debug for Mesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mesh")
            .field("corners", &self.corners.len())
            .field("triangles", &(self.indices.len() / 3))
            .finish()
    }
}

impl Mesh {
    /// The picture shifted by `shift` (fractions of the picture) through `lens` and off-diagonal
    /// homography cross terms `cross` (`[h01, h10]`), with the edge `fill` where the shift
    /// uncovers the outside; over it the picture unshifted wherever the shifted one would show the
    /// HUD `areas` a second time, beside themselves; then the `areas` in place. Cut where the fill
    /// bends (`edge_cuts`), and where both axes darken along the line on which they darken alike,
    /// each triangle of a flat picture samples and darkens linearly: what the shaders do per pixel
    /// (their smoothstep darkening within `RAMP_CUTS`' bound). A lens or cross coupling bends the
    /// mapping, which is drawn as cells small enough to be within `LENS_ERROR` of it (`lens`).
    pub fn build(
        &mut self,
        shift: [f32; 2],
        lens: [f32; 4],
        cross: [f32; 2],
        areas: &[[f32; 4]],
        fill: Fill,
    ) {
        let shift_bits = shift.map(f32::to_bits);
        let lens_bits = lens.map(f32::to_bits);
        let cross_bits = cross.map(f32::to_bits);
        let same_areas = self.cached_areas.len() == areas.len()
            && self
                .cached_areas
                .iter()
                .zip(areas)
                .all(|(a, b)| *a == b.map(f32::to_bits));
        if self.built
            && self.cached_shift == shift_bits
            && self.cached_lens == lens_bits
            && self.cached_cross == cross_bits
            && same_areas
            && self.cached_fill == fill
        {
            return;
        }
        self.cached_shift = shift_bits;
        self.cached_lens = lens_bits;
        self.cached_cross = cross_bits;
        self.cached_fill = fill;
        self.cached_areas.clear();
        self.cached_areas
            .extend(areas.iter().map(|a| a.map(f32::to_bits)));
        self.built = true;
        self.corners.clear();
        self.indices.clear();
        if lens != FLAT || cross != [0.0, 0.0] {
            return self.lens(shift, lens, cross, areas, fill);
        }
        let (xs, columns) = edge_cuts(shift[0], fill);
        let (ys, rows) = edge_cuts(shift[1], fill);
        for y in ys[..rows].windows(2) {
            for x in xs[..columns].windows(2) {
                self.cell(shift, [x[0], y[0], x[1], y[1]], fill);
            }
        }
        // A point whose shifted source is on the HUD samples itself (`frameWarpShifted` without
        // its probe): each area moved by the shift, and its reflections in the edge fill. The
        // edge fill acts on each axis alone, so these are exact; only a mask finer than
        // `MAX_HUD_RECTS` covers a little more, as its areas do.
        for area in areas {
            let across = edge_sources(shift[0], area[0], area[2], fill);
            let down = edge_sources(shift[1], area[1], area[3], fill);
            for &(y0, y1) in down.iter().flatten() {
                for &(x0, x1) in across.iter().flatten() {
                    self.in_place([x0, y0, x1, y1]);
                }
            }
        }
        for area in areas {
            self.in_place(*area);
        }
    }

    /// `build` for a picture turned through a lens or off-diagonal homography cross terms.
    /// `source_homography` is a ratio of two linear forms of the output point, so every line of
    /// the picture is a line of the destination: the cells are cut exactly along the lines on
    /// which the edge fill bends, and the HUD's ghosts are the areas' exact outlines; only
    /// between those lines is the mapping drawn straight.
    fn lens(
        &mut self,
        shift: [f32; 2],
        lens: [f32; 4],
        cross: [f32; 2],
        areas: &[[f32; 4]],
        fill: Fill,
    ) {
        // source = 0.5 + (across, down) / max(depth, MIN_DEPTH), each a form of the output point.
        let depth: Form = [lens[0], lens[1], 1.0 - 0.5 * (lens[0] + lens[1])];
        let across: Form = [lens[2], cross[0], -0.5 * (lens[2] + cross[0]) - shift[0]];
        let down: Form = [cross[1], lens[3], -0.5 * (cross[1] + lens[3]) - shift[1]];
        // Where the depth is its own and where it is held at the least, on either side of a line.
        let ahead: Form = [depth[0], depth[1], depth[2] - MIN_DEPTH];
        let whole = Piece::rect([0.0, 0.0, 1.0, 1.0]);
        let held = whole.corners().iter().any(|&at| form_at(ahead, at) < 0.0);
        let sides = [(depth, 1.0), ([0.0, 0.0, MIN_DEPTH], -1.0)];
        let sides = &sides[..if held { 2 } else { 1 }];
        // The line on which `axis` samples the picture at `at`: axis / depth = at - 0.5.
        let line = |axis: Form, depth: Form, at: f32| -> Form {
            std::array::from_fn(|i| axis[i] - (at - 0.5) * depth[i])
        };
        let cells = lens_cells(shift, lens, cross);
        let stride = cells + 1;
        let step = 1.0 / cells as f32;
        // The last cell ends on the edge itself.
        let end = |cell: usize, at: f32| if cell + 1 == cells { 1.0 } else { at + step };

        // Evaluate the `(cells + 1)^2` grid once into reusable buffers rather than recomputing
        // every shared interior corner per cell and again per edge bend.
        let grid_len = stride * stride;
        self.lens_sampled.clear();
        self.lens_corners.clear();
        self.lens_interior.clear();
        self.lens_ahead.clear();
        self.lens_sampled.reserve(grid_len);
        self.lens_corners.reserve(grid_len);
        self.lens_interior.reserve(grid_len);
        if held {
            self.lens_ahead.reserve(grid_len);
        }
        for row in 0..=cells {
            let y = if row == cells { 1.0 } else { row as f32 * step };
            for column in 0..=cells {
                let x = if column == cells {
                    1.0
                } else {
                    column as f32 * step
                };
                let at = [x, y];
                let sampled = source_homography(at, shift, lens, cross);
                let interior = sampled[0] > 1e-4
                    && sampled[0] < 1.0 - 1e-4
                    && sampled[1] > 1e-4
                    && sampled[1] < 1.0 - 1e-4;
                let (uv, fade) = if interior {
                    (sampled, 1.0)
                } else {
                    fill.edge(sampled)
                };
                self.lens_sampled.push(sampled);
                self.lens_corners.push(Corner { at, uv, fade });
                self.lens_interior.push(u8::from(interior));
                if held {
                    self.lens_ahead.push(form_at(ahead, at));
                }
            }
        }

        let params = LensParams {
            shift,
            lens,
            cross,
            fill,
        };
        let term_sum = shift[0].abs()
            + shift[1].abs()
            + lens[0].abs()
            + lens[1].abs()
            + lens[2].abs()
            + lens[3].abs()
            + cross[0].abs()
            + cross[1].abs();
        let can_cull_bends = term_sum.is_finite() && term_sum <= BEND_CULL_MAX_TERMS;

        let (fill_bends, len) = fill.bends();
        let mut bends = [[0.0; 3]; 2 * MAX_BENDS];
        for (i, &bend) in fill_bends[..len].iter().enumerate() {
            bends[i] = line(across, depth, bend);
            bends[len + i] = line(down, depth, bend);
        }
        let mut active_bends = [[0.0; 3]; 2 * MAX_BENDS];
        if self.lens_piece_pool.len() < 2 {
            self.lens_piece_pool.resize(2, Piece::EMPTY);
        }
        self.corners.reserve(cells * cells * 4);
        self.indices.reserve(cells * cells * 6);

        // Un-clamped depth side: every `Fill::bends()` boundary lies outside `(0, 1)`, so any
        // cell whose four corners stay strictly inside `(0, 1)^2` cannot be cut by a bend and
        // has `fade == 1.0` (`gaps == 0`), letting us emit the quad straight from the grid cache.
        for row in 0..cells {
            let y = row as f32 * step;
            let y1 = end(row, y);
            let r0 = row * stride;
            let r1 = (row + 1) * stride;
            for column in 0..cells {
                let i00 = r0 + column;
                let i10 = i00 + 1;
                let i01 = r1 + column;
                let i11 = i01 + 1;
                let clear_of_ahead = !held
                    || (self.lens_ahead[i00] >= 0.0
                        && self.lens_ahead[i10] >= 0.0
                        && self.lens_ahead[i11] >= 0.0
                        && self.lens_ahead[i01] >= 0.0);
                if clear_of_ahead {
                    if (self.lens_interior[i00]
                        & self.lens_interior[i10]
                        & self.lens_interior[i11]
                        & self.lens_interior[i01])
                        != 0
                    {
                        self.quad(
                            self.lens_corners[i00],
                            self.lens_corners[i10],
                            self.lens_corners[i11],
                            self.lens_corners[i01],
                        );
                        continue;
                    }
                    let x = column as f32 * step;
                    self.lens_piece_pool[0].set_rect([x, y, end(column, x), y1]);
                    let cell_bends = if can_cull_bends {
                        let uv00 = self.lens_sampled[i00];
                        let uv10 = self.lens_sampled[i10];
                        let uv11 = self.lens_sampled[i11];
                        let uv01 = self.lens_sampled[i01];
                        let u_min = uv00[0].min(uv10[0]).min(uv11[0]).min(uv01[0]);
                        let u_max = uv00[0].max(uv10[0]).max(uv11[0]).max(uv01[0]);
                        let v_min = uv00[1].min(uv10[1]).min(uv11[1]).min(uv01[1]);
                        let v_max = uv00[1].max(uv10[1]).max(uv11[1]).max(uv01[1]);
                        let count = filter_cell_bends(
                            &fill_bends[..len],
                            &bends[..2 * len],
                            u_min,
                            u_max,
                            v_min,
                            v_max,
                            &mut active_bends,
                        );
                        &active_bends[..count]
                    } else {
                        &bends[..2 * len]
                    };
                    self.pieces_iter(params, cell_bends);
                    continue;
                }
                if self.lens_ahead[i00] < -1e-6
                    && self.lens_ahead[i10] < -1e-6
                    && self.lens_ahead[i11] < -1e-6
                    && self.lens_ahead[i01] < -1e-6
                {
                    continue;
                }
                let x = column as f32 * step;
                let (head, tail) = self.lens_piece_pool.split_at_mut(1);
                tail[0].set_rect([x, y, end(column, x), y1]);
                tail[0].cut_into(ahead, 1.0, &mut head[0]);
                self.pieces_iter(params, &bends[..2 * len]);
            }
        }
        if held {
            let clamped = sides[1].0;
            for (i, &bend) in fill_bends[..len].iter().enumerate() {
                bends[i] = line(across, clamped, bend);
                bends[len + i] = line(down, clamped, bend);
            }
            for row in 0..cells {
                let y = row as f32 * step;
                let y1 = end(row, y);
                let r0 = row * stride;
                let r1 = (row + 1) * stride;
                for column in 0..cells {
                    let i00 = r0 + column;
                    let i10 = i00 + 1;
                    let i01 = r1 + column;
                    let i11 = i01 + 1;
                    let a00 = self.lens_ahead[i00];
                    let a10 = self.lens_ahead[i10];
                    let a11 = self.lens_ahead[i11];
                    let a01 = self.lens_ahead[i01];
                    if a00 >= 0.0 && a10 >= 0.0 && a11 >= 0.0 && a01 >= 0.0 {
                        continue;
                    }
                    let x = column as f32 * step;
                    if can_cull_bends && a00 < -1e-4 && a10 < -1e-4 && a11 < -1e-4 && a01 < -1e-4 {
                        self.lens_piece_pool[0].set_rect([x, y, end(column, x), y1]);
                        let uv00 = self.lens_sampled[i00];
                        let uv10 = self.lens_sampled[i10];
                        let uv11 = self.lens_sampled[i11];
                        let uv01 = self.lens_sampled[i01];
                        let u_min = uv00[0].min(uv10[0]).min(uv11[0]).min(uv01[0]);
                        let u_max = uv00[0].max(uv10[0]).max(uv11[0]).max(uv01[0]);
                        let v_min = uv00[1].min(uv10[1]).min(uv11[1]).min(uv01[1]);
                        let v_max = uv00[1].max(uv10[1]).max(uv11[1]).max(uv01[1]);
                        let count = filter_cell_bends(
                            &fill_bends[..len],
                            &bends[..2 * len],
                            u_min,
                            u_max,
                            v_min,
                            v_max,
                            &mut active_bends,
                        );
                        self.pieces_iter(params, &active_bends[..count]);
                    } else {
                        let (head, tail) = self.lens_piece_pool.split_at_mut(1);
                        tail[0].set_rect([x, y, end(column, x), y1]);
                        tail[0].cut_into(ahead, -1.0, &mut head[0]);
                        self.pieces_iter(params, &bends[..2 * len]);
                    }
                }
            }
        }
        // A point whose source is on the HUD samples itself: each area and its reflections in the
        // edge fill, as the outline that samples them. Since projective coordinates achieve extrema
        // at convex polygon vertices, reflections completely outside `part`'s range are culled.
        if !areas.is_empty() {
            let mut piece_a = Piece::EMPTY;
            let mut piece_b = Piece::EMPTY;
            let mut part = Piece::EMPTY;
            let mut corners = [Corner {
                at: [0.0; 2],
                uv: [0.0; 2],
                fade: 1.0,
            }; PIECE];
            for &(depth, side) in sides {
                if held {
                    whole.cut_into(ahead, side, &mut part);
                } else {
                    part.copy_active_from(&whole);
                }
                if part.len < 3 {
                    continue;
                }
                let (mut u_min, mut u_max) = (f32::INFINITY, f32::NEG_INFINITY);
                let (mut v_min, mut v_max) = (f32::INFINITY, f32::NEG_INFINITY);
                for &at in part.corners() {
                    let d = form_at(depth, at).max(MIN_DEPTH);
                    let u = form_at(across, at) / d + 0.5;
                    let v = form_at(down, at) / d + 0.5;
                    u_min = u_min.min(u);
                    u_max = u_max.max(u);
                    v_min = v_min.min(v);
                    v_max = v_max.max(v);
                }
                for area in areas {
                    let (columns, rows) =
                        (fill.ranges(area[0], area[2]), fill.ranges(area[1], area[3]));
                    for &(y0, y1) in &rows {
                        if y1 < v_min - 1e-4 || y0 > v_max + 1e-4 {
                            continue;
                        }
                        for &(x0, x1) in &columns {
                            if x1 < u_min - 1e-4 || x0 > u_max + 1e-4 {
                                continue;
                            }
                            let mut cur = &mut piece_a;
                            let mut next = &mut piece_b;
                            cur.copy_active_from(&part);
                            for (axis, lo, hi) in [(across, x0, x1), (down, y0, y1)] {
                                if lo.is_finite() {
                                    cur.cut_into(line(axis, depth, lo), 1.0, next);
                                    std::mem::swap(&mut cur, &mut next);
                                    if cur.len < 3 {
                                        break;
                                    }
                                }
                                if hi.is_finite() {
                                    cur.cut_into(line(axis, depth, hi), -1.0, next);
                                    std::mem::swap(&mut cur, &mut next);
                                    if cur.len < 3 {
                                        break;
                                    }
                                }
                            }
                            if cur.len < 3 {
                                continue;
                            }
                            for (corner, &at) in corners.iter_mut().zip(cur.corners()) {
                                (corner.at, corner.uv) = (at, at);
                            }
                            self.polygon(&corners[..cur.len]);
                        }
                    }
                }
            }
        }
        for area in areas {
            self.in_place(*area);
        }
    }

    /// Cuts `self.lens_piece_pool[0]` along each of `bends` that crosses it using a flat
    /// index-addressed scratch pool and DFS work stack (zero `Piece` copies on split or pop),
    /// then draws each resulting convex piece (`darkened`).
    fn pieces_iter(&mut self, params: LensParams, bends: &[Form]) {
        if self.lens_piece_pool[0].len < 3 {
            return;
        }
        let LensParams {
            shift,
            lens,
            cross,
            fill,
        } = params;
        self.lens_work_stack.clear();
        let mut cur_idx = 0usize;
        let mut pool_used = 1usize;
        let mut bend_idx = 0usize;
        let mut vals = [0.0f32; PIECE];
        let mut gaps = [0.0f32; PIECE];

        loop {
            let mut valid = true;
            while bend_idx < bends.len() {
                let bend = bends[bend_idx];
                bend_idx += 1;
                // A corner on the line, as a cut leaves it, is on neither side.
                let (mut below, mut above) = (false, false);
                let cur = &self.lens_piece_pool[cur_idx];
                for (val, &at) in vals.iter_mut().zip(cur.corners()) {
                    let value = form_at(bend, at);
                    *val = value;
                    below |= value < -1e-6;
                    above |= value > 1e-6;
                }
                if below && above {
                    let pos_idx = pool_used;
                    let neg_idx = pool_used + 1;
                    pool_used += 2;
                    if self.lens_piece_pool.len() < pool_used {
                        self.lens_piece_pool.resize(pool_used, Piece::EMPTY);
                    }
                    let (before, after) = self.lens_piece_pool.split_at_mut(pos_idx);
                    let (pos_slice, neg_slice) = after.split_at_mut(1);
                    before[cur_idx].split_with_values(&vals, &mut pos_slice[0], &mut neg_slice[0]);
                    let pos_len = pos_slice[0].len;
                    let neg_len = neg_slice[0].len;
                    if neg_len >= 3 {
                        self.lens_work_stack.push((neg_idx, bend_idx));
                    } else {
                        pool_used -= 1;
                    }
                    if pos_len >= 3 {
                        cur_idx = pos_idx;
                    } else {
                        valid = false;
                        break;
                    }
                }
            }

            if valid {
                let pts = self.lens_piece_pool[cur_idx].corners();
                let len = pts.len();
                let first = self.corners.len();
                self.corners.reserve(len);
                let mut all_non_neg = true;
                let mut all_non_pos = true;
                for (gap_slot, &at) in gaps[..len].iter_mut().zip(pts) {
                    let sampled = source_homography(at, shift, lens, cross);
                    let (uv, fade, gap) = if sampled[0] > 0.0
                        && sampled[0] < 1.0
                        && sampled[1] > 0.0
                        && sampled[1] < 1.0
                    {
                        (sampled, 1.0, 0.0)
                    } else {
                        let (uv, fade) = fill.edge(sampled);
                        let gap = if sampled[1] >= 0.0 && sampled[1] <= 1.0 {
                            1.0 - fade
                        } else if sampled[0] >= 0.0 && sampled[0] <= 1.0 {
                            fade - 1.0
                        } else {
                            fill.axis(sampled[1]).1 - fill.axis(sampled[0]).1
                        };
                        (uv, fade, gap)
                    };
                    *gap_slot = gap;
                    all_non_neg &= gap >= 0.0;
                    all_non_pos &= gap <= 0.0;
                    self.corners.push(Corner { at, uv, fade });
                }
                if all_non_neg || all_non_pos {
                    let base = first as i32;
                    let tris = len - 2;
                    self.indices.reserve(tris * 3);
                    for i in 1..len as i32 - 1 {
                        self.indices.push(base);
                        self.indices.push(base + i);
                        self.indices.push(base + i + 1);
                    }
                } else {
                    let mut corners = [self.corners[first]; PIECE];
                    corners[..len].copy_from_slice(&self.corners[first..first + len]);
                    self.corners.truncate(first);
                    self.darkened(&corners[..len], &gaps[..len], |at| {
                        let (uv, fade) = fill.edge(source_homography(at, shift, lens, cross));
                        Corner { at, uv, fade }
                    });
                }
            }

            let Some((next_idx, next_bend)) = self.lens_work_stack.pop() else {
                return;
            };
            cur_idx = next_idx;
            bend_idx = next_bend;
        }
    }

    /// The rectangle `[x0, y0, x1, y1]` of the picture where it is, at full brightness.
    fn in_place(&mut self, [x0, y0, x1, y1]: [f32; 4]) {
        let corner = |x: f32, y: f32| Corner {
            at: [x, y],
            uv: [x, y],
            fade: 1.0,
        };
        self.polygon(&[
            corner(x0, y0),
            corner(x1, y0),
            corner(x1, y1),
            corner(x0, y1),
        ]);
    }

    /// The cell `[x0, y0, x1, y1]` between cuts: a quad, or, where one axis alone would draw it
    /// darker than the other in one part and lighter in another, the two parts on either side of
    /// where they are alike, each darkened by its darker axis.
    fn cell(&mut self, shift: [f32; 2], [x0, y0, x1, y1]: [f32; 4], fill: Fill) {
        let corner = |at: [f32; 2]| {
            let (uv, fade) = fill.edge([at[0] - shift[0], at[1] - shift[1]]);
            Corner { at, uv, fade }
        };
        // How much brighter the y axis alone draws a corner than the x axis: linear in a cell.
        let gap = |c: &Corner| fill.axis(c.at[1] - shift[1]).1 - fill.axis(c.at[0] - shift[0]).1;
        let quad = [
            corner([x0, y0]),
            corner([x1, y0]),
            corner([x1, y1]),
            corner([x0, y1]),
        ];
        self.darkened(&quad, &quad.map(|c| gap(&c)), corner);
    }

    /// The convex polygon `corners` (at most `PIECE`), each of which the y axis alone draws
    /// brighter than the x axis by its `gaps`: as it is, or, where one axis would draw it darker
    /// than the other in one part and lighter in another, the two parts on either side of where
    /// they are alike (a `corner` made there), each darkened by its darker axis.
    fn darkened(&mut self, corners: &[Corner], gaps: &[f32], corner: impl Fn([f32; 2]) -> Corner) {
        if gaps.iter().all(|&g| g >= 0.0) || gaps.iter().all(|&g| g <= 0.0) {
            self.polygon(corners);
            return;
        }
        let count = corners.len();
        let (mut darker_x, mut x_count, mut darker_y, mut y_count) =
            ([corners[0]; 2 * PIECE], 0, [corners[0]; 2 * PIECE], 0);
        for i in 0..count {
            let (a, b, ga, gb) = (
                corners[i],
                corners[(i + 1) % count],
                gaps[i],
                gaps[(i + 1) % count],
            );
            if ga >= 0.0 && x_count < darker_x.len() {
                darker_x[x_count] = a;
                x_count += 1;
            }
            if ga <= 0.0 && y_count < darker_y.len() {
                darker_y[y_count] = a;
                y_count += 1;
            }
            if ga * gb < 0.0 {
                let t = ga / (ga - gb);
                let alike = corner([
                    a.at[0] + t * (b.at[0] - a.at[0]),
                    a.at[1] + t * (b.at[1] - a.at[1]),
                ]);
                if x_count < darker_x.len() {
                    darker_x[x_count] = alike;
                    x_count += 1;
                }
                if y_count < darker_y.len() {
                    darker_y[y_count] = alike;
                    y_count += 1;
                }
            }
        }
        self.polygon(&darker_x[..x_count]);
        self.polygon(&darker_y[..y_count]);
    }

    /// A convex quad as two triangles, emitting directly with a single capacity check per buffer.
    #[inline]
    fn quad(&mut self, c00: Corner, c10: Corner, c11: Corner, c01: Corner) {
        let first = self.corners.len() as i32;
        self.corners.extend_from_slice(&[c00, c10, c11, c01]);
        self.indices
            .extend_from_slice(&[first, first + 1, first + 2, first, first + 2, first + 3]);
    }

    /// A convex polygon as a fan of triangles.
    fn polygon(&mut self, corners: &[Corner]) {
        if corners.len() < 3 {
            return;
        }
        let first = self.corners.len() as i32;
        self.corners.extend_from_slice(corners);
        let tris = corners.len() - 2;
        self.indices.reserve(tris * 3);
        for i in 1..corners.len() as i32 - 1 {
            self.indices.push(first);
            self.indices.push(first + i);
            self.indices.push(first + i + 1);
        }
    }

    /// The vertices and indices of the built triangles drawn into `destination` from `source` of a
    /// texture `texture` texels large, as `SDL_RenderTexture` maps a source rectangle.
    pub fn geometry(
        &mut self,
        source: SDL_FRect,
        texture: (f32, f32),
        destination: SDL_FRect,
    ) -> (&[SDL_Vertex], &[i32]) {
        self.vertices.clear();
        self.vertices
            .extend(self.corners.iter().map(|c| SDL_Vertex {
                position: SDL_FPoint {
                    x: destination.x + c.at[0] * destination.w,
                    y: destination.y + c.at[1] * destination.h,
                },
                color: SDL_FColor {
                    r: c.fade,
                    g: c.fade,
                    b: c.fade,
                    a: 1.0,
                },
                tex_coord: SDL_FPoint {
                    x: (source.x + c.uv[0] * source.w) / texture.0,
                    y: (source.y + c.uv[1] * source.h) / texture.1,
                },
            }));
        (&self.vertices, &self.indices)
    }
}

/// Says once, for the stream's life of the process, that a present path drew the picture without
/// its shift.
pub fn unshifted(path: &str, error: &str) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!(
            "nightjar: Frame Warp: {path} could not shift the picture ({error}); it draws the picture unshifted"
        );
    }
}

/// Draws `source` of `texture` (None: all of it) into `destination` as `SDL_RenderTexture` does,
/// shifted by `warp` with its edge fill (`Fill::of` its `v2_row`) and its HUD in place and not
/// repeated beside itself, building the triangles in `mesh`. An identity warp uses
/// `SDL_RenderTexture` unless chroma needs a clamped strip. A draw SDL refuses is
/// logged once (`unshifted`) and drawn unshifted.
///
/// # Safety
/// `renderer` and `texture` are live, on the calling thread.
pub unsafe fn render_texture(
    renderer: *mut SDL_Renderer,
    texture: *mut SDL_Texture,
    source: Option<&SDL_FRect>,
    destination: &SDL_FRect,
    warp: &WarpDraw,
    mesh: &mut Mesh,
) -> bool {
    // SAFETY: The caller guarantees live resources on the rendering thread.
    unsafe { draw_texture(renderer, texture, source, destination, warp, mesh, false) }
}

/// The iOS upside-down view uses the same sampling bounds as a normal picture.
///
/// # Safety
/// `renderer` and `texture` are live on the calling thread.
pub unsafe fn render_flipped(
    renderer: *mut SDL_Renderer,
    texture: *mut SDL_Texture,
    source: Option<&SDL_FRect>,
    destination: &SDL_FRect,
    mesh: &mut Mesh,
) -> bool {
    // SAFETY: The caller guarantees live resources on the rendering thread.
    unsafe {
        draw_texture(
            renderer,
            texture,
            source,
            destination,
            &WarpDraw::default(),
            mesh,
            true,
        )
    }
}

unsafe fn draw_texture(
    renderer: *mut SDL_Renderer,
    texture: *mut SDL_Texture,
    source: Option<&SDL_FRect>,
    destination: &SDL_FRect,
    warp: &WarpDraw,
    mesh: &mut Mesh,
    flip: bool,
) -> bool {
    // SAFETY: caller guarantees `renderer` and `texture` are live on the calling thread.
    unsafe {
        let plain = || {
            let src = source.map_or(std::ptr::null(), std::ptr::from_ref);
            if flip {
                SDL_RenderTextureRotated(
                    renderer,
                    texture,
                    src,
                    destination,
                    180.0,
                    std::ptr::null(),
                    SDL_FLIP_NONE,
                )
            } else {
                SDL_RenderTexture(renderer, texture, src, destination)
            }
        };
        let half_chroma =
            source.is_some() && !texture.is_null() && padding::subsampled((*texture).format);
        if warp.is_identity() && !half_chroma {
            return plain();
        }
        let (mut width, mut height) = (0.0, 0.0);
        if SDL_GetTextureSize(texture, &mut width, &mut height) && width > 0.0 && height > 0.0 {
            let source = source.copied().unwrap_or(SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: width,
                h: height,
            });
            let v2 = warp.v2_row();
            mesh.build(
                warp.shift,
                warp.lens,
                [v2[2], v2[3]],
                warp.mask().map_or(&[][..], |hud| hud.areas()),
                Fill::of(v2),
            );
            // SDL copies the vertices into its queue: the mesh is free again once this returns.
            let mut dst = *destination;
            if flip {
                dst.x += dst.w;
                dst.y += dst.h;
                dst.w = -dst.w;
                dst.h = -dst.h;
            }
            mesh.geometry(source, (width, height), dst);
            padding::clamp(mesh, source, (width, height), half_chroma);
            let vertices = &mesh.vertices;
            let indices = if mesh.edge_indices.is_empty() {
                &mesh.indices
            } else {
                &mesh.edge_indices
            };
            if SDL_RenderGeometry(
                renderer,
                texture,
                vertices.as_ptr(),
                vertices.len() as i32,
                indices.as_ptr(),
                indices.len() as i32,
            ) {
                return true;
            }
        }
        unshifted("SDL's renderer", &crate::sdl::error());
        plain()
    }
}

#[cfg(test)]
mod tests {
    use nightjar_core::frame_warp::lens_homography;

    use super::*;

    /// Reference implementation of the original recursive `Piece::cut` + `Mesh::pieces` lens
    /// builder, used solely to verify bit-exact parity of vertices and indices.
    fn reference_cut(piece: &Piece, form: Form, sign: f32) -> Piece {
        let mut out = Piece {
            at: piece.at,
            len: 0,
        };
        let mut push = |at: [f32; 2]| {
            if out.len < PIECE {
                out.at[out.len] = at;
                out.len += 1;
            }
        };
        for (i, &a) in piece.corners().iter().enumerate() {
            let b = piece.at[(i + 1) % piece.len];
            let (va, vb) = (sign * form_at(form, a), sign * form_at(form, b));
            if va >= 0.0 {
                push(a);
            }
            if (va < 0.0) != (vb < 0.0) && va != vb {
                let t = va / (va - vb);
                push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
        out
    }

    fn reference_pieces(
        mesh: &mut Mesh,
        shift: [f32; 2],
        lens: [f32; 4],
        cross: [f32; 2],
        piece: Piece,
        bends: &[Form],
        fill: Fill,
    ) {
        if piece.len < 3 {
            return;
        }
        let Some((&bend, rest)) = bends.split_first() else {
            let corner = |at: [f32; 2]| {
                let (uv, fade) = fill.edge(source_homography(at, shift, lens, cross));
                Corner { at, uv, fade }
            };
            let mut corners = [Corner {
                at: [0.0; 2],
                uv: [0.0; 2],
                fade: 1.0,
            }; PIECE];
            let mut gaps = [0.0; PIECE];
            for (i, &at) in piece.corners().iter().enumerate() {
                let sampled = source_homography(at, shift, lens, cross);
                let (uv, fade) = fill.edge(sampled);
                corners[i] = Corner { at, uv, fade };
                gaps[i] = fill.axis(sampled[1]).1 - fill.axis(sampled[0]).1;
            }
            return mesh.darkened(&corners[..piece.len], &gaps[..piece.len], corner);
        };
        let (mut below, mut above) = (false, false);
        for &at in piece.corners() {
            let value = form_at(bend, at);
            below |= value < -1e-6;
            above |= value > 1e-6;
        }
        if below && above {
            reference_pieces(
                mesh,
                shift,
                lens,
                cross,
                reference_cut(&piece, bend, 1.0),
                rest,
                fill,
            );
            reference_pieces(
                mesh,
                shift,
                lens,
                cross,
                reference_cut(&piece, bend, -1.0),
                rest,
                fill,
            );
        } else {
            reference_pieces(mesh, shift, lens, cross, piece, rest, fill);
        }
    }

    fn reference_build_lens(
        shift: [f32; 2],
        lens: [f32; 4],
        cross: [f32; 2],
        areas: &[[f32; 4]],
        fill: Fill,
    ) -> (Vec<Corner>, Vec<i32>) {
        let mut mesh = Mesh::default();
        let depth: Form = [lens[0], lens[1], 1.0 - 0.5 * (lens[0] + lens[1])];
        let across: Form = [lens[2], cross[0], -0.5 * (lens[2] + cross[0]) - shift[0]];
        let down: Form = [cross[1], lens[3], -0.5 * (cross[1] + lens[3]) - shift[1]];
        let ahead: Form = [depth[0], depth[1], depth[2] - MIN_DEPTH];
        let whole = Piece::rect([0.0, 0.0, 1.0, 1.0]);
        let held = whole.corners().iter().any(|&at| form_at(ahead, at) < 0.0);
        let sides = [(depth, 1.0), ([0.0, 0.0, MIN_DEPTH], -1.0)];
        let sides = &sides[..if held { 2 } else { 1 }];
        let line = |axis: Form, depth: Form, at: f32| -> Form {
            std::array::from_fn(|i| axis[i] - (at - 0.5) * depth[i])
        };
        let cells = lens_cells(shift, lens, cross);
        let stride = cells + 1;
        let step = 1.0 / cells as f32;
        let end = |cell: usize, at: f32| if cell + 1 == cells { 1.0 } else { at + step };

        for row in 0..=cells {
            let y = if row == cells { 1.0 } else { row as f32 * step };
            for column in 0..=cells {
                let x = if column == cells {
                    1.0
                } else {
                    column as f32 * step
                };
                let at = [x, y];
                let sampled = source_homography(at, shift, lens, cross);
                let (uv, fade) = fill.edge(sampled);
                mesh.lens_sampled.push(sampled);
                mesh.lens_corners.push(Corner { at, uv, fade });
                if held {
                    mesh.lens_ahead.push(form_at(ahead, at));
                }
            }
        }

        let (fill_bends, len) = fill.bends();
        let mut bends = [[0.0; 3]; 2 * MAX_BENDS];
        for (i, &bend) in fill_bends[..len].iter().enumerate() {
            bends[i] = line(across, depth, bend);
            bends[len + i] = line(down, depth, bend);
        }
        for row in 0..cells {
            let y = row as f32 * step;
            let y1 = end(row, y);
            let r0 = row * stride;
            let r1 = (row + 1) * stride;
            for column in 0..cells {
                let i00 = r0 + column;
                let i10 = i00 + 1;
                let i01 = r1 + column;
                let i11 = i01 + 1;
                let clear_of_ahead = !held
                    || (mesh.lens_ahead[i00] >= 0.0
                        && mesh.lens_ahead[i10] >= 0.0
                        && mesh.lens_ahead[i11] >= 0.0
                        && mesh.lens_ahead[i01] >= 0.0);
                if clear_of_ahead {
                    let interior = [i00, i10, i11, i01].into_iter().all(|idx| {
                        let uv = mesh.lens_sampled[idx];
                        uv[0] > 1e-4 && uv[0] < 1.0 - 1e-4 && uv[1] > 1e-4 && uv[1] < 1.0 - 1e-4
                    });
                    if interior {
                        mesh.polygon(&[
                            mesh.lens_corners[i00],
                            mesh.lens_corners[i10],
                            mesh.lens_corners[i11],
                            mesh.lens_corners[i01],
                        ]);
                        continue;
                    }
                } else if mesh.lens_ahead[i00] < -1e-6
                    && mesh.lens_ahead[i10] < -1e-6
                    && mesh.lens_ahead[i11] < -1e-6
                    && mesh.lens_ahead[i01] < -1e-6
                {
                    continue;
                }
                let x = column as f32 * step;
                let cell = Piece::rect([x, y, end(column, x), y1]);
                let start = if held && !clear_of_ahead {
                    reference_cut(&cell, ahead, 1.0)
                } else {
                    cell
                };
                reference_pieces(
                    &mut mesh,
                    shift,
                    lens,
                    cross,
                    start,
                    &bends[..2 * len],
                    fill,
                );
            }
        }
        if held {
            let clamped = sides[1].0;
            for (i, &bend) in fill_bends[..len].iter().enumerate() {
                bends[i] = line(across, clamped, bend);
                bends[len + i] = line(down, clamped, bend);
            }
            for row in 0..cells {
                let y = row as f32 * step;
                let y1 = end(row, y);
                let r0 = row * stride;
                let r1 = (row + 1) * stride;
                for column in 0..cells {
                    let i00 = r0 + column;
                    let i10 = i00 + 1;
                    let i01 = r1 + column;
                    let i11 = i01 + 1;
                    if mesh.lens_ahead[i00] >= 0.0
                        && mesh.lens_ahead[i10] >= 0.0
                        && mesh.lens_ahead[i11] >= 0.0
                        && mesh.lens_ahead[i01] >= 0.0
                    {
                        continue;
                    }
                    let x = column as f32 * step;
                    let cell = Piece::rect([x, y, end(column, x), y1]);
                    reference_pieces(
                        &mut mesh,
                        shift,
                        lens,
                        cross,
                        reference_cut(&cell, ahead, -1.0),
                        &bends[..2 * len],
                        fill,
                    );
                }
            }
        }
        if !areas.is_empty() {
            for &(depth, side) in sides {
                let part = if held {
                    reference_cut(&whole, ahead, side)
                } else {
                    whole
                };
                if part.len < 3 {
                    continue;
                }
                let (mut u_min, mut u_max) = (f32::INFINITY, f32::NEG_INFINITY);
                let (mut v_min, mut v_max) = (f32::INFINITY, f32::NEG_INFINITY);
                for &at in part.corners() {
                    let d = form_at(depth, at).max(MIN_DEPTH);
                    let u = form_at(across, at) / d + 0.5;
                    let v = form_at(down, at) / d + 0.5;
                    u_min = u_min.min(u);
                    u_max = u_max.max(u);
                    v_min = v_min.min(v);
                    v_max = v_max.max(v);
                }
                for area in areas {
                    let (columns, rows) =
                        (fill.ranges(area[0], area[2]), fill.ranges(area[1], area[3]));
                    for &(y0, y1) in &rows {
                        if y1 < v_min - 1e-4 || y0 > v_max + 1e-4 {
                            continue;
                        }
                        for &(x0, x1) in &columns {
                            if x1 < u_min - 1e-4 || x0 > u_max + 1e-4 {
                                continue;
                            }
                            let mut piece = part;
                            for (axis, lo, hi) in [(across, x0, x1), (down, y0, y1)] {
                                if lo.is_finite() {
                                    piece = reference_cut(&piece, line(axis, depth, lo), 1.0);
                                    if piece.len < 3 {
                                        break;
                                    }
                                }
                                if hi.is_finite() {
                                    piece = reference_cut(&piece, line(axis, depth, hi), -1.0);
                                    if piece.len < 3 {
                                        break;
                                    }
                                }
                            }
                            if piece.len < 3 {
                                continue;
                            }
                            let mut corners = [Corner {
                                at: [0.0; 2],
                                uv: [0.0; 2],
                                fade: 1.0,
                            }; PIECE];
                            for (corner, &at) in corners.iter_mut().zip(piece.corners()) {
                                (corner.at, corner.uv) = (at, at);
                            }
                            mesh.polygon(&corners[..piece.len]);
                        }
                    }
                }
            }
        }
        for area in areas {
            mesh.in_place(*area);
        }
        (mesh.corners, mesh.indices)
    }

    fn corner_bits(c: &Corner) -> [u32; 5] {
        [
            c.at[0].to_bits(),
            c.at[1].to_bits(),
            c.uv[0].to_bits(),
            c.uv[1].to_bits(),
            c.fade.to_bits(),
        ]
    }

    fn assert_bit_exact_lens(
        mesh: &mut Mesh,
        label: &str,
        shift: [f32; 2],
        lens: [f32; 4],
        cross: [f32; 2],
        areas: &[[f32; 4]],
        fill: Fill,
    ) {
        mesh.build(shift, lens, cross, areas, fill);
        let (want_corners, want_indices) = reference_build_lens(shift, lens, cross, areas, fill);
        assert_eq!(
            mesh.indices,
            want_indices,
            "{label}: index buffer mismatch ({} vs {})",
            mesh.indices.len(),
            want_indices.len()
        );
        assert_eq!(
            mesh.corners.len(),
            want_corners.len(),
            "{label}: corner count mismatch"
        );
        for (idx, (got, want)) in mesh.corners.iter().zip(&want_corners).enumerate() {
            assert_eq!(
                corner_bits(got),
                corner_bits(want),
                "{label}: corner[{idx}] mismatch: got {got:?}, want {want:?}"
            );
        }
    }

    #[test]
    fn iterative_lens_build_is_bit_exact_with_recursive_reference_across_lens_and_16_hud() {
        let areas_16: Vec<[f32; 4]> = (0..16)
            .map(|i| {
                let x = (i % 4) as f32 * 0.22 + 0.02;
                let y = (i / 4) as f32 * 0.22 + 0.02;
                [x, y, x + 0.08, y + 0.05]
            })
            .collect();
        let mut mesh = Mesh::default();

        // Exact 16-HUD lens benchmark trajectory across all 8 steps.
        for step in 0..8u32 {
            let px = [
                96.0 + ((step & 7) as f32) * 3.0,
                -42.0 + ((step & 3) as f32) * 2.0,
            ];
            let (sh, lens, cross) = lens_homography(px, 0.0, 960.0, (1920, 1080));
            let uv = [sh[0] / 1920.0, sh[1] / 1080.0];
            assert_bit_exact_lens(
                &mut mesh,
                &format!("bench_16hud_step_{step}"),
                uv,
                lens,
                cross,
                &areas_16,
                Fill { strength: 0.35 },
            );
        }

        // Wide lens + roll cross coupling, zero/full darkening, pure roll, clamped depth (`held`),
        // extreme terms exceeding the bend-cull bound, and small turns.
        struct ParityCase {
            label: &'static str,
            shift: [f32; 2],
            lens: [f32; 4],
            cross: [f32; 2],
            strength: f32,
            with_hud: bool,
        }
        let homography_case = |label: &'static str,
                               px: [f32; 2],
                               roll: f32,
                               focal: f32,
                               strength: f32,
                               with_hud: bool| {
            let (sh, lens, cross) = lens_homography(px, roll, focal, (1920, 1080));
            ParityCase {
                label,
                shift: [sh[0] / 1920.0, sh[1] / 1080.0],
                lens,
                cross,
                strength,
                with_hud,
            }
        };
        let cases = [
            homography_case("wide_roll_09_16hud", [150.0, 90.0], 0.04, 672.2, 0.9, true),
            homography_case("wide_roll_00_16hud", [150.0, 90.0], 0.04, 672.2, 0.0, true),
            homography_case("far_turn_10_16hud", [-260.0, 0.0], 0.0, 960.0, 1.0, true),
            homography_case("pure_roll_09_no_hud", [0.0, 0.0], 0.05, 960.0, 0.9, false),
            homography_case("small_turn_09_16hud", [4.0, 0.0], 0.0, 960.0, 0.9, true),
            ParityCase {
                label: "held_clamped_depth_16hud",
                shift: [0.05, -0.02],
                lens: [-1.7, 0.4, 1.01, 1.3],
                cross: [0.0, 0.0],
                strength: 0.9,
                with_hud: true,
            },
            ParityCase {
                label: "held_extreme_16hud",
                shift: [0.1, 0.0],
                lens: [-3.0, 3.0, 1.0, 1.0],
                cross: [0.05, -0.04],
                strength: 0.9,
                with_hud: true,
            },
            ParityCase {
                label: "uncullable_large_terms",
                shift: [0.2, -0.1],
                lens: [-10.0, 8.0, 4.0, 4.0],
                cross: [0.1, -0.1],
                strength: 0.9,
                with_hud: true,
            },
        ];

        for case in cases {
            let areas = if case.with_hud {
                &areas_16[..]
            } else {
                &[][..]
            };
            assert_bit_exact_lens(
                &mut mesh,
                case.label,
                case.shift,
                case.lens,
                case.cross,
                areas,
                Fill {
                    strength: case.strength,
                },
            );
        }
    }

    #[test]
    fn lens_grid_fast_path_reuses_buffers_and_matches_shader_across_interior_and_edges() {
        let mut mesh = Mesh::default();
        let shift = [0.02, -0.015];
        let lens = [0.12, -0.08, 0.96, 0.96];
        let cross = [0.03, -0.02];
        let fill = Fill { strength: 0.75 };
        mesh.build(shift, lens, cross, &[[0.02, 0.02, 0.18, 0.10]], fill);
        assert!(!mesh.lens_sampled.is_empty());
        assert_eq!(mesh.lens_sampled.len(), mesh.lens_corners.len());
        let first_sampled_ptr = mesh.lens_sampled.as_ptr();
        let first_corners_ptr = mesh.corners.as_ptr();
        let first_indices_ptr = mesh.indices.as_ptr();
        let first_interior_ptr = mesh.lens_interior.as_ptr();
        let first_piece_pool_ptr = mesh.lens_piece_pool.as_ptr();
        let first_work_stack_ptr = mesh.lens_work_stack.as_ptr();

        // Subsequent rebuild with identical cell grid must reuse all scratch buffers in place.
        mesh.build(
            [0.018, -0.012],
            lens,
            cross,
            &[[0.02, 0.02, 0.18, 0.10]],
            fill,
        );
        assert_eq!(mesh.lens_sampled.as_ptr(), first_sampled_ptr);
        assert_eq!(mesh.lens_interior.as_ptr(), first_interior_ptr);
        assert_eq!(mesh.corners.as_ptr(), first_corners_ptr);
        assert_eq!(mesh.indices.as_ptr(), first_indices_ptr);
        assert_eq!(mesh.lens_piece_pool.as_ptr(), first_piece_pool_ptr);
        assert_eq!(mesh.lens_work_stack.as_ptr(), first_work_stack_ptr);
    }
}
