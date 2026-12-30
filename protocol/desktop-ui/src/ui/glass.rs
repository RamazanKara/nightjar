//! The design's shapes as meshes: rounded fills with a feathered edge, hairlines and focus rings as
//! ring meshes, blurred shadows as baked nine-slices, and the art behind a page. Every shape here has
//! circular corners and is built in points. No per-frame CPU blur: textures are baked once and reused.

use std::sync::Arc;

use egui::epaint::{Mesh, PaintCallback, Vertex, WHITE_UV};
use egui::{
    Color32, Context, Id, Painter, Pos2, Rect, Shape, TextureHandle, TextureId, Ui, Vec2, pos2,
    vec2,
};

pub use crate::live_glass::{Boundary, LIVE_BACKDROP, Tier, tier};

use super::design_tokens as t;
use super::spring;
use crate::theme::{Look, high_contrast, look, shade};

/// What a shape is made of ([`surface`]): a control or a small label in one, or a panel or menu that
/// floats over the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Chrome,
    Panel,
    Menu,
    Chip,
}

/// A picture behind the page, for the tests that no glass samples one: a texture covering `area` of
/// the screen.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub texture: TextureId,
    pub alpha: f32,
    pub area: Rect,
}

/// The pictures behind the page a test sets up, `top` over `base`.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Backdrop {
    pub base: Option<Layer>,
    pub top: Option<Layer>,
}

/// How long a stage's picture takes to fade into the next, none with reduced motion.
pub fn ambient_ms(ctx: &Context) -> u32 {
    if spring::motion(ctx) {
        t::MOTION_AMBIENT_MS
    } else {
        t::REDUCED_AMBIENT_MS
    }
}

#[cfg(test)]
fn backdrop_id() -> Id {
    Id::unique("nightjar-glass-backdrop")
}

#[cfg(test)]
pub fn set_backdrop(ctx: &Context, backdrop: Backdrop) {
    ctx.data_mut(|d| d.insert_temp(backdrop_id(), backdrop));
}

/// The layers handed out this frame, for a test to look at.
#[cfg(test)]
pub fn backdrop_of(ctx: &Context) -> Backdrop {
    ctx.data(|d| d.get_temp(backdrop_id())).unwrap_or_default()
}

/// The boundary between content and chrome, on the lens and live tiers: everything painted before
/// it is what the chain blurs. No shape at all on the other tiers.
pub fn boundary(painter: &Painter, regions: Vec<Rect>) {
    if tier(painter.ctx()).probed() {
        let screen = painter.ctx().content_rect();
        painter.add(Shape::Callback(PaintCallback {
            rect: screen,
            callback: Arc::new(Boundary { regions }),
        }));
    }
}

pub(super) fn ppp(ctx: &Context) -> f32 {
    ctx.pixels_per_point().max(0.25)
}

/// A colour times an alpha, premultiplied as egui's are.
pub fn scaled(color: Color32, by: f32) -> Color32 {
    color.gamma_multiply(by.clamp(0.0, 1.0))
}

fn mix(a: Color32, b: Color32, along: f32) -> Color32 {
    let along = along.clamp(0.0, 1.0);
    let channel =
        |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * along).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
        channel(a.a(), b.a()),
    )
}

/// A CSS linear gradient over `rect`: `degrees` as CSS counts them, `stops` as (place, colour).
pub fn gradient(
    rect: Rect,
    degrees: f32,
    stops: &[(f32, Color32)],
) -> impl Fn(Pos2) -> Color32 + use<> {
    let (dx, dy) = (degrees.to_radians().sin(), -degrees.to_radians().cos());
    let span = (dx.abs() * rect.width() + dy.abs() * rect.height()).max(1e-3);
    let center = rect.center();
    let stops = stops.to_vec();
    move |p| {
        let along = ((p.x - center.x) * dx + (p.y - center.y) * dy) / span + 0.5;
        let Some(first) = stops.first() else {
            return Color32::TRANSPARENT;
        };
        if along <= first.0 {
            return first.1;
        }
        for pair in stops.windows(2) {
            if along <= pair[1].0 {
                let width = (pair[1].0 - pair[0].0).max(1e-5);
                return mix(pair[0].1, pair[1].1, (along - pair[0].0) / width);
            }
        }
        stops[stops.len() - 1].1
    }
}

