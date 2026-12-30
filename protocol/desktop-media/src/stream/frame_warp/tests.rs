use super::*;
use crate::stream::frame_warp_v2::Fill;
use nightjar_core::frame_warp::{Tag, Tags};
use nightjar_core::frame_warp_v2::{FrameWarpV2Meta, edge_v2, hud_probe};

/// A `warpV2` row with the edge fill's `strength`, the HUD probe's `reach`, and zero homography
/// cross terms.
fn fill_row(strength: f32, reach: f32) -> [f32; 4] {
    [strength, reach, 0.0, 0.0]
}

fn mask(width: u16, height: u16, set: impl Fn(u16, u16) -> bool) -> Mask {
    let mut mask = Mask::new(1, width, height);
    for y in 0..height {
        for x in 0..width {
            mask.set(x, y, set(x, y));
        }
    }
    mask
}

/// What every shader path samples for the output point `uv`, and how bright it draws it (the
/// module documentation; `frameWarpShifted` in frame_warp.hlsl).
fn sample_at(draw: &WarpDraw, uv: [f32; 2]) -> ([f32; 2], f32) {
    let on_hud = |p: [f32; 2]| {
        draw.mask().is_some_and(|hud| {
            let cell =
                |v: f32, n: u16| (v * f32::from(n)).floor().clamp(0.0, f32::from(n - 1)) as u16;
            hud.mask
                .get(cell(p[0], hud.mask.width), cell(p[1], hud.mask.height))
        })
    };
    if on_hud(uv) {
        return (uv, 1.0);
    }
    let row = draw.v2_row();
    let cross = [row[2], row[3]];
    let turned = if draw.lens == FLAT && cross == [0.0, 0.0] {
        [uv[0] - draw.shift[0], uv[1] - draw.shift[1]]
    } else {
        source_homography(uv, draw.shift, draw.lens, cross)
    };
    let (sampled, fade) = edge_v2(turned, row[0]);
    // The HUD's own pixels, which would draw it again beside itself: the scene the probe finds
    // back along the shift, or the point itself.
    if on_hud(sampled) {
        let cells = draw.mask().map_or([0.0; 2], |hud| {
            [f32::from(hud.mask.width), f32::from(hud.mask.height)]
        });
        return hud_probe(turned, draw.shift, cells, row[1] as u32, row[0], on_hud)
            .unwrap_or((uv, 1.0));
    }
    (sampled, fade)
}

/// Evaluates one triangle's barycentric interpolation at `at`, matching the GPU draw rule.
fn sample_triangle(mesh: &Mesh, triangle: &[i32; 3], at: [f32; 2]) -> Option<([f32; 2], f32)> {
    let [a, b, c] = triangle.map(|i| mesh.corners[i as usize]);
    let area =
        (b.at[1] - c.at[1]) * (a.at[0] - c.at[0]) + (c.at[0] - b.at[0]) * (a.at[1] - c.at[1]);
    if area.abs() < 1e-12 {
        return None;
    }
    let wa =
        ((b.at[1] - c.at[1]) * (at[0] - c.at[0]) + (c.at[0] - b.at[0]) * (at[1] - c.at[1])) / area;
    let wb =
        ((c.at[1] - a.at[1]) * (at[0] - c.at[0]) + (a.at[0] - c.at[0]) * (at[1] - c.at[1])) / area;
    let wc = 1.0 - wa - wb;
    (wa >= -1e-5 && wb >= -1e-5 && wc >= -1e-5).then(|| {
        let mix = |value: fn(&Corner) -> f32| wa * value(&a) + wb * value(&b) + wc * value(&c);
        ([mix(|c| c.uv[0]), mix(|c| c.uv[1])], mix(|c| c.fade))
    })
}

/// Where the last triangle that covers `at` samples it and how bright, as the GPU draws them in
/// order, interpolating linearly across each.
fn mesh_sample(mesh: &Mesh, at: [f32; 2]) -> Option<([f32; 2], f32)> {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .rev()
        .find_map(|triangle| sample_triangle(mesh, triangle, at))
}

/// Uniform 2D grid index over triangle AABBs storing indices in strictly descending draw order so
/// repeated sampling matches [`mesh_sample`] bit-for-bit without scanning the whole mesh.
struct MeshSampler<'a> {
    mesh: &'a Mesh,
    triangles: &'a [[i32; 3]],
    min: [f32; 2],
    inv_cell: [f32; 2],
    grid: [usize; 2],
    cells: Vec<Vec<u32>>,
}

impl<'a> MeshSampler<'a> {
    fn new(mesh: &'a Mesh) -> Self {
        let triangles = mesh.indices.as_chunks::<3>().0;
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        for triangle in triangles {
            for &idx in triangle {
                let p = mesh.corners[idx as usize].at;
                min[0] = min[0].min(p[0]);
                min[1] = min[1].min(p[1]);
                max[0] = max[0].max(p[0]);
                max[1] = max[1].max(p[1]);
            }
        }
        let span = [max[0] - min[0], max[1] - min[1]];
        if triangles.is_empty()
            || !min[0].is_finite()
            || !min[1].is_finite()
            || !span[0].is_finite()
            || !span[1].is_finite()
            || span[0] <= 0.0
            || span[1] <= 0.0
        {
            let all = (0..triangles.len() as u32).rev().collect();
            return Self {
                mesh,
                triangles,
                min: [0.0; 2],
                inv_cell: [0.0; 2],
                grid: [1, 1],
                cells: vec![all],
            };
        }
        let dim = ((triangles.len() as f32 / 2.0).sqrt().ceil() as usize).clamp(1, 64);
        let grid = [dim, dim];
        let inv_cell = [grid[0] as f32 / span[0], grid[1] as f32 / span[1]];
        if !inv_cell[0].is_finite() || !inv_cell[1].is_finite() {
            let all = (0..triangles.len() as u32).rev().collect();
            return Self {
                mesh,
                triangles,
                min: [0.0; 2],
                inv_cell: [0.0; 2],
                grid: [1, 1],
                cells: vec![all],
            };
        }
        let mut cells = vec![Vec::new(); grid[0] * grid[1]];
        // Walk triangles in reverse draw order so every cell list stays strictly descending.
        for (tri_idx, triangle) in triangles.iter().enumerate().rev() {
            let [a, b, c] = triangle.map(|i| mesh.corners[i as usize].at);
            let tmin = [a[0].min(b[0]).min(c[0]), a[1].min(b[1]).min(c[1])];
            let tmax = [a[0].max(b[0]).max(c[0]), a[1].max(b[1]).max(c[1])];
            // Expand by the barycentric -1e-5 tolerance (bounded by max triangle altitude <= w + h)
            // plus float rounding slack so points near an edge always visit the triangle.
            let scale = (tmax[0] - tmin[0]) + (tmax[1] - tmin[1]);
            let margin = 2e-5 * scale.max(1.0)
                + 1e-5
                    * tmin[0]
                        .abs()
                        .max(tmax[0].abs())
                        .max(tmin[1].abs())
                        .max(tmax[1].abs());
            let x0 = (((tmin[0] - margin) - min[0]) * inv_cell[0])
                .floor()
                .clamp(0.0, (grid[0] - 1) as f32) as usize;
            let x1 = (((tmax[0] + margin) - min[0]) * inv_cell[0])
                .floor()
                .clamp(0.0, (grid[0] - 1) as f32) as usize;
            let y0 = (((tmin[1] - margin) - min[1]) * inv_cell[1])
                .floor()
                .clamp(0.0, (grid[1] - 1) as f32) as usize;
            let y1 = (((tmax[1] + margin) - min[1]) * inv_cell[1])
                .floor()
                .clamp(0.0, (grid[1] - 1) as f32) as usize;
            let tri_u32 = tri_idx as u32;
            for cy in y0..=y1 {
                let row = cy * grid[0];
                for cx in x0..=x1 {
                    cells[row + cx].push(tri_u32);
                }
            }
        }
        Self {
            mesh,
            triangles,
            min,
            inv_cell,
            grid,
            cells,
        }
    }

    fn sample(&self, at: [f32; 2]) -> Option<([f32; 2], f32)> {
        if self.grid == [1, 1] {
            return self.cells[0]
                .iter()
                .find_map(|&idx| sample_triangle(self.mesh, &self.triangles[idx as usize], at));
        }
        let cx = ((at[0] - self.min[0]) * self.inv_cell[0])
            .floor()
            .clamp(0.0, (self.grid[0] - 1) as f32) as usize;
        let cy = ((at[1] - self.min[1]) * self.inv_cell[1])
            .floor()
            .clamp(0.0, (self.grid[1] - 1) as f32) as usize;
        self.cells[cy * self.grid[0] + cx]
            .iter()
            .find_map(|&idx| sample_triangle(self.mesh, &self.triangles[idx as usize], at))
    }
}

