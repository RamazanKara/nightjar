//! The launcher's icons, drawn as optically balanced filled and bold-stroke vector glyphs on a
//! 24-unit grid so they stay sharp at every scale and take any role's colour, high contrast included.

use std::cell::RefCell;
use std::f32::consts::{PI, TAU};

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};

#[allow(dead_code, reason = "full launcher icon set; kept available across sections")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Down,
    Up,
    Gamepad,
    Controller,
    Keyboard,
    StarOn,
    Play,
    Grid,
    Stop,
    Link,
    Unlink,
    Key,
    Power,
    Moon,
    Folder,
    Sliders,
    Info,
    Help,
    Pencil,
    Refresh,
    Trash,
    Star,
    StarOff,
    Eye,
    EyeOff,
    Monitor,
    Gear,
    Plus,
    Dots,
    Back,
    Mic,
    Lock,
    Video,
    Speaker,
    Network,
    Terminal,
    App,
    Close,
    Check,
    Backspace,
    Download,
}

/// Draws `icon` into the square `rect` in `color`.
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    painter.extend(shapes(icon, rect, color));
}

/// The shapes of `icon` in the square `rect`.
pub fn shapes(icon: Icon, rect: Rect, color: Color32) -> Vec<Shape> {
    let out = RefCell::new(Vec::new());
    let painter = Collect(&out);
    let s = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * s);
    let p = |x: f32, y: f32| origin + vec2(x, y) * s;
    // Bold optically balanced stroke weight across 16–40 pt.
    let stroke_w = (2.1 * s).max(1.35);
    let stroke = Stroke::new(stroke_w, color);
    let heavy = Stroke::new((2.35 * s).max(1.5), color);
    let line = |points: Vec<Pos2>| painter.add(Shape::line(points, stroke));
    let heavy_line = |points: Vec<Pos2>| painter.add(Shape::line(points, heavy));
    let closed = |points: Vec<Pos2>| painter.add(Shape::closed_line(points, stroke));
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| -> Vec<Pos2> {
        let steps = ((to - from).abs() / TAU * 48.0).ceil().max(5.0) as usize;
        (0..=steps)
            .map(|i| from + (to - from) * i as f32 / steps as f32)
            .map(|a| p(cx + r * a.cos(), cy + r * a.sin()))
            .collect()
    };
    let dot = |x: f32, y: f32, r: f32| painter.circle_filled(p(x, y), r * s, color);
    let ring = |x: f32, y: f32, r: f32| painter.circle_stroke(p(x, y), r * s, stroke);
    let fill_rect = |x0: f32, y0: f32, x1: f32, y1: f32, rad: f32| {
        painter.rect_filled(
            Rect::from_min_max(p(x0, y0), p(x1, y1)),
            CornerRadius::same((rad * s).round() as u8),
            color,
        );
    };

    match icon {
        Icon::Video => {
            // Solid rounded camera body + filled lens cone.
            fill_rect(2.8, 6.2, 15.2, 17.8, 3.0);
            painter.add(Shape::convex_polygon(
                vec![p(15.6, 10.6), p(21.0, 7.2), p(21.0, 16.8), p(15.6, 13.4)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Terminal => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.0, 4.4), p(21.0, 19.6)),
                CornerRadius::same((3.0 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            heavy_line(vec![p(6.4, 8.8), p(10.2, 12.0), p(6.4, 15.2)]);
            heavy_line(vec![p(12.6, 15.4), p(17.6, 15.4)]);
        }
        Icon::Speaker => {
            // Solid speaker cone + bold sound waves.
            painter.add(Shape::convex_polygon(
                vec![
                    p(3.2, 9.2),
                    p(7.2, 9.2),
                    p(12.2, 5.2),
                    p(12.2, 18.8),
                    p(7.2, 14.8),
                    p(3.2, 14.8),
                ],
                color,
                Stroke::NONE,
            ));
            line(arc(12.2, 12.0, 4.4, -0.78, 0.78));
            line(arc(12.2, 12.0, 8.0, -0.82, 0.82));
        }
        Icon::Network => {
            // Four crisp filled rounded signal bars rising from a common baseline.
            fill_rect(3.0, 15.5, 5.9, 19.5, 1.0);
            fill_rect(8.0, 12.6, 10.9, 19.5, 1.0);
            fill_rect(13.0, 8.8, 15.9, 19.5, 1.0);
            fill_rect(18.0, 4.6, 20.9, 19.5, 1.0);
        }
        Icon::App => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.6, 3.6), p(20.4, 20.4)),
                CornerRadius::same((5.0 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            fill_rect(7.6, 10.8, 16.4, 13.2, 1.2);
        }
        Icon::Search => {
            painter.circle_stroke(p(10.6, 10.6), 6.2 * s, heavy);
            heavy_line(vec![p(15.2, 15.2), p(20.2, 20.2)]);
            dot(20.2, 20.2, 1.15);
        }
        Icon::Down => {
            heavy_line(vec![p(5.6, 9.2), p(12.0, 15.6), p(18.4, 9.2)]);
        }
        Icon::Up => {
            heavy_line(vec![p(5.6, 14.8), p(12.0, 8.4), p(18.4, 14.8)]);
        }
        Icon::Gamepad => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.8, 6.8), p(21.2, 18.2)),
                CornerRadius::same((5.4 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            fill_rect(5.8, 11.6, 10.6, 13.4, 0.8);
            fill_rect(7.3, 10.1, 9.1, 14.9, 0.8);
            dot(15.2, 14.0, 1.35);
            dot(17.8, 11.1, 1.35);
        }
        Icon::Controller => {
            // Bold contoured dual-grip console controller with crisp filled D-pad & face dots.
            closed(vec![
                p(6.4, 6.4),
                p(17.6, 6.4),
                p(20.2, 8.8),
                p(21.0, 15.6),
                p(19.3, 18.3),
                p(16.8, 17.9),
                p(14.8, 14.8),
                p(9.2, 14.8),
                p(7.2, 17.9),
                p(4.7, 18.3),
                p(3.0, 15.6),
                p(3.8, 8.8),
            ]);
            fill_rect(6.2, 10.0, 10.2, 11.6, 0.7);
            fill_rect(7.4, 8.8, 9.0, 12.8, 0.7);
            dot(15.1, 11.7, 1.25);
            dot(17.4, 9.7, 1.25);
        }
        Icon::Keyboard => {
            painter.rect_stroke(
                Rect::from_min_max(p(2.8, 5.2), p(21.2, 18.8)),
                CornerRadius::same((2.8 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            for y in [8.4, 11.6] {
                for x in [5.4, 9.2, 13.0, 16.8] {
                    fill_rect(x, y - 0.9, x + 2.0, y + 0.9, 0.5);
                }
            }
            fill_rect(7.2, 14.4, 16.8, 16.2, 0.9);
        }
        Icon::StarOn => {
            let at = star(&p);
            let middle = p(12.0, 12.6);
            for i in (0..10).step_by(2) {
                let kite = vec![middle, at[(i + 9) % 10], at[i], at[(i + 1) % 10]];
                painter.add(Shape::convex_polygon(kite, color, Stroke::NONE));
            }
        }
        Icon::Play => {
            // Smooth rounded-corner filled Play triangle, optically centered slightly right.
            let pts = rounded_triangle(p(7.4, 4.8), p(19.4, 12.0), p(7.4, 19.2), 1.6 * s);
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Grid => {
            // Four solid rounded bento tiles.
            for (x, y) in [(3.8, 3.8), (13.6, 3.8), (3.8, 13.6), (13.6, 13.6)] {
                fill_rect(x, y, x + 6.6, y + 6.6, 1.8);
            }
        }
        Icon::Stop => {
            fill_rect(5.6, 5.6, 18.4, 18.4, 3.2);
        }
        Icon::Link => {
            for (cx, cy) in [(9.0, 15.0), (15.0, 9.0)] {
                closed(stadium(&p, cx, cy, 4.8, 2.5, -PI / 4.0));
            }
        }
        Icon::Unlink => {
            for (cx, cy) in [(7.5, 16.5), (16.5, 7.5)] {
                closed(stadium(&p, cx, cy, 3.2, 2.5, -PI / 4.0));
            }
            heavy_line(vec![p(10.4, 10.4), p(13.6, 13.6)]);
        }
        Icon::Key => {
            painter.circle_stroke(p(7.6, 12.0), 4.0 * s, heavy);
            heavy_line(vec![p(11.6, 12.0), p(20.8, 12.0)]);
            heavy_line(vec![p(17.2, 12.0), p(17.2, 15.8)]);
            heavy_line(vec![p(20.2, 12.0), p(20.2, 14.8)]);
        }
        Icon::Power => {
            heavy_line(arc(12.0, 13.0, 7.2, -PI / 2.0 + 0.72, 1.5 * PI - 0.72));
            heavy_line(vec![p(12.0, 3.6), p(12.0, 11.4)]);
            dot(12.0, 3.6, 1.15);
            dot(12.0, 11.4, 1.15);
        }
        Icon::Moon => {
            // Solid filled crescent built as a smooth quad strip between outer and inner arcs.
            for quad in crescent_quads(&p) {
                painter.add(Shape::convex_polygon(quad, color, Stroke::NONE));
            }
        }
        Icon::Folder => {
            // Filled folder tab + rounded body silhouette.
            painter.add(Shape::convex_polygon(
                vec![p(3.2, 9.6), p(3.2, 6.2), p(9.5, 6.2), p(11.6, 8.8), p(11.6, 9.6)],
                color,
                Stroke::NONE,
            ));
            fill_rect(3.2, 8.4, 20.8, 19.0, 2.4);
        }
        Icon::Sliders => {
            heavy_line(vec![p(4.0, 7.5), p(12.4, 7.5)]);
            heavy_line(vec![p(17.6, 7.5), p(20.0, 7.5)]);
            dot(15.0, 7.5, 2.6);
            heavy_line(vec![p(4.0, 16.5), p(6.4, 16.5)]);
            heavy_line(vec![p(11.6, 16.5), p(20.0, 16.5)]);
            dot(9.0, 16.5, 2.6);
        }
        Icon::Info => {
            ring(12.0, 12.0, 8.8);
            heavy_line(vec![p(12.0, 11.0), p(12.0, 16.6)]);
            dot(12.0, 7.6, 1.45);
        }
        Icon::Help => {
            ring(12.0, 12.0, 8.8);
            let mut hook = arc(12.0, 9.8, 2.7, PI, TAU + 0.85);
            hook.push(p(12.0, 13.8));
            heavy_line(hook);
            dot(12.0, 17.0, 1.45);
        }
        Icon::Pencil => {
            // Solid angled pencil barrel + tip.
            painter.add(Shape::convex_polygon(
                vec![p(7.6, 19.4), p(4.6, 16.4), p(14.8, 6.2), p(17.8, 9.2)],
                color,
                Stroke::NONE,
            ));
            painter.add(Shape::convex_polygon(
                vec![p(4.2, 19.8), p(4.9, 16.7), p(7.3, 19.1)],
                color,
                Stroke::NONE,
            ));
            painter.add(Shape::convex_polygon(
                vec![p(15.7, 5.3), p(17.2, 3.8), p(20.2, 6.8), p(18.7, 8.3)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Refresh => {
            let (from, to) = (-PI / 2.0 + 0.55, -PI / 2.0 + 0.55 + 1.62 * PI);
            heavy_line(arc(12.0, 12.0, 6.9, from, to));
            let end = vec2(12.0 + 6.9 * to.cos(), 12.0 + 6.9 * to.sin());
            let along = vec2(-to.sin(), to.cos());
            let out = vec2(to.cos(), to.sin());
            let tip = end + along * 2.9;
            let a = end + out * 2.9 - along * 0.7;
            let b = end - out * 2.9 - along * 0.7;
            painter.add(Shape::convex_polygon(
                vec![p(tip.x, tip.y), p(a.x, a.y), p(b.x, b.y)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Trash => {
            fill_rect(4.0, 5.8, 20.0, 7.6, 0.9);
            painter.rect_stroke(
                Rect::from_min_max(p(9.2, 3.6), p(14.8, 6.2)),
                CornerRadius::same((1.2 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            closed(vec![p(6.2, 7.6), p(7.2, 20.0), p(16.8, 20.0), p(17.8, 7.6)]);
            line(vec![p(10.0, 10.6), p(10.0, 16.8)]);
            line(vec![p(14.0, 10.6), p(14.0, 16.8)]);
        }
        Icon::Star => closed(star(&p)),
        Icon::StarOff => {
            closed(star(&p));
            heavy_line(vec![p(3.8, 3.8), p(20.2, 20.2)]);
        }
        Icon::Eye | Icon::EyeOff => {
            let lid = |flip: f32| {
                (0..=14)
                    .map(|n| n as f32 / 14.0)
                    .map(|t| p(2.8 + 18.4 * t, 12.0 + flip * 6.8 * (PI * t).sin()))
                    .collect::<Vec<_>>()
            };
            line(lid(-1.0));
            line(lid(1.0));
            dot(12.0, 12.0, 3.0);
            if icon == Icon::EyeOff {
                heavy_line(vec![p(3.8, 3.8), p(20.2, 20.2)]);
            }
        }
        Icon::Monitor => {
            painter.rect_stroke(
                Rect::from_min_max(p(3.0, 4.4), p(21.0, 15.8)),
                CornerRadius::same((2.6 * s).round() as u8),
                stroke,
                StrokeKind::Middle,
            );
            fill_rect(10.8, 16.0, 13.2, 19.2, 0.6);
            fill_rect(7.2, 18.4, 16.8, 20.4, 1.0);
        }
        Icon::Gear => {
            closed(gear(&p));
            painter.circle_stroke(p(12.0, 12.0), 3.1 * s, heavy);
        }
        Icon::Close => {
            heavy_line(vec![p(6.0, 6.0), p(18.0, 18.0)]);
            heavy_line(vec![p(18.0, 6.0), p(6.0, 18.0)]);
            for (x, y) in [(6.0, 6.0), (18.0, 18.0), (18.0, 6.0), (6.0, 18.0)] {
                dot(x, y, 1.15);
            }
        }
        Icon::Check => {
            heavy_line(vec![p(4.8, 12.6), p(9.8, 17.6), p(19.2, 7.0)]);
            dot(4.8, 12.6, 1.15);
            dot(19.2, 7.0, 1.15);
        }
        Icon::Backspace => {
            closed(vec![p(9.0, 5.6), p(20.6, 5.6), p(20.6, 18.4), p(9.0, 18.4), p(3.4, 12.0)]);
            heavy_line(vec![p(12.0, 9.4), p(17.0, 14.6)]);
            heavy_line(vec![p(17.0, 9.4), p(12.0, 14.6)]);
        }
        Icon::Plus => {
            heavy_line(vec![p(12.0, 4.8), p(12.0, 19.2)]);
            heavy_line(vec![p(4.8, 12.0), p(19.2, 12.0)]);
            for (x, y) in [(12.0, 4.8), (12.0, 19.2), (4.8, 12.0), (19.2, 12.0)] {
                dot(x, y, 1.15);
            }
        }
        Icon::Dots => {
            for y in [5.6, 12.0, 18.4] {
                dot(12.0, y, 2.2);
            }
        }
        Icon::Back => {
            heavy_line(vec![p(15.2, 5.2), p(8.2, 12.0), p(15.2, 18.8)]);
            dot(15.2, 5.2, 1.15);
            dot(15.2, 18.8, 1.15);
        }
        Icon::Lock => {
            // Solid rounded lock body + bold shackle.
            fill_rect(4.8, 10.6, 19.2, 20.6, 2.8);
            let mut shackle = vec![p(8.0, 10.8)];
            shackle.extend(arc(12.0, 7.2, 4.0, PI, 2.0 * PI));
            shackle.push(p(16.0, 10.8));
            heavy_line(shackle);
        }
        Icon::Mic => {
            // Solid capsule head + bold cradle + stem & base.
            fill_rect(8.8, 3.6, 15.2, 13.6, 3.2);
            heavy_line(arc(12.0, 10.6, 6.2, 0.0, PI));
            heavy_line(vec![p(12.0, 16.8), p(12.0, 20.4)]);
            fill_rect(8.4, 19.4, 15.6, 21.0, 0.8);
        }
        Icon::Download => {
            heavy_line(vec![p(12.0, 4.0), p(12.0, 14.6)]);
            heavy_line(vec![p(7.6, 10.6), p(12.0, 15.0), p(16.4, 10.6)]);
            heavy_line(vec![p(4.6, 16.0), p(4.6, 19.4), p(19.4, 19.4), p(19.4, 16.0)]);
        }
    };
    out.into_inner()
}

/// Gathers shapes with a painter's calls, so [`shapes`] reads like drawing code.
struct Collect<'a>(&'a RefCell<Vec<Shape>>);

impl Collect<'_> {
    fn add(&self, shape: Shape) {
        self.0.borrow_mut().push(shape);
    }
    fn circle_filled(&self, center: Pos2, radius: f32, color: Color32) {
        self.add(Shape::circle_filled(center, radius, color));
    }
    fn circle_stroke(&self, center: Pos2, radius: f32, stroke: Stroke) {
        self.add(Shape::circle_stroke(center, radius, stroke));
    }
    fn rect_filled(&self, rect: Rect, radius: CornerRadius, color: Color32) {
        self.add(Shape::rect_filled(rect, radius, color));
    }
    fn rect_stroke(&self, rect: Rect, radius: CornerRadius, stroke: Stroke, kind: StrokeKind) {
        self.add(Shape::rect_stroke(rect, radius, stroke, kind));
    }
}

/// A convex polygon approximating a triangle with circular rounded corners of radius `r`.
fn rounded_triangle(a: Pos2, b: Pos2, c: Pos2, r: f32) -> Vec<Pos2> {
    let corners = [a, b, c];
    let mut pts = Vec::with_capacity(24);
    for i in 0..3 {
        let prev = corners[(i + 2) % 3];
        let curr = corners[i];
        let next = corners[(i + 1) % 3];
        let d1 = (prev - curr).normalized();
        let d2 = (next - curr).normalized();
        let p1 = curr + d1 * r;
        let p2 = curr + d2 * r;
        for step in 0..=4 {
            let t = step as f32 / 4.0;
            let mt = 1.0 - t;
            // Quadratic Bezier round corner between p1, curr, and p2.
            let q = Pos2::new(
                mt * mt * p1.x + 2.0 * mt * t * curr.x + t * t * p2.x,
                mt * mt * p1.y + 2.0 * mt * t * curr.y + t * t * p2.y,
            );
            pts.push(q);
        }
    }
    pts
}

/// A rounded bar (a chain link) around (cx, cy): `half` its half length, `r` its end radius.
fn stadium(p: &impl Fn(f32, f32) -> Pos2, cx: f32, cy: f32, half: f32, r: f32, angle: f32) -> Vec<Pos2> {
    let (along, across) = (vec2(angle.cos(), angle.sin()), vec2(-angle.sin(), angle.cos()));
    let mut points = Vec::new();
    for (end, from) in [(half, -PI / 2.0), (-half, PI / 2.0)] {
        for i in 0..=12 {
            let a = from + PI * i as f32 / 12.0;
            let at = vec2(cx, cy) + along * (end + r * a.cos()) + across * (r * a.sin());
            points.push(p(at.x, at.y));
        }
    }
    points
}

/// Convex quads forming a solid filled crescent between the outer and inner circular arcs.
fn crescent_quads(p: &impl Fn(f32, f32) -> Pos2) -> Vec<Vec<Pos2>> {
    let (c1, r1) = (vec2(11.2, 12.8), 7.8_f32);
    let (c2, r2) = (vec2(15.8, 8.2), 6.2_f32);
    let d = (c2 - c1).length();
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let toward = (c2 - c1).angle();
    let alpha = (a / r1).clamp(-1.0, 1.0).acos();
    let steps = 28;
    let (from, to) = (toward + alpha, toward + TAU - alpha);
    let outer: Vec<Vec2> = (0..=steps)
        .map(|i| {
            let t = from + (to - from) * i as f32 / steps as f32;
            c1 + r1 * vec2(t.cos(), t.sin())
        })
        .collect();
    let (start, end) = (outer[0], outer[steps]);
    let s0 = (start - c2).angle();
    let mut e0 = (end - c2).angle();
    let mid = |s: f32, e: f32| {
        let m = (s + e) / 2.0;
        c2 + r2 * vec2(m.cos(), m.sin())
    };
    if e0 < s0 {
        e0 += TAU;
    }
    let (s_in, e_in) = if (mid(s0, e0) - c1).length() < r1 { (s0, e0) } else { (s0, e0 - TAU) };
    let inner: Vec<Vec2> = (0..=steps)
        .map(|i| {
            let t = s_in + (e_in - s_in) * i as f32 / steps as f32;
            c2 + r2 * vec2(t.cos(), t.sin())
        })
        .collect();
    let mut quads = Vec::with_capacity(steps);
    for i in 0..steps {
        let a = p(outer[i].x, outer[i].y);
        let b = p(outer[i + 1].x, outer[i + 1].y);
        let c = p(inner[i + 1].x, inner[i + 1].y);
        let d_pt = p(inner[i].x, inner[i].y);
        quads.push(vec![a, b, c, d_pt]);
    }
    quads
}

fn star(p: &impl Fn(f32, f32) -> Pos2) -> Vec<Pos2> {
    (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { 8.9 } else { 4.2 };
            let a = -PI / 2.0 + i as f32 * PI / 5.0;
            p(12.0 + r * a.cos(), 12.6 + r * a.sin())
        })
        .collect()
}

fn gear(p: &impl Fn(f32, f32) -> Pos2) -> Vec<Pos2> {
    let teeth = 8;
    let mut points = Vec::new();
    for i in 0..teeth {
        let a = i as f32 * TAU / teeth as f32;
        let w = TAU / teeth as f32;
        for (offset, r) in [(-0.30, 6.5), (-0.17, 8.8), (0.17, 8.8), (0.30, 6.5)] {
            let t = a + offset * w * 1.4;
            points.push(p(12.0 + r * t.cos(), 12.0 + r * t.sin()));
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 42] = [
        Icon::Search,
        Icon::Down,
        Icon::Up,
        Icon::Gamepad,
        Icon::Controller,
        Icon::Keyboard,
        Icon::StarOn,
        Icon::Play,
        Icon::Grid,
        Icon::Stop,
        Icon::Link,
        Icon::Unlink,
        Icon::Key,
        Icon::Power,
        Icon::Moon,
        Icon::Folder,
        Icon::Sliders,
        Icon::Info,
        Icon::Help,
        Icon::Pencil,
        Icon::Refresh,
        Icon::Trash,
        Icon::Star,
        Icon::StarOff,
        Icon::Eye,
        Icon::EyeOff,
        Icon::Monitor,
        Icon::Gear,
        Icon::Plus,
        Icon::Dots,
        Icon::Back,
        Icon::Mic,
        Icon::Lock,
        Icon::Video,
        Icon::Speaker,
        Icon::Network,
        Icon::Terminal,
        Icon::App,
        Icon::Close,
        Icon::Check,
        Icon::Backspace,
        Icon::Download,
    ];

    #[test]
    fn every_icon_draws_inside_its_square() {
        for size in [16.0, 24.0, 40.0] {
            let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(size));
            for icon in ALL {
                let shapes = shapes(icon, rect, Color32::WHITE);
                assert!(!shapes.is_empty(), "{icon:?} draws nothing");
                let bounds = shapes
                    .iter()
                    .fold(Rect::NOTHING, |b, s| b.union(s.visual_bounding_rect()));
                assert!(
                    rect.expand(1.0).contains_rect(bounds),
                    "{icon:?} at {size} spills out of its square: {bounds:?}"
                );
            }
        }
    }
}