/// A point of a rounded outline: the corner's centre (or a place on a straight edge's inner line)
/// and the outward direction. The outline at offset `d` is `c + n * (r + d)`.
#[derive(Clone, Copy)]
pub(super) struct Node {
    pub(super) c: Pos2,
    pub(super) n: Vec2,
}

fn corner_steps(r: f32, ppp: f32) -> usize {
    ((r * ppp).sqrt() * 1.8).ceil().clamp(2.0, 28.0) as usize
}

pub(super) fn fit_radius(rect: Rect, r: f32) -> f32 {
    r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0)
}

/// The left side of a rounded rectangle, top to bottom.
fn left_side(rect: Rect, r: f32, ppp: f32) -> Vec<Node> {
    let steps = corner_steps(r, ppp);
    let (top, bottom) = (
        pos2(rect.left() + r, rect.top() + r),
        pos2(rect.left() + r, rect.bottom() - r),
    );
    let mut nodes = Vec::with_capacity(2 * steps + 2);
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::FRAC_PI_2;
        nodes.push(Node {
            c: top,
            n: vec2(-a.sin(), -a.cos()),
        });
    }
    for i in 0..=steps {
        let a = i as f32 / steps as f32 * std::f32::consts::FRAC_PI_2;
        nodes.push(Node {
            c: bottom,
            n: vec2(-a.cos(), a.sin()),
        });
    }
    nodes
}

/// A filled rounded shape with a feathered edge. Rows run left to right, so vertex colours follow
/// `color` down the shape; `stops` (fractions of the height) add rows where a gradient bends.
fn fill_mesh(
    mesh: &mut Mesh,
    rect: Rect,
    r: f32,
    stops: &[f32],
    ppp: f32,
    color: &dyn Fn(Pos2) -> Color32,
    uv: &dyn Fn(Pos2) -> Pos2,
) {
    let r = fit_radius(rect, r);
    let feather = 1.0 / ppp;
    let mut rows: Vec<(Pos2, Vec2)> = left_side(rect, r, ppp)
        .iter()
        .map(|n| (n.c + n.n * (r - feather / 2.0), n.n))
        .collect();
    for stop in stops {
        let y = rect.top() + rect.height() * stop;
        if let Some(at) = rows.windows(2).position(|w| w[0].0.y < y && y < w[1].0.y) {
            let (a, b) = (rows[at], rows[at + 1]);
            let along = (y - a.0.y) / (b.0.y - a.0.y);
            let n = (a.1 + (b.1 - a.1) * along).normalized();
            rows.insert(at + 1, (a.0 + (b.0 - a.0) * along, n));
        }
    }
    // A cover and its hairline have a known topology. Reserve once even
    // for the larger number of corners visible on a square-cover grid.
    mesh.vertices.reserve(rows.len() * 4);
    mesh.indices.reserve((rows.len() - 1) * 18 + 12);
    let center = rect.center().x;
    let base = mesh.vertices.len() as u32;
    let mirror = |p: Pos2| pos2(2.0 * center - p.x, p.y);
    let flip = |n: Vec2| vec2(-n.x, n.y);
    for (p, n) in &rows {
        let right = mirror(*p);
        mesh.vertices.push(Vertex {
            pos: *p,
            uv: uv(*p),
            color: color(*p),
        });
        mesh.vertices.push(Vertex {
            pos: right,
            uv: uv(right),
            color: color(right),
        });
        let outer = *p + *n * feather;
        let outer_right = right + flip(*n) * feather;
        mesh.vertices.push(Vertex {
            pos: outer,
            uv: uv(outer),
            color: Color32::TRANSPARENT,
        });
        mesh.vertices.push(Vertex {
            pos: outer_right,
            uv: uv(outer_right),
            color: Color32::TRANSPARENT,
        });
    }
    for i in 0..rows.len() as u32 - 1 {
        let (a, b) = (base + i * 4, base + (i + 1) * 4);
        // The row, then the feather left and right of it.
        mesh.indices.extend([a, a + 1, b + 1, a, b + 1, b]);
        mesh.indices.extend([a + 2, a, b, a + 2, b, b + 2]);
        mesh.indices
            .extend([a + 1, a + 3, b + 3, a + 1, b + 3, b + 1]);
    }
    // The feather along the top and the bottom edge.
    let (top, bottom) = (base, base + (rows.len() as u32 - 1) * 4);
    mesh.indices
        .extend([top + 2, top + 3, top + 1, top + 2, top + 1, top]);
    mesh.indices.extend([
        bottom,
        bottom + 1,
        bottom + 3,
        bottom,
        bottom + 3,
        bottom + 2,
    ]);
}