fn close(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
}

#[test]
fn the_shader_bytes_hold_each_cell_where_the_shaders_look() {
    for (width, height) in [(1, 1), (7, 3), (32, 2), (33, 5), (100, 9), (2048, 2)] {
        let mask = mask(width, height, |x, y| {
            (x * 7 + y * 3) % 5 == 0 || x == width - 1
        });
        let (row, bytes) = mask_bytes(&mask);
        assert_eq!(row, Mask::stride(width) * 4);
        assert_eq!(bytes.len(), row * usize::from(height));
        for y in 0..height {
            for x in 0..width {
                let byte = bytes[usize::from(y) * row + usize::from(x >> 3)];
                assert_eq!(
                    byte >> (x & 7) & 1 != 0,
                    mask.get(x, y),
                    "cell {x},{y} of {width}x{height}"
                );
            }
        }
    }
}

#[test]
fn row_runs_find_every_run_and_stop_at_the_width() {
    let mut runs = Vec::new();
    // Bits past the width are set in the word: they are not cells.
    row_runs(&[0b1110_0110 | 0xFFFF_0000], 12, &mut runs);
    assert_eq!(runs, [(1, 2), (5, 3)]);
    row_runs(&[u32::MAX, 1], 33, &mut runs);
    assert_eq!(runs, [(0, 33)], "a run across words");
    row_runs(&[1 << 31, 0b10], 64, &mut runs);
    assert_eq!(runs, [(31, 1), (33, 1)]);
    row_runs(&[0, 0], 64, &mut runs);
    assert!(runs.is_empty());
}

#[test]
fn cell_rects_cover_exactly_the_set_cells_and_merge_down_the_rows() {
    type Shape = (u16, u16, fn(u16, u16) -> bool);
    let shapes: [Shape; 4] = [
        (8, 6, |x, y| (2..5).contains(&x) && (1..4).contains(&y)),
        (40, 10, |x, y| x < 3 || (x >= 30 && y >= 8)),
        (33, 7, |x, y| (x + y) % 2 == 0),
        (64, 64, |x, y| (x / 5 + y / 3) % 3 == 0),
    ];
    for (width, height, set) in shapes {
        let mask = mask(width, height, set);
        let rects = cell_rects(&mask);
        let mut drawn = Mask::new(1, width, height);
        for r in &rects {
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    assert!(!drawn.get(x, y), "{r:?} overlaps another rectangle");
                    drawn.set(x, y, true);
                }
            }
        }
        assert_eq!(drawn.words, mask.words, "{width}x{height}");
    }
    let block = mask(8, 6, |x, y| (2..5).contains(&x) && (1..4).contains(&y));
    assert_eq!(
        cell_rects(&block),
        [CellRect {
            x: 2,
            y: 1,
            w: 3,
            h: 3
        }],
        "a block is one rectangle"
    );
}

#[test]
fn hud_areas_are_fractions_and_a_fine_mask_is_drawn_coarser_but_whole() {
    let corner = mask(10, 5, |x, y| x >= 8 && y == 0);
    assert_eq!(hud_areas(&corner, MAX_HUD_RECTS), [[0.8, 0.0, 1.0, 0.2]]);
    let checker = mask(64, 64, |x, y| (x + y) % 2 == 0);
    let areas = hud_areas(&checker, 100);
    assert!(areas.len() <= 100, "{}", areas.len());
    // Every set cell's centre stays inside some area.
    for y in 0..64u16 {
        for x in 0..64u16 {
            if checker.get(x, y) {
                let c = [(f32::from(x) + 0.5) / 64.0, (f32::from(y) + 0.5) / 64.0];
                assert!(
                    areas
                        .iter()
                        .any(|a| c[0] >= a[0] && c[0] <= a[2] && c[1] >= a[1] && c[1] <= a[3]),
                    "cell {x},{y}"
                );
            }
        }
    }
    assert!(hud_areas(&Mask::default(), MAX_HUD_RECTS).is_empty());
}

