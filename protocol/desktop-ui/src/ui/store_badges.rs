//! Corner store micro-badges and inline vector store glyphs for game covers, popovers, and details.

use std::f32::consts::{PI, TAU};

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};

use super::design_tokens as t;
use crate::theme::high_contrast;

/// Storefront / launcher source represented by a vector micro-glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StoreKind {
    Steam,
    Xbox,
    Epic,
    PlayStation,
    Gog,
    Ea,
    Ubisoft,
    BattleNet,
    Playnite,
    Pc,
}

impl StoreKind {
    /// Resolves a host store key or display name into a [`StoreKind`].
    pub fn from_key(key: Option<&str>) -> Self {
        let Some(raw) = key.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::Pc;
        };
        let lower = raw.to_ascii_lowercase();
        if lower.contains("steam") {
            Self::Steam
        } else if lower.contains("xbox")
            || lower.contains("microsoft")
            || lower.contains("msstore")
            || lower.contains("gamepass")
            || lower == "uwp"
        {
            Self::Xbox
        } else if lower.contains("epic") || lower == "egs" {
            Self::Epic
        } else if lower.contains("playstation") || lower.contains("psn") || lower == "ps" {
            Self::PlayStation
        } else if lower.contains("gog") || lower.contains("galaxy") {
            Self::Gog
        } else if lower == "ea"
            || lower.starts_with("ea ")
            || lower.starts_with("ea_")
            || lower.contains("origin")
            || lower.contains("electronic")
        {
            Self::Ea
        } else if lower.contains("ubisoft") || lower.contains("uplay") {
            Self::Ubisoft
        } else if lower.contains("battle") || lower.contains("blizzard") || lower == "bnet" {
            Self::BattleNet
        } else if lower.contains("playnite") {
            Self::Playnite
        } else {
            Self::Pc
        }
    }
}

/// Default diameter of a vivid circular corner store badge on a cover card.
pub const CORNER_BADGE_SIZE: f32 = 24.0;

/// Branded circular badge background color for each storefront so corner badges pop crisply
/// over both light and dark cover artwork.
pub fn brand_fill(kind: StoreKind) -> Color32 {
    match kind {
        StoreKind::Steam => Color32::from_rgb(0x1B, 0x28, 0x38),
        StoreKind::Xbox => Color32::from_rgb(0x10, 0x7C, 0x10),
        StoreKind::PlayStation => Color32::from_rgb(0x00, 0x43, 0x9C),
        StoreKind::Epic => Color32::from_rgb(0x23, 0x26, 0x2F),
        StoreKind::Gog => Color32::from_rgb(0x6E, 0x2C, 0x91),
        StoreKind::Ea => Color32::from_rgb(0xCC, 0x22, 0x22),
        StoreKind::Ubisoft => Color32::from_rgb(0x24, 0x52, 0xB8),
        StoreKind::BattleNet => Color32::from_rgb(0x00, 0x74, 0xE0),
        StoreKind::Playnite => Color32::from_rgb(0x2A, 0x2F, 0x3D),
        StoreKind::Pc => Color32::from_rgb(0x33, 0x41, 0x55),
    }
}

/// Shapes for a vivid branded circular corner store badge (`24 pt`) with crisp glass rim & shadow.
pub fn corner_badge_shapes(rect: Rect, store_key: Option<&str>) -> Vec<Shape> {
    let kind = StoreKind::from_key(store_key);
    let radius = rect.width().min(rect.height()) * 0.5;
    let center = rect.center();
    let (fill, rim_color, rim_w, ink) = if high_contrast() {
        (Color32::BLACK, t::HC_COLOR_RIM, 1.5, Color32::WHITE)
    } else {
        (
            brand_fill(kind),
            Color32::from_rgba_unmultiplied(255, 255, 255, 118),
            1.15,
            Color32::WHITE,
        )
    };
    let mut out = Vec::with_capacity(14);
    if !high_contrast() {
        out.push(Shape::circle_filled(
            center + vec2(0.0, 1.5),
            radius + 0.6,
            Color32::from_black_alpha(120),
        ));
    }
    out.push(Shape::circle_filled(center, radius, fill));
    out.push(Shape::circle_stroke(
        center,
        (radius - rim_w * 0.5).max(1.0),
        Stroke::new(rim_w, rim_color),
    ));
    let inset = (rect.width().min(rect.height()) * 0.21).max(3.5);
    out.extend(glyph_shapes(rect.shrink(inset), kind, ink));
    out
}

/// Paints a store glyph directly into `rect` in `color` (for popovers and metadata strips).
pub fn paint_glyph(painter: &Painter, rect: Rect, kind: StoreKind, color: Color32) {
    painter.extend(glyph_shapes(rect, kind, color));
}