/// The whole outline clockwise; the long straight edges are divided so a slanted gradient bends
/// where it should along them.
pub(super) fn outline(rect: Rect, r: f32, ppp: f32) -> Vec<Node> {
    let steps = corner_steps(r, ppp);
    let inner = rect.shrink(r);
    let mut nodes = Vec::with_capacity((steps + 1) * 4);
    let mut arc = |c: Pos2, from: f32| {
        for i in 0..=steps {
            let a = from + i as f32 / steps as f32 * std::f32::consts::FRAC_PI_2;
            nodes.push(Node {
                c,
                n: vec2(a.cos(), a.sin()),
            });
        }
    };
    arc(inner.left_top(), std::f32::consts::PI);
    arc(inner.right_top(), 1.5 * std::f32::consts::PI);
    arc(inner.right_bottom(), 0.0);
    arc(inner.left_bottom(), std::f32::consts::FRAC_PI_2);
    // Divide what lies between corners.
    let mut out = Vec::with_capacity(nodes.len() + 32);
    for (i, node) in nodes.iter().enumerate() {
        out.push(*node);
        let next = nodes[(i + 1) % nodes.len()];
        let gap = next.c - node.c;
        if gap.length() > 1.0 {
            let parts = (gap.length() / 32.0).ceil().clamp(1.0, 64.0) as usize;
            for part in 1..parts {
                out.push(Node {
                    c: node.c + gap * (part as f32 / parts as f32),
                    n: node.n,
                });
            }
        }
    }
    out
}

/// A ring just inside `rect`, `width` wide, feathered both ways.
fn ring_mesh(
    mesh: &mut Mesh,
    rect: Rect,
    r: f32,
    width: f32,
    ppp: f32,
    color: &dyn Fn(Pos2) -> Color32,
) {
    let r = fit_radius(rect, r);
    let feather = 1.0 / ppp;
    let nodes = outline(rect, r, ppp);
    mesh.vertices.reserve(nodes.len() * 4);
    mesh.indices.reserve(nodes.len() * 18);
    let at = |node: &Node, d: f32| node.c + node.n * (r + d);
    let (d1, d2) = if width <= feather {
        (-width / 2.0, -width / 2.0)
    } else {
        (-feather / 2.0, -width + feather / 2.0)
    };
    let strength = (width / feather).min(1.0);
    let base = mesh.vertices.len() as u32;
    for node in &nodes {
        let middle = at(node, -width / 2.0);
        let c = scaled(color(middle), strength);
        for (d, shade) in [
            (feather / 2.0, Color32::TRANSPARENT),
            (d1, c),
            (d2, c),
            (-width - feather / 2.0, Color32::TRANSPARENT),
        ] {
            mesh.vertices.push(Vertex {
                pos: at(node, d),
                uv: WHITE_UV,
                color: shade,
            });
        }
    }
    let count = nodes.len() as u32;
    for i in 0..count {
        let (a, b) = (base + i * 4, base + (i + 1) % count * 4);
        for k in 0..3 {
            mesh.indices
                .extend([a + k, b + k, b + k + 1, a + k, b + k + 1, a + k + 1]);
        }
    }
}