#[test]
fn the_mesh_samples_and_darkens_where_the_shaders_do() {
    // A HUD in a corner, one in the middle and one on the left edge, whose ghosts the shifts
    // bring in beside them, mirrored too.
    let hud = mask(10, 10, |x, y| {
        (x >= 7 && y >= 8)
            || ((4..6).contains(&x) && (3..5).contains(&y))
            || (x == 0 && (2..4).contains(&y))
    });
    let hud = Arc::new(Hud::new(Arc::new(hud)));
    let mut mesh = Mesh::default();
    // Past one edge, past two (both darkening in a corner, alike along a slanted line), past
    // the darkening, and past a whole picture.
    let shifts = [
        [0.1, 0.0],
        [-0.05, 0.2],
        [0.3, -0.3],
        [-1.5, 0.0],
        [0.05, 0.03],
        [-0.06, -0.02],
        [0.12, -0.1],
        [0.02, 0.07],
    ];
    // No darkening, the default and the darkest fill; the triangles draw no probe.
    for (shift, strength) in shifts
        .into_iter()
        .flat_map(|shift| [0.0, 0.9, 1.0].map(|strength| (shift, strength)))
    {
        for with_hud in [false, true] {
            let draw = WarpDraw {
                shift,
                hud: with_hud.then(|| hud.clone()),
                v2: fill_row(strength, 0.0),
                ..WarpDraw::default()
            };
            let v2 = draw.v2_row();
            mesh.build(
                draw.shift,
                draw.lens,
                [v2[2], v2[3]],
                draw.mask().map_or(&[][..], |hud| hud.areas()),
                Fill::of(v2),
            );
            // The smoothstep is drawn as `RAMP_CUTS` straight pieces.
            let sampler = MeshSampler::new(&mesh);
            let slack = 1e-4 + 0.0125 * strength;
            // Off every multiple of 0.01, where the shifted cells' edges are.
            for j in 0..50 {
                for i in 0..50 {
                    let at = [(i as f32 + 0.37) / 50.0, (j as f32 + 0.37) / 50.0];
                    let (uv, fade) = sampler
                        .sample(at)
                        .expect("the triangles cover the destination");
                    let (want_uv, want_fade) = sample_at(&draw, at);
                    assert!(
                        close(uv, want_uv) && (fade - want_fade).abs() < slack,
                        "{shift:?} {strength} hud {with_hud} at {at:?}: {uv:?} {fade}, not {want_uv:?} {want_fade}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_mesh_turns_a_picture_through_a_lens_as_the_shaders_do() {
    use nightjar_core::frame_warp::{lens_homography, lens_terms};
    let hud = mask(10, 10, |x, y| {
        (x >= 7 && y >= 8)
            || ((4..6).contains(&x) && (3..5).contains(&y))
            || (x == 0 && (2..4).contains(&y))
    });
    let hud = Arc::new(Hud::new(Arc::new(hud)));
    let mut mesh = Mesh::default();
    // Turns of a 1920x1080 picture, in pixels at its centre, through lenses of 60 to 110
    // degrees: small, both ways at once (with exact yaw-pitch cross coupling), pure roll cross
    // terms at zero shift, and far past what a stream shifts by; then terms no host sends, which
    // put part of the picture level with the camera (the least depth).
    let size = (1920u16, 1080u16);
    let mut draws: Vec<([f32; 2], [f32; 4], [f32; 2])> = [
        ([4.0, 0.0], 0.0, 960.0),
        ([-60.0, 25.0], 0.0, 960.0),
        ([35.0, -70.0], 0.0, 1662.8),
        ([150.0, 90.0], 0.0, 672.2),
        ([-260.0, 0.0], 0.0, 960.0),
        ([0.0, 0.0], 0.05, 960.0),
    ]
    .map(|(pixels, roll, focal)| {
        let (pixels, lens, cross) = lens_homography(pixels, roll, focal, size);
        (
            [pixels[0] / f32::from(size.0), pixels[1] / f32::from(size.1)],
            lens,
            cross,
        )
    })
    .to_vec();
    draws.push(([0.05, -0.02], [-1.7, 0.4, 1.01, 1.3], [0.0, 0.0]));
    for (shift, lens, cross) in draws {
        for with_hud in [false, true] {
            let draw = WarpDraw {
                shift,
                lens,
                hud: with_hud.then(|| hud.clone()),
                v2: [0.9, 0.0, cross[0], cross[1]],
            };
            assert!(!draw.is_identity(), "{shift:?} {lens:?} {cross:?}");
            let v2 = draw.v2_row();
            mesh.build(
                draw.shift,
                draw.lens,
                [v2[2], v2[3]],
                draw.mask().map_or(&[][..], |hud| hud.areas()),
                Fill::of(v2),
            );
            // What the cells' chords may be off by (`lens_cells`), across a cell's diagonal
            // and over a triangle: `LENS_ERROR` unless the turn takes more cells than drawn.
            let sampler = MeshSampler::new(&mesh);
            let cells = lens_cells(shift, lens, cross) as f32;
            let slack =
                4.0 * (lens_bend(shift, lens, cross) / (8.0 * cells * cells)).max(LENS_ERROR);
            let mut compared = 0;
            for j in 0..60 {
                for i in 0..60 {
                    let at = [(i as f32 + 0.37) / 60.0, (j as f32 + 0.37) / 60.0];
                    let (want_uv, want_fade) = sample_at(&draw, at);
                    // On the HUD's outline a point is on one side or the other of it, and what
                    // it samples jumps: not there.
                    let steady = [[-2e-3, 0.0], [2e-3, 0.0], [0.0, -2e-3], [0.0, 2e-3]]
                        .iter()
                        .all(|d| {
                            let (near, _) = sample_at(&draw, [at[0] + d[0], at[1] + d[1]]);
                            (near[0] - want_uv[0]).abs() < 0.02
                                && (near[1] - want_uv[1]).abs() < 0.02
                        });
                    if !steady {
                        continue;
                    }
                    compared += 1;
                    let (uv, fade) = sampler
                        .sample(at)
                        .expect("the triangles cover the destination");
                    // The fill darkens by up to 90% over 8% of the picture, at most 17 times as fast
                    // as it moves, along a smoothstep drawn as `RAMP_CUTS` straight pieces.
                    let dark = 20.0 * slack + 0.0125;
                    assert!(
                        (uv[0] - want_uv[0]).abs() < slack
                            && (uv[1] - want_uv[1]).abs() < slack
                            && (fade - want_fade).abs() < dark,
                        "{shift:?} {lens:?} {cross:?} hud {with_hud} at {at:?}: {uv:?} {fade}, not {want_uv:?} {want_fade} within {slack}"
                    );
                }
            }
            assert!(
                compared > 3000,
                "{shift:?} {lens:?} {cross:?}: only {compared} points compared"
            );
        }
    }
    // A small turn takes few cells, a wide one more, and never more than the most.
    assert_eq!(lens_cells([0.0, 0.0], FLAT, [0.0, 0.0]), 4);
    let small = lens_terms([4.0, 0.0], 960.0, size);
    let wide = lens_terms([150.0, 90.0], 672.2, size);
    let cells = |(pixels, lens): ([f32; 2], [f32; 4])| {
        lens_cells([pixels[0] / 1920.0, pixels[1] / 1080.0], lens, [0.0, 0.0])
    };
    assert!(
        cells(small) < 12 && cells(wide) > 24,
        "{} {}",
        cells(small),
        cells(wide)
    );
    assert_eq!(
        lens_cells([0.0, 0.0], [f32::NAN, 0.0, 1.0, 1.0], [0.0, 0.0]),
        MAX_LENS_CELLS
    );
    assert_eq!(
        lens_cells([0.1, 0.0], [-3.0, 3.0, 1.0, 1.0], [0.0, 0.0]),
        MAX_LENS_CELLS
    );
}

#[test]
fn mesh_sampler_matches_linear_reverse_scan_bit_for_bit() {
    let hud = mask(12, 12, |x, y| {
        (x >= 8 && y >= 9)
            || ((4..7).contains(&x) && (3..6).contains(&y))
            || (x == 0 && (2..5).contains(&y))
    });
    let hud = Arc::new(Hud::new(Arc::new(hud)));
    let mut mesh = Mesh::default();
    let v2 = [0.9, 0.0, -0.02, 0.015];
    mesh.build(
        [0.07, -0.04],
        [0.18, -0.11, 1.02, 0.99],
        [v2[2], v2[3]],
        hud.areas(),
        Fill::of(v2),
    );
    let sampler = MeshSampler::new(&mesh);
    let bits = |r: Option<([f32; 2], f32)>| {
        r.map(|(uv, f)| (uv[0].to_bits(), uv[1].to_bits(), f.to_bits()))
    };

    // Grid sweep including exact borders, corners, and points slightly outside [0, 1].
    for j in -1..=25 {
        for i in -1..=25 {
            let at = [i as f32 / 24.0, j as f32 / 24.0];
            assert_eq!(
                bits(sampler.sample(at)),
                bits(mesh_sample(&mesh, at)),
                "parity mismatch at {at:?}"
            );
        }
    }
    // Check explicit overlapping triangles where draw order matters, including near-edge tolerance.
    let mut overlap = Mesh::default();
    overlap.corners = vec![
        Corner {
            at: [0.0, 0.0],
            uv: [0.1, 0.2],
            fade: 0.4,
        },
        Corner {
            at: [1.0, 0.0],
            uv: [0.3, 0.2],
            fade: 0.5,
        },
        Corner {
            at: [0.0, 1.0],
            uv: [0.1, 0.4],
            fade: 0.6,
        },
        Corner {
            at: [0.2, 0.2],
            uv: [0.7, 0.8],
            fade: 0.9,
        },
        Corner {
            at: [0.8, 0.2],
            uv: [0.9, 0.8],
            fade: 0.8,
        },
        Corner {
            at: [0.5, 0.7],
            uv: [0.6, 0.5],
            fade: 0.7,
        },
    ];
    overlap.indices = vec![0, 1, 2, 3, 4, 5];
    let overlap_sampler = MeshSampler::new(&overlap);
    for at in [
        [0.1, 0.1],
        [0.4, 0.3],
        [0.5, 0.2 - 1e-6],
        [0.2, 0.2],
        [0.9, 0.9],
        [-1e-6, 0.5],
    ] {
        assert_eq!(
            bits(overlap_sampler.sample(at)),
            bits(mesh_sample(&overlap, at)),
            "overlap parity mismatch at {at:?}"
        );
    }
}

#[test]
fn a_point_whose_shifted_source_is_hud_takes_the_scene_beside_it_or_itself() {
    // A HUD on cell (5, 5) of 10x10; turning right by 0.2 would draw it again at x 0.7..0.8.
    let hud = Arc::new(Hud::new(Arc::new(mask(10, 10, |x, y| x == 5 && y == 5))));
    let draw = WarpDraw {
        shift: [0.2, 0.0],
        hud: Some(hud),
        v2: fill_row(0.9, 0.0),
        ..WarpDraw::default()
    };
    assert_eq!(
        sample_at(&draw, [0.75, 0.55]),
        ([0.75, 0.55], 1.0),
        "the scene, not the HUD again"
    );
    assert_eq!(
        sample_at(&draw, [0.55, 0.55]),
        ([0.55, 0.55], 1.0),
        "the HUD in place"
    );
    let (uv, fade) = sample_at(&draw, [0.65, 0.55]);
    assert!(
        close(uv, [0.45, 0.55]) && fade == 1.0,
        "the rest shifts: {uv:?} {fade}"
    );
    // Reaching two cells, the probe takes the scene a cell back along the shift instead.
    let probing = WarpDraw {
        v2: fill_row(0.9, 2.0),
        ..draw.clone()
    };
    let (uv, fade) = sample_at(&probing, [0.75, 0.55]);
    assert!(
        close(uv, [0.45, 0.55]) && fade == 1.0,
        "the scene beside the HUD: {uv:?} {fade}"
    );
    // On the left edge, turning right by 0.15: x 0.2 would sample the HUD at x 0.05, and x 0.12
    // the HUD reflected in the edge fill, at x 0.0075 (and darkened); the probe meets it too.
    let edge_hud = Arc::new(Hud::new(Arc::new(mask(10, 10, |x, y| x == 0 && y == 5))));
    let draw = WarpDraw {
        shift: [0.15, 0.0],
        hud: Some(edge_hud),
        v2: fill_row(0.9, 2.0),
        ..WarpDraw::default()
    };
    assert_eq!(sample_at(&draw, [0.2, 0.55]), ([0.2, 0.55], 1.0));
    assert_eq!(
        sample_at(&draw, [0.12, 0.55]),
        ([0.12, 0.55], 1.0),
        "nor the reflected HUD"
    );
    // The SDL renderer path's triangles draw the same (they never probe).
    let mut mesh = Mesh::default();
    let v2 = draw.v2_row();
    mesh.build(
        draw.shift,
        draw.lens,
        [v2[2], v2[3]],
        draw.mask().unwrap().areas(),
        Fill::of(v2),
    );
    for at in [[0.2, 0.55], [0.12, 0.55]] {
        let (uv, fade) = mesh_sample(&mesh, at).unwrap();
        assert!(
            close(uv, at) && (fade - 1.0).abs() < 1e-6,
            "{at:?}: {uv:?} {fade}"
        );
    }
}

#[test]
fn the_edge_fill_squeezes_a_reflection_and_darkens_it_along_a_smoothstep() {
    // Turning right by a tenth of the picture at strength 0.9: its left tenth shows the picture's
    // first fortieth squeezed back from the edge, not a mirror of its first tenth.
    let draw = WarpDraw {
        shift: [0.1, 0.0],
        v2: fill_row(0.9, 0.0),
        ..WarpDraw::default()
    };
    let (uv, fade) = sample_at(&draw, [0.02, 0.5]);
    assert!(
        close(uv, [0.02, 0.5]) && (fade - 0.1).abs() < 1e-6,
        "{uv:?} {fade}"
    );
    let (uv, fade) = sample_at(&draw, [0.07, 0.5]);
    let d: f32 = 0.375;
    assert!(
        close(uv, [0.0075, 0.5]) && (fade - (1.0 - 0.9 * d * d * (3.0 - 2.0 * d))).abs() < 1e-6,
        "{uv:?} {fade}"
    );
    assert_eq!(
        sample_at(&draw, [0.5, 0.5]).1,
        1.0,
        "the picture itself as it is"
    );
    assert_eq!(
        sample_at(
            &WarpDraw {
                v2: fill_row(0.0, 0.0),
                ..draw
            },
            [0.02, 0.5]
        )
        .1,
        1.0,
        "strength 0 does not darken"
    );
}

#[test]
fn the_geometry_maps_the_source_rectangle_as_sdl_does() {
    let mut mesh = Mesh::default();
    mesh.build([0.0, 0.0], FLAT, [0.0, 0.0], &[], Fill { strength: 0.9 });
    let whole = |x: f32, y: f32| Corner {
        at: [x, y],
        uv: [x, y],
        fade: 1.0,
    };
    assert_eq!(
        mesh.corners,
        [
            whole(0.0, 0.0),
            whole(1.0, 0.0),
            whole(1.0, 1.0),
            whole(0.0, 1.0)
        ],
        "no shift is one quad"
    );
    // A 1920x1080 picture in a 1920x1088 texture, drawn half size at (10, 20).
    let source = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 1919.5,
        h: 1079.5,
    };
    let destination = SDL_FRect {
        x: 10.0,
        y: 20.0,
        w: 960.0,
        h: 540.0,
    };
    let (vertices, indices) = mesh.geometry(source, (1920.0, 1088.0), destination);
    assert_eq!(indices, [0, 1, 2, 0, 2, 3]);
    let corners: Vec<_> = vertices
        .iter()
        .map(|v| {
            (
                v.position.x,
                v.position.y,
                v.tex_coord.x,
                v.tex_coord.y,
                v.color.r,
            )
        })
        .collect();
    assert_eq!(
        corners,
        [
            (10.0, 20.0, 0.0, 0.0, 1.0),
            (970.0, 20.0, 1919.5 / 1920.0, 0.0, 1.0),
            (970.0, 560.0, 1919.5 / 1920.0, 1079.5 / 1088.0, 1.0),
            (10.0, 560.0, 0.0, 1079.5 / 1088.0, 1.0),
        ]
    );
}

#[test]
fn a_shifted_present_reuses_the_meshs_buffers() {
    let areas = hud_areas(&mask(64, 36, |x, y| (x + y) % 3 == 0), MAX_HUD_RECTS);
    let mut mesh = Mesh::default();
    let source = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 64.0,
        h: 36.0,
    };
    // How many triangles a shift takes varies with where the HUD's ghosts fall: the buffers
    // grow to the most once. Through a lens too.
    let shifts = [
        ([0.05, -0.03], FLAT, [0.0, 0.0]),
        ([0.04, -0.02], [0.1, -0.04, 1.0, 1.01], [0.0, -0.004]),
        ([-0.01, 0.0], FLAT, [0.0, 0.0]),
    ];
    for (shift, lens, cross) in shifts {
        mesh.build(shift, lens, cross, &areas, Fill { strength: 0.9 });
        mesh.geometry(source, (64.0, 36.0), source);
    }
    let buffers = (
        mesh.corners.as_ptr(),
        mesh.indices.as_ptr(),
        mesh.vertices.as_ptr(),
    );
    for (shift, lens, cross) in shifts {
        mesh.build(shift, lens, cross, &areas, Fill { strength: 0.9 });
        mesh.geometry(source, (64.0, 36.0), source);
        assert_eq!(
            (
                mesh.corners.as_ptr(),
                mesh.indices.as_ptr(),
                mesh.vertices.as_ptr()
            ),
            buffers,
            "{shift:?}"
        );
    }
}

#[test]
fn every_hlsl_presenter_includes_the_one_definition_and_direct3d_gets_it_spliced() {
    for (name, source) in [
        ("direct.hlsl", include_str!("../../direct.hlsl")),
        ("packed444.hlsl", include_str!("../../packed444.hlsl")),
        (
            "planes_direct.hlsl",
            include_str!("../../planes_direct.hlsl"),
        ),
        ("pyrowave.hlsl", include_str!("../../pyrowave.hlsl")),
    ] {
        assert_eq!(
            source.matches("#include \"frame_warp.hlsl\"").count(),
            1,
            "{name}"
        );
        assert!(
            !source.contains("hudMask.Load"),
            "{name} reads the mask itself"
        );
        let spliced = hlsl(source.as_bytes());
        let spliced = std::str::from_utf8(&spliced).unwrap();
        assert!(
            !spliced.contains("#include")
                && spliced.contains("float2 frameWarpEdgeV2(")
                && spliced.contains("bool frameWarpProbe("),
            "{name}"
        );
        assert!(
            crate::stream::frame_warp_v2::rows_end_block(
                &source[source.find("float4 warp;").expect(name)..]
            ),
            "{name} declares the three rows"
        );
    }
    assert!(
        matches!(hlsl(b"float4 x;"), Cow::Borrowed(_)),
        "a shader without it is left alone"
    );
    let twice = hlsl(b"a\n#include \"frame_warp.hlsl\"\nb\n#include \"frame_warp.hlsl\"\nc");
    assert_eq!(
        twice.as_ref(),
        format!("a\n{HLSL}\nb\n{HLSL}\nc").as_bytes()
    );
    // The edge fill and the probe are frame_warp_v2's (`frame_warp_v2::tests`); a point whose
    // shifted source stays on the HUD keeps its place, as `sample_at` does.
    assert!(
        HLSL.contains("if (frameWarpHud(source, size)) {")
            && HLSL.contains(
                "if (!frameWarpProbe(unfilled, source, size, shift, edgeFade)) return q;"
            ),
        "frame_warp.hlsl draws the HUD's ghost"
    );
    // A flat picture is shifted as it was before lenses, and a lens holds the same least depth.
    assert!(
        HLSL.contains("if (frameWarpFlat()) return q - shift;"),
        "frame_warp.hlsl turns a flat picture"
    );
    assert!(
        HLSL.contains(&format!("max(1 + dot(c, warpLens.xy), {MIN_DEPTH})")),
        "frame_warp.hlsl's least depth is not {MIN_DEPTH}"
    );
    assert!(HLSL.contains(&format!(
        "all(warpLens == float4({}, {}, {}, {}))",
        FLAT[0], FLAT[1], FLAT[2], FLAT[3]
    )));
}

#[test]
fn the_warp_row_is_zero_without_a_shift_and_names_the_mask_only_when_bound() {
    let hud = Arc::new(Hud::new(Arc::new(mask(64, 36, |x, _| x == 0))));
    let still = WarpDraw {
        shift: [0.0, 0.0],
        lens: [0.1, 0.0, 1.0, 1.01],
        hud: Some(hud.clone()),
        ..WarpDraw::default()
    };
    assert_eq!((still.row(true), still.lens_row()), ([0.0; 4], FLAT));
    assert!(still.mask().is_none(), "no shift binds no mask");
    let draw = WarpDraw {
        shift: [0.01, -0.02],
        hud: Some(hud),
        ..WarpDraw::default()
    };
    assert_eq!(draw.row(true), [0.01, -0.02, 64.0, 36.0]);
    assert_eq!(
        draw.row(false),
        [0.01, -0.02, 0.0, 0.0],
        "a mask that could not be bound is none"
    );
    assert_eq!(draw.lens_row(), FLAT, "a flat picture");
    let inactive = Warp {
        pixels: [0.001, 0.0],
        uv: [0.000_001, 0.0],
        lens: [0.1, 0.0, 1.0, 1.01],
        active: false,
        mask_generation: None,
        ..Warp::default()
    };
    assert!(WarpDraw::of(&inactive, None).is_identity());
    assert_eq!(WarpDraw::of(&inactive, None).lens, FLAT);
    let without_mask = Warp {
        pixels: [5.0, 0.0],
        uv: [0.005, 0.0],
        lens: [0.02, 0.0, 1.0, 1.0001],
        active: true,
        mask_generation: None,
        ..Warp::default()
    };
    assert_eq!(
        WarpDraw::of(&without_mask, None).lens_row(),
        [0.02, 0.0, 1.0, 1.0001],
        "the lens goes to the shaders"
    );
    let held = Arc::new(Hud::new(Arc::new(Mask::new(1, 1, 1))));
    assert!(
        WarpDraw::of(&without_mask, Some(&held)).hud.is_none(),
        "the predictor knows no mask"
    );
}

const TIMING: Timing = Timing {
    residual_shown: None,
    refresh_us: 10_000,
    vsync: false,
    next_picture_us: None,
};

#[test]
fn a_repeat_needs_a_refresh_since_the_last_present_and_a_quarter_pixel() {
    let mut repeat = Repeat::default();
    assert!(
        !repeat.decide(0, [5.0, 0.0], TIMING),
        "nothing presented yet"
    );
    repeat.presented(1_000, [1.0, 1.0]);
    assert_eq!(repeat.due_us(10_000), Some(11_000));
    assert!(
        !repeat.decide(10_999, [9.0, 9.0], TIMING),
        "within a refresh of the last present"
    );
    assert!(
        !repeat.decide(11_000, [1.1, 1.1], TIMING),
        "0.14 px is too little"
    );
    assert_eq!(
        repeat.due_us(10_000),
        Some(21_000),
        "the next look is a refresh later"
    );
    assert!(!repeat.decide(15_000, [3.0, 1.0], TIMING));
    assert!(
        repeat.decide(21_000, [1.0, 1.25], TIMING),
        "a quarter pixel goes out"
    );
}

#[test]
fn a_repeat_never_takes_the_next_pictures_refresh() {
    let mut repeat = Repeat::default();
    repeat.presented(0, [0.0, 0.0]);
    let vsync = |next: u64| Timing {
        residual_shown: None,
        refresh_us: 10_000,
        vsync: true,
        next_picture_us: Some(next),
    };
    assert!(
        !repeat.decide(10_000, [2.0, 0.0], vsync(19_000)),
        "the picture comes within a refresh"
    );
    assert_eq!(
        repeat.due_us(10_000),
        Some(24_001),
        "looks again when it is half a refresh late"
    );
    assert!(
        repeat.decide(24_001, [2.0, 0.0], vsync(19_000)),
        "a late picture leaves the refresh to the repeat"
    );
    let mut repeat = Repeat::default();
    repeat.presented(0, [0.0, 0.0]);
    assert!(
        repeat.decide(10_000, [2.0, 0.0], vsync(20_001)),
        "the picture comes after the next refresh"
    );
    // Without V-Sync half a refresh is enough room.
    let mut repeat = Repeat::default();
    repeat.presented(0, [0.0, 0.0]);
    let immediate = Timing {
        vsync: false,
        next_picture_us: Some(16_000),
        ..TIMING
    };
    assert!(repeat.decide(10_000, [2.0, 0.0], immediate));
    let mut repeat = Repeat::default();
    repeat.presented(0, [0.0, 0.0]);
    assert!(!repeat.decide(
        10_000,
        [2.0, 0.0],
        Timing {
            next_picture_us: Some(14_000),
            ..immediate
        }
    ));
}

fn locked_mouse() -> Model {
    Model {
        generation: 1,
        mouse_locked: true,
        picture_width: 1000,
        picture_height: 500,
        mouse_gain: [-0.5, -0.25],
        max_offset: [200.0, 100.0],
        lag_us: 38_000,
        confidence: 0.94,
        ..Model::default()
    }
}

/// A Frame Warp whose frame 5 lacks 40 mouse counts in x: -20 px once its fade is in.
fn moving() -> Arc<FrameWarp> {
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    warp.on_model(locked_mouse());
    warp.note_mouse(100, 40);
    warp.on_tags(&Tags {
        model_generation: 1,
        tags: vec![Tag {
            frame: 5,
            mouse_x: 60,
            mouse_y: 40,
            ..Tag::default()
        }],
    });
    warp
}

#[test]
fn a_repeat_draws_the_shift_it_checked_and_records_it() {
    let warp = moving();
    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&locked_mouse());
    presenter.picture(5, 1_000);
    let start = Instant::now();
    // The fade starts: drawn unshifted.
    presenter.draw_at(start);
    presenter.presented(1_000);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "no shift drawn and no input since: no wake"
    );
    warp.note_mouse(2, 0);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        Some(11_000),
        "locked, with input since: it looks a refresh later"
    );
    // A second on, the fade is in.
    let later = start + std::time::Duration::from_secs(1);
    assert!(
        presenter.repeat_at(11_000, later, TIMING, 100_000),
        "the shift moved 21 px"
    );
    let drawn = presenter.draw_at(later + std::time::Duration::from_secs(1));
    assert!(
        (drawn.shift[0] + 0.021).abs() < 1e-6,
        "the checked shift: {drawn:?}"
    );
    presenter.presented(11_500);
    assert!(
        !presenter.repeat_at(21_500, later, TIMING, 100_000),
        "nothing moved since"
    );
    warp.note_mouse(10, 0);
    assert!(
        !presenter.repeat_at(
            31_500,
            later,
            Timing {
                next_picture_us: Some(33_000),
                ..TIMING
            },
            100_000
        ),
        "a picture waiting within half a refresh takes it"
    );
    assert!(
        presenter.repeat_at(38_501, later, TIMING, 100_000),
        "the 5 px it moved go out once no picture is that close"
    );
}