/// Vector shapes for `kind` inside square `rect` on a 24-unit optical grid.
pub fn glyph_shapes(rect: Rect, kind: StoreKind, color: Color32) -> Vec<Shape> {
    let mut out = Vec::new();
    let s = rect.width().min(rect.height()) / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * s);
    let p = |x: f32, y: f32| origin + vec2(x, y) * s;
    let stroke = Stroke::new((2.0 * s).max(1.1), color);
    let thin = Stroke::new((1.65 * s).max(1.0), color);
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| -> Vec<Pos2> {
        let steps = ((to - from).abs() / TAU * 36.0).ceil().max(5.0) as usize;
        (0..=steps)
            .map(|i| from + (to - from) * i as f32 / steps as f32)
            .map(|a| p(cx + r * a.cos(), cy + r * a.sin()))
            .collect()
    };

    match kind {
        StoreKind::Steam => {
            // Iconic diagonal crank connecting upper-right socket ring and lower-left pivot ring.
            out.push(Shape::circle_stroke(p(15.2, 8.6), 4.5 * s, stroke));
            out.push(Shape::circle_filled(p(15.2, 8.6), 1.9 * s, color));
            out.push(Shape::circle_stroke(p(8.6, 15.6), 3.3 * s, stroke));
            out.push(Shape::circle_filled(p(8.6, 15.6), 1.3 * s, color));
            out.push(Shape::line_segment(
                [p(12.2, 11.8), p(10.6, 13.4)],
                Stroke::new((2.6 * s).max(1.4), color),
            ));
            out.push(Shape::line_segment(
                [p(3.2, 13.2), p(6.0, 14.5)],
                Stroke::new((2.4 * s).max(1.3), color),
            ));
        }
        StoreKind::Xbox => {
            // Crisp sphere with intersecting sweeping X arcs.
            out.push(Shape::circle_stroke(p(12.0, 12.0), 8.6 * s, thin));
            out.push(Shape::line(
                vec![p(6.4, 6.8), p(12.0, 11.5), p(17.6, 17.2)],
                stroke,
            ));
            out.push(Shape::line(
                vec![p(17.6, 6.8), p(12.0, 11.5), p(6.4, 17.2)],
                stroke,
            ));
        }
        StoreKind::Epic => {
            // Shield crest with clean geometric E bars.
            out.push(Shape::closed_line(
                vec![
                    p(5.2, 3.6),
                    p(18.8, 3.6),
                    p(18.8, 15.4),
                    p(12.0, 20.6),
                    p(5.2, 15.4),
                ],
                thin,
            ));
            out.push(Shape::line(
                vec![p(15.0, 7.6), p(9.2, 7.6), p(9.2, 14.6), p(15.0, 14.6)],
                thin,
            ));
            out.push(Shape::line_segment([p(9.2, 11.1), p(14.0, 11.1)], thin));
        }
        StoreKind::PlayStation => {
            // Upright P stem + loop and sweeping base ribbon.
            out.push(Shape::line(
                vec![
                    p(10.8, 18.8),
                    p(10.8, 5.2),
                    p(14.8, 6.4),
                    p(15.6, 9.6),
                    p(12.8, 11.2),
                ],
                stroke,
            ));
            out.push(Shape::line(vec![p(4.0, 15.2), p(8.8, 13.6)], stroke));
            out.push(Shape::line(
                vec![p(13.2, 16.4), p(19.6, 14.2), p(16.0, 12.6)],
                stroke,
            ));
        }
        StoreKind::Gog => {
            // Rounded square badge with clean geometric G.
            out.push(Shape::rect_stroke(
                Rect::from_min_max(p(3.6, 3.6), p(20.4, 20.4)),
                CornerRadius::same((4.5 * s) as u8),
                thin,
                StrokeKind::Middle,
            ));
            out.push(Shape::line(
                arc(12.0, 12.0, 4.6, -0.55, 1.55 * PI + 0.35),
                stroke,
            ));
            out.push(Shape::line(
                vec![p(12.4, 12.0), p(16.6, 12.0), p(16.6, 15.2)],
                stroke,
            ));
        }
        StoreKind::Ea => {
            // Forward-slanted geometric E + A monogram.
            out.push(Shape::line(
                vec![p(10.6, 8.0), p(5.4, 8.0), p(4.0, 16.0), p(9.4, 16.0)],
                thin,
            ));
            out.push(Shape::line_segment([p(4.8, 12.0), p(9.4, 12.0)], thin));
            out.push(Shape::line(
                vec![p(11.4, 16.0), p(15.8, 8.0), p(19.6, 16.0)],
                thin,
            ));
            out.push(Shape::line_segment([p(13.2, 13.2), p(18.0, 13.2)], thin));
        }
        StoreKind::Ubisoft => {
            // Concentric swirl spiral.
            out.push(Shape::line(arc(12.0, 12.2, 8.0, -0.35, 1.48 * PI), stroke));
            out.push(Shape::line(arc(12.2, 12.4, 4.6, 0.2, 1.65 * PI), thin));
            out.push(Shape::circle_filled(p(12.0, 12.6), 1.6 * s, color));
        }
        StoreKind::BattleNet => {
            // Triple orbital rings around central core.
            out.push(Shape::circle_filled(p(12.0, 12.0), 2.1 * s, color));
            for angle in [0.0_f32, PI / 3.0, 2.0 * PI / 3.0] {
                let (ca, sa) = (angle.cos(), angle.sin());
                let pts: Vec<Pos2> = (0..=24)
                    .map(|i| {
                        let t = i as f32 / 24.0 * TAU;
                        let ex = 8.2 * t.cos();
                        let ey = 3.5 * t.sin();
                        p(12.0 + ex * ca - ey * sa, 12.0 + ex * sa + ey * ca)
                    })
                    .collect();
                out.push(Shape::closed_line(
                    pts,
                    Stroke::new((1.35 * s).max(0.9), color),
                ));
            }
        }
        StoreKind::Playnite => {
            // Shield frame with filled play chevron.
            out.push(Shape::closed_line(
                vec![
                    p(5.2, 4.2),
                    p(18.8, 4.2),
                    p(18.8, 14.0),
                    p(12.0, 20.2),
                    p(5.2, 14.0),
                ],
                thin,
            ));
            out.push(Shape::convex_polygon(
                vec![p(9.6, 8.2), p(15.6, 11.8), p(9.6, 15.4)],
                color,
                Stroke::NONE,
            ));
        }
        StoreKind::Pc => {
            // Sleek monitor with solid stand.
            out.push(Shape::rect_stroke(
                Rect::from_min_max(p(3.4, 4.8), p(20.6, 15.6)),
                CornerRadius::same((2.2 * s) as u8),
                stroke,
                StrokeKind::Middle,
            ));
            out.push(Shape::line_segment([p(12.0, 15.8), p(12.0, 19.2)], stroke));
            out.push(Shape::line_segment([p(7.6, 19.2), p(16.4, 19.2)], stroke));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STORES: [StoreKind; 10] = [
        StoreKind::Steam,
        StoreKind::Xbox,
        StoreKind::Epic,
        StoreKind::PlayStation,
        StoreKind::Gog,
        StoreKind::Ea,
        StoreKind::Ubisoft,
        StoreKind::BattleNet,
        StoreKind::Playnite,
        StoreKind::Pc,
    ];

    #[test]
    fn resolves_known_store_keys_and_falls_back_to_pc() {
        assert_eq!(StoreKind::from_key(Some("steam")), StoreKind::Steam);
        assert_eq!(StoreKind::from_key(Some("Xbox")), StoreKind::Xbox);
        assert_eq!(
            StoreKind::from_key(Some("microsoft_store")),
            StoreKind::Xbox
        );
        assert_eq!(StoreKind::from_key(Some("epic")), StoreKind::Epic);
        assert_eq!(
            StoreKind::from_key(Some("PlayStation")),
            StoreKind::PlayStation
        );
        assert_eq!(StoreKind::from_key(Some("gog")), StoreKind::Gog);
        assert_eq!(StoreKind::from_key(Some("ea")), StoreKind::Ea);
        assert_eq!(StoreKind::from_key(Some("ubisoft")), StoreKind::Ubisoft);
        assert_eq!(StoreKind::from_key(Some("battlenet")), StoreKind::BattleNet);
        assert_eq!(StoreKind::from_key(Some("playnite")), StoreKind::Playnite);
        assert_eq!(StoreKind::from_key(None), StoreKind::Pc);
        assert_eq!(StoreKind::from_key(Some("desktop")), StoreKind::Pc);
    }

    #[test]
    fn every_store_glyph_stays_inside_its_bounds() {
        for size in [14.0, 20.0, 32.0] {
            let rect = Rect::from_min_size(Pos2::new(50.0, 50.0), Vec2::splat(size));
            for kind in ALL_STORES {
                let shapes = glyph_shapes(rect, kind, Color32::WHITE);
                assert!(!shapes.is_empty(), "{kind:?} draws nothing");
                let bounds = shapes
                    .iter()
                    .fold(Rect::NOTHING, |b, s| b.union(s.visual_bounding_rect()));
                assert!(
                    rect.expand(1.5).contains_rect(bounds),
                    "{kind:?} at {size} spills out: {bounds:?}"
                );
            }
        }
    }
}