/// `rect` around its centre, scaled.
pub fn scaled_rect(rect: Rect, scale: f32) -> Rect {
    Rect::from_center_size(rect.center(), rect.size() * scale)
}

/// A flat rounded fill.
pub fn solid(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, color: Color32) {
    let mut mesh = Mesh::default();
    fill_mesh(&mut mesh, rect, r, &[], ppp(ctx), &|_| color, &|_| WHITE_UV);
    out.push(Shape::mesh(mesh));
}

/// A rounded fill whose colour follows `color`; `stops` are where it bends, as fractions of the height.
pub fn shaded(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    stops: &[f32],
    color: &dyn Fn(Pos2) -> Color32,
) {
    let mut mesh = Mesh::default();
    fill_mesh(&mut mesh, rect, r, stops, ppp(ctx), color, &|_| WHITE_UV);
    out.push(Shape::mesh(mesh));
}

/// A rounded picture: `uv` of `texture` fills `rect`, multiplied by `tint`.
pub fn image(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    texture: TextureId,
    uv: Rect,
    tint: Color32,
) {
    let mut mesh = Mesh::with_texture(texture);
    let map = |p: Pos2| {
        pos2(
            uv.min.x + (p.x - rect.min.x) / rect.width().max(1e-3) * uv.width(),
            uv.min.y + (p.y - rect.min.y) / rect.height().max(1e-3) * uv.height(),
        )
    };
    fill_mesh(&mut mesh, rect, r, &[], ppp(ctx), &|_| tint, &map);
    out.push(Shape::mesh(mesh));
}

/// A flat convex face of a rounded shape: `corners` cut along the rounded edge of `rect`.
pub fn facet(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    corners: &[Pos2],
    color: Color32,
) {
    let r = fit_radius(rect, r);
    let face = clipped(corners, &outline(rect, r, ppp(ctx)), r);
    if face.len() > 2 {
        out.push(Shape::convex_polygon(face, color, egui::Stroke::NONE));
    }
}

/// The part of the convex `corners` that lies inside the rounded `edge`.
fn clipped(corners: &[Pos2], edge: &[Node], r: f32) -> Vec<Pos2> {
    let mut face = corners.to_vec();
    for (i, node) in edge.iter().enumerate() {
        let next = edge[(i + 1) % edge.len()];
        let from = node.c + node.n * r;
        let along = next.c + next.n * r - from;
        // The outline runs clockwise, so what is inside lies at its right.
        let depth = |p: Pos2| along.x * (p.y - from.y) - along.y * (p.x - from.x);
        let mut kept = Vec::with_capacity(face.len() + 1);
        for (n, &p) in face.iter().enumerate() {
            let q = face[(n + 1) % face.len()];
            let (a, b) = (depth(p), depth(q));
            if a >= 0.0 {
                kept.push(p);
            }
            if (a > 0.0 && b < 0.0) || (a < 0.0 && b > 0.0) {
                kept.push(p + (q - p) * (a / (a - b)));
            }
        }
        face = kept;
        if face.is_empty() {
            break;
        }
    }
    face
}

/// A rim following `color`.
pub fn rim(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    width: f32,
    color: &dyn Fn(Pos2) -> Color32,
) {
    let mut mesh = Mesh::default();
    ring_mesh(&mut mesh, rect, r, width, ppp(ctx), color);
    out.push(Shape::mesh(mesh));
}

mod surfaces;

pub use surfaces::{
    Feel, control, cover_finish, defer, defer_focused, deferred, feel, flush_deferred, focus,
    focus_reach, forget_soft, group, on_play, play, soft, soft_around, surface, without_backdrop,
};
#[cfg(test)]
use surfaces::{bake_soft, deferred_id};
#[cfg(test)]
pub use surfaces::{take_deferred, tinted};

#[cfg(test)]
mod tests;