#[test]
fn repeat_latches_input_after_the_decision_and_only_counts_the_draw() {
    let warp = moving();
    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&locked_mouse());
    presenter.picture(5, 1_000);
    let start = Instant::now();
    presenter.draw_at(start);
    presenter.presented(1_000);
    warp.note_mouse(2, 0);
    let later = start + Duration::from_secs(1);
    let before = warp.status().warped;
    assert!(presenter.repeat_at(11_000, later, TIMING, 100_000));
    assert_eq!(warp.status().warped, before);
    // Arrived while waiting to draw the repeat.
    warp.note_mouse(10, 0);
    let drawn = presenter.draw_at(later + Duration::from_millis(1));
    assert!((drawn.shift[0] + 0.026).abs() < 1e-6);
    assert_eq!(warp.status().warped, before + 1);
    presenter.presented(11_500);
    assert_eq!(presenter.presented_seq, warp.input_seq());
}

#[test]
fn an_idle_locked_stream_wakes_only_for_input_a_held_stick_or_a_drawn_shift() {
    // Locked on both, nothing in flight: frame 5 reflects every count and packet sent.
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    warp.on_model(Model {
        stick_locked: true,
        stick_gain: [-900.0, 400.0],
        stick_deadzone: 0.2,
        ..locked_mouse()
    });
    warp.note_controller(0, (0, 0));
    warp.on_tags(&Tags {
        model_generation: 1,
        tags: vec![Tag {
            frame: 5,
            controller_seq: 1,
            controller_held_us: 0,
            ..Tag::default()
        }],
    });
    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&warp.status().model.unwrap());
    presenter.picture(5, 1_000);
    let start = Instant::now();
    presenter.draw_at(start);
    presenter.presented(1_000);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "idle: the loop sleeps"
    );
    warp.note_controller(0, (2000, 0));
    assert_eq!(
        presenter.repeat_due_us(10_000),
        Some(11_000),
        "a packet since the present"
    );
    presenter.draw_at(start);
    presenter.presented(2_000);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "drawn with it, and the stick rests in its dead zone"
    );
    warp.note_controller(0, (20000, 0));
    presenter.draw_at(start);
    presenter.presented(3_000);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        Some(13_000),
        "a held stick turns on every refresh"
    );
    presenter.model(&Model::default());
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "unlocked, with nothing drawn shifted"
    );
    presenter.repeat.presented(3_000, [4.0, 0.0]);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        Some(13_000),
        "a drawn shift fades out"
    );
}

