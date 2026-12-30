//! Clamp only the strip where a bilinear footprint would reach alignment padding.

use sdl3_sys::everything::*;

pub(super) fn subsampled(format: SDL_PixelFormat) -> bool {
    matches!(
        format,
        SDL_PIXELFORMAT_NV12
            | SDL_PIXELFORMAT_NV21
            | SDL_PIXELFORMAT_P010
            | SDL_PIXELFORMAT_IYUV
            | SDL_PIXELFORMAT_YV12
    )
}

// Split a crossing triangle at the sample limit, keeping the draw order of
// the picture, the edge fill and the stationary HUD. Clamping just the original
// corners would shrink the entire triangle and move the native pixel grid.
fn split(
    vertices: &mut Vec<SDL_Vertex>,
    indices: &mut Vec<i32>,
    triangle: [i32; 3],
    limits: [f32; 2],
    axis: usize,
) {
    for (k, &limit) in limits.iter().enumerate().skip(axis) {
        if limit == 1.0 {
            continue;
        }
        let uv = |v: SDL_Vertex| [v.tex_coord.x, v.tex_coord.y][k];
        let outside = triangle.map(|i| uv(vertices[i as usize]) > limit);
        if outside[0] == outside[1] && outside[0] == outside[2] {
            continue;
        }
        // A lies on one side, B and C on the other. Cut AB and AC.
        let mut tri = triangle;
        if outside[0] == outside[1] {
            tri.rotate_right(1);
        } else if outside[0] == outside[2] {
            tri.rotate_left(1);
        }
        let [a, b, c] = tri;
        let mut cut = |i: i32| {
            // Adjacent triangles traverse a shared edge in opposite directions.
            // Start inside for both so their cuts round to the same pixel.
            let mut from = vertices[a as usize];
            let mut to = vertices[i as usize];
            if uv(from) > limit {
                std::mem::swap(&mut from, &mut to);
            }
            let t = (limit - uv(from)) / (uv(to) - uv(from));
            let mix = |x, y| x + t * (y - x);
            let point = |p: SDL_FPoint, q: SDL_FPoint| SDL_FPoint {
                x: mix(p.x, q.x),
                y: mix(p.y, q.y),
            };
            let fade = mix(from.color.r, to.color.r);
            let index = vertices.len() as i32;
            vertices.push(SDL_Vertex {
                position: point(from.position, to.position),
                tex_coord: point(from.tex_coord, to.tex_coord),
                color: SDL_FColor {
                    r: fade,
                    g: fade,
                    b: fade,
                    a: 1.0,
                },
            });
            index
        };
        let ab = cut(b);
        let ac = cut(c);
        for part in [[a, ab, ac], [ab, b, c], [ab, c, ac]] {
            split(vertices, indices, part, limits, k + 1);
        }
        return;
    }
    indices.extend_from_slice(&triangle);
}

pub(super) fn clamp(
    mesh: &mut super::Mesh,
    source: SDL_FRect,
    texture: (f32, f32),
    half_chroma: bool,
) {
    // SDL shares the sample position between Y and UV. Half-resolution chroma
    // needs a full luma pixel of margin. RGB needs just half a pixel.
    let margin = if half_chroma { 1.0 } else { 0.5 };
    let end = |last: f32, coded: f32| {
        if last.round() < coded {
            (last.round() - margin) / coded
        } else {
            1.0
        }
    };
    let limits = [
        end(source.x + source.w, texture.0),
        end(source.y + source.h, texture.1),
    ];
    mesh.edge_indices.clear();
    if limits == [1.0, 1.0] {
        return;
    }
    for &tri in mesh.indices.as_chunks::<3>().0 {
        split(&mut mesh.vertices, &mut mesh.edge_indices, tri, limits, 0);
    }
    for vertex in &mut mesh.vertices {
        vertex.tex_coord.x = vertex.tex_coord.x.min(limits[0]);
        vertex.tex_coord.y = vertex.tex_coord.y.min(limits[1]);
    }
}

#[test]
fn flipped_padded_diagonal_is_cut_at_the_same_position_from_both_sides() {
    use crate::stream::frame_warp_v2::Fill;
    use nightjar_core::frame_warp::FLAT;

    // 1872×1053 in 1920×1056, enlarged 1.5× and rotated 180 degrees.
    let mut mesh = super::Mesh::default();
    mesh.build([0.0; 2], FLAT, [0.0; 2], &[], Fill::of([0.0; 4]));
    let src = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 1871.5,
        h: 1052.5,
    };
    let w = 1872.0 * 1.5;
    let h = 1053.0 * 1.5;
    mesh.geometry(
        src,
        (1920.0, 1056.0),
        SDL_FRect {
            x: w,
            y: h,
            w: -w,
            h: -h,
        },
    );

    // The bottom chroma limit crosses the shared diagonal as well as both sides.
    // The two cuts away from the sides must agree before rasterizer rounding.
    for &tri in mesh.indices.as_chunks::<3>().0 {
        split(
            &mut mesh.vertices,
            &mut mesh.edge_indices,
            tri,
            [1.0, 1052.0 / 1056.0],
            0,
        );
    }
    let cuts: Vec<_> = mesh
        .vertices
        .iter()
        .map(|v| v.position)
        .filter(|p| p.x > 0.0 && p.x < w)
        .map(|p| [p.x, p.y])
        .collect();
    assert_eq!(cuts.len(), 2);
    assert_eq!(cuts[0], cuts[1]);
}