#[test]
fn sub_step_non_identity_redraws_identity_once_when_inactive_and_stationary_disarms_until_input() {
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    let model = Model {
        mouse_gain: [-0.1, 0.0],
        ..locked_mouse()
    };
    warp.on_model(model);
    warp.note_mouse(1, 0);
    warp.on_tags(&Tags {
        model_generation: 1,
        tags: vec![Tag {
            frame: 5,
            mouse_x: 0,
            mouse_y: 0,
            ..Tag::default()
        }],
    });

    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&model);
    presenter.picture(5, 1_000);
    let start = Instant::now();
    // Advance past fade-in so frame 5 draws a sub-step 0.1 px non-identity shift.
    presenter.draw_at(start);
    let settled = start + std::time::Duration::from_secs(1);
    let drawn = presenter.draw_at(settled);
    assert!(
        (drawn.shift[0] + 0.0001).abs() < 1e-6,
        "expected -0.1 px shift on 1000 px width: {drawn:?}"
    );
    presenter.presented(1_000);
    assert_eq!(presenter.repeat.last_pixels(), [-0.1, 0.0]);

    // While stationary at -0.1 px, one repeat check observes no change and disarms repeat wakes.
    assert!(!presenter.repeat_at(11_000, settled, TIMING, 100_000));
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "stationary non-zero shift must disarm repeat wakes until state or input changes"
    );

    // Unlock the model and let fade-out reach inactive: must permit ONE final identity redraw
    // clearing the held 0.1 px displacement even though 0.1 < REPEAT_STEP (0.25).
    warp.on_model(Model::default());
    presenter.model(&Model::default());
    let faded_out = settled + std::time::Duration::from_secs(2);
    assert!(
        presenter.repeat_due_us(10_000).is_some(),
        "unlock must re-arm repeat wake to fade out"
    );
    assert!(
        presenter.repeat_at(21_000, faded_out, TIMING, 100_000),
        "returning from 0.1 px to inactive identity must trigger one final redraw"
    );
    let identity = presenter.draw_at(faded_out);
    assert_eq!(
        identity.shift,
        [0.0, 0.0],
        "final redraw clears 0.1 px shift"
    );
    presenter.presented(21_500);
    assert_eq!(
        presenter.repeat_due_us(10_000),
        None,
        "after identity redraw, repeat wakes stay disarmed until new input arrives"
    );

    // Re-locking and sending new input immediately re-arms via input_seq check.
    warp.on_model(model);
    presenter.model(&model);
    assert_eq!(presenter.repeat_due_us(10_000), None);
    warp.note_mouse(5, 0);
    assert!(
        presenter.repeat_due_us(10_000).is_some(),
        "new input must re-arm repeat wakes via input_seq"
    );
}

#[test]
fn the_model_logs_lock_and_unlock_once_each() {
    let mut presenter = Presenter::new(FrameWarp::new(Some(0), MASK_EDGE));
    assert_eq!(
        presenter.model(&Model::default()),
        None,
        "learning from the start"
    );
    assert_eq!(
        presenter.model(&locked_mouse()).as_deref(),
        Some("nightjar: Frame Warp: locked (0.50 px/count), the picture follows the input")
    );
    assert_eq!(presenter.model(&locked_mouse()), None);
    assert_eq!(
        presenter.model(&Model::default()).as_deref(),
        Some("nightjar: Frame Warp: unlocked, learning again")
    );
}

#[test]
fn the_overlay_line_says_what_locked_and_how_far_it_shifts() {
    assert_eq!(status_line(Wording::English, None), "not offered by the PC");
    assert_eq!(
        status_line(Wording::English, Some(&Status::default())),
        "learning"
    );
    let fitting = Status {
        model: Some(Model {
            confidence: 0.42,
            ..Model::default()
        }),
        ..Status::default()
    };
    assert_eq!(
        status_line(Wording::English, Some(&fitting)),
        "learning (42% fit)"
    );
    // The host sure of the camera (`frame_warp_v2::tests` has the rest of what it says).
    let v2 = nightjar_core::frame_warp_v2::Status {
        confidence: 1.0,
        ..Default::default()
    };
    let mouse = Status {
        model: Some(Model {
            mouse_gain: [0.94, -0.5],
            ..locked_mouse()
        }),
        pixels: [12.0, 0.0],
        peak: 41.0,
        v2,
        ..Status::default()
    };
    assert_eq!(
        status_line(Wording::English, Some(&mouse)),
        "locked 0.94 px/count, 100% sure, lag 38 ms, shift 12 px (peak 41)"
    );
    let both = Status {
        model: Some(Model {
            stick_locked: true,
            stick_gain: [-900.0, 400.0],
            ..locked_mouse()
        }),
        pixels: [3.0, 4.0],
        peak: 5.0,
        mask_cells: 120,
        v2,
        ..Status::default()
    };
    assert_eq!(
        status_line(Wording::English, Some(&both)),
        "locked 0.50 px/count, 900 px/s, 100% sure, lag 38 ms, shift 5 px (peak 5), HUD 120 cells"
    );
    let lens = Status {
        model: Some(Model {
            focal: 500.0,
            ..locked_mouse()
        }),
        v2,
        ..Status::default()
    };
    assert_eq!(
        status_line(Wording::English, Some(&lens)),
        "locked 0.50 px/count, 90 degree lens, 100% sure, lag 38 ms, shift 0 px (peak 0)"
    );
}

#[test]
fn the_notice_is_said_once_per_pc_until_frame_warp_runs_there() {
    let mut pc = HostRecord::default();
    let text = "This PC doesn’t offer Frame Warp, so Nightjar streams without it.";
    assert_eq!(
        frame_warp_notice(&mut pc, false, Refusal::NotOffered),
        (Some(text.to_owned()), true),
        "the first time"
    );
    assert_eq!(
        frame_warp_notice(&mut pc, false, Refusal::NotOffered),
        (None, false),
        "then not again"
    );
    assert_eq!(
        frame_warp_notice(&mut pc, false, Refusal::None),
        (None, false),
        "the setting off changes nothing"
    );
    assert_eq!(
        frame_warp_notice(&mut pc, true, Refusal::None),
        (None, true),
        "it runs there now"
    );
    assert_eq!(
        frame_warp_notice(&mut pc, true, Refusal::None),
        (None, false)
    );
    assert_eq!(
        frame_warp_notice(&mut pc, false, Refusal::NotOffered),
        (Some(text.to_owned()), true),
        "and is said again once it is gone"
    );
}

#[test]
fn the_hlsl_include_is_pasted_in_place_and_other_sources_stay_borrowed() {
    let plain = b"float4 main() : SV_Target { return 0; }";
    assert!(matches!(hlsl(plain), Cow::Borrowed(_)));
    let source = b"a\n#include \"frame_warp.hlsl\"\nb\n#include \"frame_warp.hlsl\"\nc";
    let pasted = hlsl(source);
    let expected = format!("a\n{HLSL}\nb\n{HLSL}\nc");
    assert_eq!(&*pasted, expected.as_bytes());
}

#[test]
fn panel_orientation_is_relative_to_the_natural_direction() {
    use sdl3_sys::everything::SDL_DisplayOrientation as O;
    assert_eq!(rotation(O::PORTRAIT, O::LANDSCAPE), Some(1));
    assert_eq!(rotation(O::LANDSCAPE, O::PORTRAIT), Some(3));
    assert_eq!(rotation(O::LANDSCAPE, O::LANDSCAPE_FLIPPED), Some(2));
    assert_eq!(rotation(O::LANDSCAPE, O::LANDSCAPE), Some(0));
    assert_eq!(rotation(O::UNKNOWN, O::LANDSCAPE), None);
    assert_eq!(rotation(O::PORTRAIT, O::UNKNOWN), None);
    assert_eq!(
        Presenter::scanout_lead_for_refresh(f32::NAN),
        Duration::ZERO
    );
    assert_eq!(Presenter::scanout_lead_for_refresh(0.0), Duration::ZERO);
}

#[test]
fn presenter_applies_consistent_scanout_lead_across_draw_repeat_and_raced_slices() {
    // 60 Hz display -> half refresh is 8.33 ms, capped at 8 ms; 120 Hz -> 4.166 ms.
    assert_eq!(
        Presenter::scanout_lead_for_refresh(60.0),
        MAX_DESKTOP_SCANOUT_LEAD
    );
    assert_eq!(
        Presenter::scanout_lead_for_refresh(120.0),
        Duration::from_micros(4_166)
    );

    // Locked stick turning at -1000 px/s.
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    let stick_model = Model {
        mouse_locked: false,
        stick_locked: true,
        stick_gain: [-1000.0, 0.0],
        stick_deadzone: 0.0,
        stick_exponent: 1.0,
        ..locked_mouse()
    };
    warp.on_model(stick_model);
    warp.note_controller(0, (32767, 0));
    warp.on_tags(&Tags {
        model_generation: 1,
        tags: vec![
            Tag {
                frame: 5,
                controller_seq: 1,
                controller_held_us: 0,
                ..Tag::default()
            },
            Tag {
                frame: 6,
                controller_seq: 1,
                controller_held_us: 0,
                ..Tag::default()
            },
        ],
    });
    // Settle the fade to weight == 1.0 using two forward timestamps.
    let t0 = Instant::now();
    let _ = warp.warp_at(5, t0);
    let _ = warp.warp_at(5, t0 + Duration::from_millis(200));

    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&stick_model);
    presenter.set_refresh_hz(60.0);
    presenter.scanout.rotation = Some(0);
    assert_eq!(presenter.scanout_lead(), Duration::from_millis(8));
    presenter.picture(5, 1_000);

    // Normal draw predicts forward by 8 ms (~ -8 px => uv.x <= -0.007).
    let drawn = presenter.draw();
    assert!((drawn.v2[2] - 0.008).abs() < 1e-5, "edge timing {drawn:?}");
    assert!(
        drawn.shift[0] <= -0.007,
        "normal draw must include 8 ms scanout lead: {drawn:?}"
    );
    presenter.presented(1_000);

    // Repeat immediately at the next refresh: uses the same 8 ms lead so it never jumps back toward 0.
    if presenter.repeat_now(20_000, TIMING, 100_000) {
        let repeated = presenter.draw();
        assert!(
            repeated.shift[0] <= drawn.shift[0] + 1e-4,
            "repeat must not jump backwards relative to draw: {repeated:?} vs {drawn:?}"
        );
    }
}

#[test]
fn a_turn_stopping_along_the_panel_scan_redraws_with_the_same_centre() {
    let mut repeat = Repeat::default();
    repeat.presented(0, [0.0, 4.0]);
    repeat.last_diagonal = [0.0, 0.008];
    assert_eq!(
        repeat.decide_outcome(10_000, [0.0, 4.0], [0.0; 2], [0.0; 2], false, TIMING),
        RepeatDecision::Redraw
    );
}

#[test]
fn repeat_tracks_homography_cross_terms_and_clears_stale_deferral_on_fresh_present() {
    let mut repeat = Repeat::default();
    repeat.presented_with_cross(0, [0.0, 0.0], [0.0, 0.0]);
    // Pure cross-term change (>= REPEAT_CROSS) triggers a repeat even with zero centre shift.
    assert!(!repeat.decide_with_cross(10_000, [0.0, 0.0], [5e-5, 0.0], TIMING));
    assert!(repeat.decide_with_cross(20_000, [0.0, 0.0], [1e-4, 0.0], TIMING));

    // A late-picture guard deferred checks to 25_001; a fresh present at 12_000 must clear that
    // stale deferral so the new picture is eligible at 12_000 + refresh (22_000), not 25_001.
    let vsync_next = Timing {
        residual_shown: None,
        refresh_us: 10_000,
        vsync: true,
        next_picture_us: Some(20_000),
    };
    repeat.presented(1_000, [0.0, 0.0]);
    assert!(!repeat.decide(11_000, [5.0, 0.0], vsync_next));
    assert_eq!(repeat.due_us(10_000), Some(25_001));
    repeat.presented(12_000, [0.0, 0.0]);
    assert_eq!(repeat.due_us(10_000), Some(22_000));
    assert!(repeat.decide(22_000, [5.0, 0.0], TIMING));
}

/// With motion cover, a picture that is late has the held one moved on in its place, a refresh at
/// a time, until it comes or a quarter of a second is over; without a message about it, nothing.
#[test]
fn a_held_picture_moves_on_while_the_next_ones_are_missing() {
    use rubylight_protocol::motion_cover::{Move, Moves, Step};
    const FRAME_US: u64 = 16_666;
    const DELAY_US: u64 = 10_000;
    let turn = Step::Moved(Move([1.0, 0.0, 0.01, 0.0, 1.0, 0.0, 0.0, 0.0]));
    let warp = FrameWarp::asking(None, MASK_EDGE, false, true);
    warp.set_fps(60.0);
    warp.set_picture(1000, 500);
    let epoch = Instant::now();
    let at = |us: u64| epoch + Duration::from_micros(us);
    let mut presenter = Presenter::new(warp.clone());
    let message = |frame: u32| {
        let moves = Moves {
            frame,
            skip: 0,
            steps: vec![turn; 6],
        };
        warp.on_moves_at(&moves, at(u64::from(frame) * FRAME_US));
    };
    for frame in 1..=20u32 {
        message(frame);
        let ready = u64::from(frame) * FRAME_US + DELAY_US;
        presenter.picture(frame, ready);
        assert!(presenter.draw_at(at(ready)).is_identity(), "frame {frame}");
        presenter.presented(ready);
    }
    let last = 20 * FRAME_US + DELAY_US;
    assert_eq!(
        presenter.repeat_due_us(8_333),
        Some(last + FRAME_US),
        "it looks once the next picture is late"
    );
    // The game stopped drawing: the PC says nothing, and the picture stays.
    let mut now = last + FRAME_US;
    assert!(!presenter.repeat_at(now, at(now), TIMING, FRAME_US));
    // Pictures 21 to 40 are sent and never come.
    let mut shifts = Vec::new();
    for frame in 21..=40 {
        message(frame);
    }
    while let Some(due) = presenter.repeat_due_us(8_333) {
        now = now.max(due);
        if presenter.repeat_at(now, at(now), TIMING, FRAME_US) {
            let drawn = presenter.draw_at(at(now));
            assert!(!drawn.is_identity());
            shifts.push(drawn.shift[0]);
            presenter.presented(now);
        }
        now += 1_000;
        assert!(now < last + 400_000, "the looks end");
    }
    // The scene moves on with the turn, one picture at a time, and never back.
    assert!(shifts.len() >= 10, "{shifts:?}");
    assert!(
        shifts.windows(2).all(|pair| pair[1] < pair[0]),
        "{shifts:?}"
    );
    assert!(
        (shifts[shifts.len() - 1] + 0.15).abs() < 0.011,
        "{shifts:?}"
    );
    // The next picture that comes is drawn as it is, and the looks begin again.
    message(41);
    let ready = 41 * FRAME_US + DELAY_US;
    presenter.picture(41, ready);
    assert!(presenter.draw_at(at(ready)).is_identity());
    presenter.presented(ready);
    assert!(presenter.repeat_due_us(8_333).is_some());
    let status = presenter.status();
    assert!(!status.warps);
    let cover = status.cover.unwrap();
    assert_eq!(cover.gaps, 1);
    assert_eq!(
        cover_line(Wording::English, Some(cover)),
        format!("{} covered in 1 gaps", cover.pictures)
    );
    assert_eq!(cover_line(Wording::English, None), "not offered by the PC");
}

fn stationary_camera() -> (Presenter, impl Fn(u64) -> Instant) {
    use rubylight_protocol::motion_cover::{Moves, Step};

    const PERIOD: u64 = 16_666;
    let warp = FrameWarp::asking(None, MASK_EDGE, false, true);
    warp.set_fps(60.0);
    warp.set_picture(1000, 500);
    let epoch = Instant::now();
    let at = move |us| epoch + Duration::from_micros(us);
    let mut presenter = Presenter::new(warp.clone());
    for frame in 1..=24 {
        let sent = u64::from(frame) * PERIOD;
        warp.on_moves_at(
            &Moves {
                frame,
                skip: 0,
                steps: vec![Step::Still; 6],
            },
            at(sent),
        );
        if frame <= 20 {
            presenter.picture(frame, sent + 10_000);
            presenter.draw_at(at(sent + 10_000));
            presenter.presented(sent + 10_000);
        }
    }
    (presenter, at)
}

#[test]
fn a_refused_object_draw_can_still_take_the_next_refresh() {
    use nightjar_core::reprojection::Plan;

    const PERIOD: u64 = 16_666;
    let (mut presenter, at) = stationary_camera();
    let last = 20 * PERIOD + 10_000;
    let timing = Timing {
        refresh_us: 4_167,
        residual_shown: Some(0.0),
        ..TIMING
    };
    // Two 240 Hz refreshes fit before the weight starts to fade. The first
    // draw was refused, so the screen still shows the unmoved picture.
    let first = last + 27_100;
    assert!(presenter.repeat_at(first, at(first), timing, PERIOD));
    presenter.draw_at(at(first));
    assert_eq!(presenter.reprojection(), Plan::Residual(1.0));
    let next = first + timing.refresh_us;
    assert!(presenter.repeat_at(next, at(next), timing, PERIOD));
    let shown = Timing {
        residual_shown: Some(1.0),
        ..timing
    };
    assert!(!presenter.repeat_at(next, at(next), shown, PERIOD));
}

#[test]
fn a_stationary_camera_can_redraw_for_object_motion_and_then_settle() {
    use nightjar_core::reprojection::Plan;

    const PERIOD: u64 = 16_666;
    let (mut presenter, at) = stationary_camera();
    let mut timing = Timing {
        residual_shown: Some(0.0),
        ..TIMING
    };
    let last = 20 * PERIOD + 10_000;
    let waiting = Timing {
        next_picture_us: Some(last + 28_000),
        ..timing
    };
    assert!(!presenter.repeat_at(last + 27_000, at(last + 27_000), waiting, PERIOD));
    assert_eq!(presenter.reprojection(), Plan::Ordinary);
    for elapsed in [34_000, 45_000, 56_000, 70_000] {
        let now = last + elapsed;
        assert!(
            presenter.repeat_at(now, at(now), timing, PERIOD),
            "{elapsed}"
        );
        assert!(presenter.draw_at(at(now)).is_identity());
        assert_eq!(
            matches!(presenter.reprojection(), Plan::Residual(_)),
            elapsed < 67_000
        );
        presenter.presented(now);
        timing.residual_shown = Some(presenter.reprojection().scale().max(0.0));
    }
    assert!(!presenter.repeat_at(last + 82_000, at(last + 82_000), timing, PERIOD));
}

#[test]
fn presenter_leads_follow_the_shared_frame_warp_rule() {
    // Motion cover alone, even with a locked host model, never moves the camera with Frame Warp.
    let cover = FrameWarp::asking(None, MASK_EDGE, false, true);
    cover.on_model(locked_mouse());
    let mut presenter = Presenter::new(cover);
    presenter.model(&locked_mouse());
    assert!(!presenter.leads(), "cover alone does not lead");

    // Learning does not lead.
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    warp.on_model(Model::default());
    let mut presenter = Presenter::new(warp);
    presenter.model(&Model::default());
    assert!(!presenter.leads());

    // A mouse or stick lock does.
    for model in [
        locked_mouse(),
        Model {
            mouse_locked: false,
            stick_locked: true,
            ..locked_mouse()
        },
    ] {
        let warp = FrameWarp::new(Some(0), MASK_EDGE);
        warp.on_model(model);
        let mut presenter = Presenter::new(warp);
        presenter.model(&model);
        assert!(presenter.leads());
    }

    // So does a gyro-only lock while the host has a model.
    let warp = FrameWarp::new(Some(0), MASK_EDGE);
    warp.request(true);
    warp.on_model(Model::default());
    warp.on_meta(FrameWarpV2Meta {
        flags: nightjar_core::frame_warp_v2::meta_flags::GYRO_LOCKED,
        frame: 1,
        camera_confidence: u16::MAX,
        ..FrameWarpV2Meta::default()
    });
    let presenter = Presenter::new(warp);
    assert!(presenter.leads(), "the predictor shifts with the gyro alone");
}

#[test]
fn a_lock_lost_between_two_pictures_fades_without_a_jump_and_still_leads() {
    let warp = moving();
    let unlocked = Model {
        generation: 2,
        ..Model::default()
    };
    let mut presenter = Presenter::new(warp.clone());
    presenter.model(&locked_mouse());
    presenter.picture(5, 1_000);
    let start = Instant::now();
    presenter.draw_at(start);
    presenter.presented(1_000);
    let full_at = start + Duration::from_secs(1);
    let first = presenter.draw_at(full_at);
    assert!(!first.is_identity());
    assert!(presenter.leads());

    // The lock goes between the held picture and the next one.
    warp.on_model(unlocked);
    presenter.model(&unlocked);
    let next_at = full_at + Duration::from_micros(16_667);
    presenter.picture(6, 2_000);
    let second = presenter.draw_at(next_at);
    assert!(
        presenter.leads(),
        "the fading shift still moves the camera across the pair"
    );
    assert!(!second.is_identity());
    let fade = nightjar_core::frame_warp::FADE.as_micros() as f32;
    let faded = -20.0 * (1.0 - 16_667.0 / fade) / 1000.0;
    assert!(
        (second.shift[0] - faded).abs() < 1e-5,
        "the shift fades smoothly: {}",
        second.shift[0]
    );

    let end_at = next_at + nightjar_core::frame_warp::FADE + Duration::from_millis(1);
    let end = presenter.draw_at(end_at);
    assert!(!presenter.leads());
    assert!(end.is_identity());
}

#[test]
fn an_async_turn_waits_for_a_real_picture_without_delaying_it() {
    for vsync in [false, true] {
        let warp = moving();
        let mut presenter = Presenter::new(warp.clone());
        presenter.model(&locked_mouse());
        presenter.picture(5, 0);
        let start = Instant::now();
        presenter.draw_at(start);
        presenter.draw_at(start + Duration::from_secs(1));
        presenter.presented(0);
        warp.note_mouse(2, 0);
        assert_eq!(
            presenter.repeat_now(
                8_333,
                Timing {
                    refresh_us: 8_333,
                    vsync,
                    ..TIMING
                },
                16_667
            ),
            vsync
        );
    }
}

#[test]
fn vrr_never_starts_a_turn_in_front_of_a_late_or_old_rate_picture() {
    // At 240 Hz the scan would last 4,166 us. A 120 to 60 fps cut cannot
    // retroactively give a held picture another 8,333 us before its successor.
    for (check, arrival) in [
        (25_100, 26_000),
        (25_100, 33_332),
        (5_000, 8_333),
        (20_000, 21_000),
    ] {
        let warp = moving();
        let mut presenter = Presenter::new(warp.clone());
        presenter.model(&locked_mouse());
        presenter.picture(5, 0);
        let start = Instant::now();
        presenter.draw_at(start);
        presenter.draw_at(start + Duration::from_secs(1));
        presenter.presented(0);
        warp.note_mouse(2, 0);
        let timing = Timing {
            refresh_us: 4_166,
            ..TIMING
        };
        let redraw = presenter.repeat_now(check, timing, 16_666);
        assert!(
            !redraw || check + 4_166 <= arrival,
            "scan at {check} overlaps {arrival}"
        );
        // No repeated Wait::Now while a missing picture is overdue.
        assert!(!presenter.allows_repeat(false));
    }
}

#[test]
fn repeat_deadlines_saturate_at_the_clock_limit() {
    let mut repeat = Repeat::default();
    repeat.presented(u64::MAX - 20_000, [0.; 2]);
    let timing = Timing {
        vsync: true,
        next_picture_us: Some(u64::MAX - 1),
        ..TIMING
    };
    assert!(!repeat.decide(u64::MAX - 2, [1., 0.], timing));
    assert_eq!(repeat.due_us(10_000), Some(u64::MAX));
    assert!(!repeat.decide(u64::MAX, [0.; 2], timing));
}

#[test]
fn no_extra_vrr_scans_even_when_a_picture_is_lost() {
    for (fps, hz) in [
        (60, 60),
        (60, 120),
        (60, 144),
        (60, 165),
        (60, 240),
        (90, 144),
        (90, 165),
        (90, 240),
        (120, 240),
        (30, 120),
    ] {
        let warp = moving();
        let mut presenter = Presenter::new(warp.clone());
        presenter.model(&locked_mouse());
        presenter.picture(5, 0);
        let start = Instant::now();
        presenter.draw_at(start);
        presenter.draw_at(start + Duration::from_secs(1));
        presenter.presented(0);
        let timing = Timing {
            refresh_us: 1_000_000 / hz,
            ..TIMING
        };
        let frame_us = 1_000_000 / fps;
        // The first expected picture is lost. No speculative scan before either deadline.
        for now in (0..2 * frame_us).step_by(50) {
            warp.note_mouse(1, 0);
            assert!(
                !presenter.repeat_now(now, timing, frame_us),
                "{fps} fps at {hz} Hz, {now} us"
            );
        }
    }
}
