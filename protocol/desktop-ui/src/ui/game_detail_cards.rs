//! Modular Game Detail cards: compact horizontal IGDB rating rows (38 pt hollow arc rings +
//! bold tabular scores + right-aligned counts) and Publisher / Specs metadata rendered on smoked
//! liquid-glass detail surfaces.

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::{Color32, Context, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use nightjar_policy::game_info::cache::Facts;

use super::design_tokens as t;
use super::glass;
use crate::theme::{
    Look, ON_SURFACE, ON_SURFACE_VARIANT, bold, high_contrast, look, regular, semibold,
};

/// Translated labels and pre-formatted rows passed from `ui/game.rs` so the localization table
/// scanner tracks every visible string in these modular detail cards.
pub(super) struct DetailCardData<'a> {
    pub more_details: &'a str,
    pub rating_title: &'a str,
    pub member_label: &'a str,
    pub member_count: Option<String>,
    pub critic_label: &'a str,
    pub critic_count: Option<String>,
    pub publisher_label: &'a str,
    pub publisher_name: Option<String>,
    pub spec_rows: Vec<(String, String)>,
}

const CARD_RADIUS: f32 = 20.0;
const CARD_PAD: f32 = 18.0;
const CARD_GAP: f32 = 14.0;
/// Compact 38 pt hollow circular arc ring matching editorial horizontal rating rows.
pub(super) const RING_DIAMETER: f32 = 38.0;
pub(super) const RING_STROKE: f32 = 3.6;
const RATING_ROW_H: f32 = 44.0;

/// Returns whether `facts` has any content to show in the modular `More details` cards.
/// `facts.summary` renders in the upper editorial band beside the primary action pills, so a
/// summary-only `Facts` record produces no lower detail cards.
pub(super) fn has_detail_cards(facts: &Facts) -> bool {
    facts.rating.is_some()
        || facts.aggregated_rating.is_some()
        || facts.release_year.is_some()
        || facts
            .publisher
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        || facts.genres.iter().any(|g| !g.trim().is_empty())
        || facts.themes.iter().any(|t| !t.trim().is_empty())
        || facts.hastily.is_some()
        || facts.normally.is_some()
        || facts.completely.is_some()
}

/// Formats an IGDB rating/review count compactly (e.g. `394200` -> `"394k"`, `12500` -> `"12.5k"`).
pub(super) fn format_count(count: u32) -> String {
    if count >= 1_000_000 {
        let m = count as f64 / 1_000_000.0;
        if m >= 10.0 {
            format!("{:.0}M", m)
        } else {
            format!("{:.1}M", m)
        }
    } else if count >= 100_000 {
        format!("{}k", (count + 500) / 1_000)
    } else if count >= 1_000 {
        let k = count as f64 / 1_000.0;
        let rounded = (k * 10.0).round() / 10.0;
        if (rounded - rounded.round()).abs() < 0.05 {
            format!("{:.0}k", rounded)
        } else {
            format!("{:.1}k", rounded)
        }
    } else {
        count.to_string()
    }
}

/// Semantic arc color for a 0–100 score in the active [`Look`].
pub(super) fn rating_color(score: u8) -> Color32 {
    let day = look() == Look::Day;
    if score >= 75 {
        if day {
            t::DAY_RATING_GOOD
        } else {
            t::RATING_GOOD
        }
    } else if score >= 50 {
        if day {
            t::DAY_RATING_MID
        } else {
            t::RATING_MID
        }
    } else if day {
        t::DAY_RATING_LOW
    } else {
        t::RATING_LOW
    }
}

/// Paints a sculpted translucent smoked-glass detail card (`DETAIL_CARD_FILL` + subtle top
/// catchlight + crisp 1 px specular top bevel).
fn paint_card_box(ui: &Ui, rect: Rect) {
    let ctx = ui.ctx();
    let mut out = Vec::new();
    if high_contrast() {
        glass::solid(&mut out, ctx, rect, CARD_RADIUS, t::SOLID_GROUP_FILL);
        glass::rim(&mut out, ctx, rect, CARD_RADIUS, 1.5, &|_| t::HC_COLOR_RIM);
    } else if look() == Look::Day {
        glass::solid(&mut out, ctx, rect, CARD_RADIUS, t::DAY_DETAIL_CARD_FILL);
        glass::rim(&mut out, ctx, rect, CARD_RADIUS, 1.0, &|_| {
            t::DAY_DETAIL_CARD_RIM
        });
    } else {
        glass::solid(&mut out, ctx, rect, CARD_RADIUS, t::DETAIL_CARD_FILL);
        let sheen = glass::gradient(
            rect,
            180.0,
            &[
                (0.0, Color32::from_rgba_premultiplied(12, 14, 18, 12)),
                (0.28, Color32::TRANSPARENT),
                (1.0, Color32::TRANSPARENT),
            ],
        );
        glass::shaded(&mut out, ctx, rect, CARD_RADIUS, &[0.28], &sheen);
        let top_catch = Color32::from_rgba_unmultiplied(255, 255, 255, 58);
        let mid_rim = Color32::from_rgba_unmultiplied(255, 255, 255, 22);
        let bot_rim = Color32::from_rgba_unmultiplied(255, 255, 255, 28);
        let rim_grad = glass::gradient(
            rect,
            180.0,
            &[(0.0, top_catch), (0.32, mid_rim), (0.85, mid_rim), (1.0, bot_rim)],
        );
        glass::rim(&mut out, ctx, rect, CARD_RADIUS, 1.0, &rim_grad);
    }
    ui.painter().extend(out);
}

/// Builds the anti-aliased hollow circular arc ring gauge shapes for a `0..=100` score.
pub(super) fn rating_ring_shapes(
    _ctx: &Context,
    center: Pos2,
    diameter: f32,
    stroke_w: f32,
    score: u8,
) -> Vec<Shape> {
    let mut out = Vec::new();
    let clamped = score.min(100);
    let radius = (diameter - stroke_w) / 2.0;
    let track = if high_contrast() {
        t::HC_COLOR_RIM.gamma_multiply(0.35)
    } else if look() == Look::Day {
        t::DAY_RATING_RING_TRACK
    } else {
        t::RATING_RING_TRACK
    };
    out.push(Shape::circle_stroke(
        center,
        radius,
        Stroke::new(stroke_w, track),
    ));

    if clamped > 0 {
        let color = rating_color(clamped);
        let sweep = (f32::from(clamped) / 100.0) * TAU;
        let steps = ((sweep / TAU * 64.0).ceil() as usize).max(12);
        let start_a = -FRAC_PI_2;
        let pts: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let a = start_a + sweep * (i as f32 / steps as f32);
                center + vec2(radius * a.cos(), radius * a.sin())
            })
            .collect();
        let cap_r = stroke_w * 0.48;
        if let Some(&first) = pts.first() {
            out.push(Shape::circle_filled(first, cap_r, color));
        }
        if let Some(&last) = pts.last() {
            out.push(Shape::circle_filled(last, cap_r, color));
        }
        out.push(Shape::line(pts, Stroke::new(stroke_w, color)));
    }
    out
}

/// Paints the `More details` heading and modular smoked-glass detail cards (compact horizontal
/// IGDB rating rows + Publisher & Specs card). Returns the bottom y coordinate reached.
pub(super) fn paint_more_details(
    ui: &Ui,
    facts: &Facts,
    data: &DetailCardData<'_>,
    left: f32,
    right: f32,
    mut y: f32,
) -> f32 {
    if !has_detail_cards(facts) {
        return y;
    }
    let width = (right - left).max(160.0);

    // Section heading in Figtree Bold.
    let heading = ui.painter().layout_no_wrap(
        data.more_details.to_owned(),
        bold(t::TYPE_SECTION_SIZE),
        *ON_SURFACE,
    );
    ui.painter()
        .galley(pos2(left, y), heading.clone(), *ON_SURFACE);
    y += heading.size().y + 12.0;

    // 1. Compact IGDB Ratings card with sleek horizontal 38 pt arc ring rows.
    if facts.rating.is_some() || facts.aggregated_rating.is_some() {
        y = paint_ratings_card(ui, facts, data, left, width, y) + CARD_GAP;
    }

    // 2. Compact Publisher & Specs card.
    if data.publisher_name.is_some() || !data.spec_rows.is_empty() {
        y = paint_specs_card(
            ui,
            data.publisher_label,
            data.publisher_name.as_deref(),
            &data.spec_rows,
            left,
            width,
            y,
        ) + CARD_GAP;
    }

    y
}

fn paint_ratings_card(
    ui: &Ui,
    facts: &Facts,
    data: &DetailCardData<'_>,
    left: f32,
    width: f32,
    top: f32,
) -> f32 {
    let ctx = ui.ctx();
    let title = ui
        .painter()
        .layout_no_wrap(data.rating_title.to_owned(), bold(15.5), *ON_SURFACE);
    let source = ui
        .painter()
        .layout_no_wrap("IGDB.com".to_owned(), regular(12.0), *ON_SURFACE_VARIANT);

    let mut rows: Vec<(u8, String, Option<String>)> = Vec::new();
    if let Some(score) = facts.rating {
        rows.push((score, data.member_label.to_owned(), data.member_count.clone()));
    }
    if let Some(score) = facts.aggregated_rating {
        rows.push((score, data.critic_label.to_owned(), data.critic_count.clone()));
    }

    let header_h = title.size().y.max(source.size().y);
    let row_gap = 12.0;
    let rows_h = rows.len() as f32 * RATING_ROW_H
        + rows.len().saturating_sub(1) as f32 * row_gap;
    let card_h = CARD_PAD + header_h + 14.0 + rows_h + CARD_PAD;
    let rect = Rect::from_min_size(pos2(left, top), vec2(width, card_h));
    paint_card_box(ui, rect);

    let title_y = rect.top() + CARD_PAD;
    ui.painter()
        .galley(pos2(rect.left() + CARD_PAD, title_y), title, *ON_SURFACE);
    ui.painter().galley(
        pos2(rect.right() - CARD_PAD - source.size().x, title_y + 2.0),
        source,
        *ON_SURFACE_VARIANT,
    );

    let mut cur_y = title_y + header_h + 14.0;
    for (idx, (score, label, count)) in rows.into_iter().enumerate() {
        if idx > 0 {
            ui.painter().hline(
                rect.left() + CARD_PAD..=rect.right() - CARD_PAD,
                cur_y - row_gap / 2.0,
                Stroke::new(1.0, crate::theme::shade::TINT_SEPARATOR.get()),
            );
        }
        let cy = cur_y + RATING_ROW_H / 2.0;
        let ring_cx = rect.left() + CARD_PAD + RING_DIAMETER / 2.0;
        let shapes = rating_ring_shapes(ctx, pos2(ring_cx, cy), RING_DIAMETER, RING_STROKE, score);
        ui.painter().extend(shapes);

        // Bold tabular score + crisp rating label beside the hollow ring.
        let score_x = rect.left() + CARD_PAD + RING_DIAMETER + 14.0;
        let score_g = ui
            .painter()
            .layout_no_wrap(score.to_string(), bold(21.0), *ON_SURFACE);
        let score_w = score_g.size().x.max(28.0);
        ui.painter().galley(
            pos2(score_x, cy - score_g.size().y / 2.0),
            score_g,
            *ON_SURFACE,
        );

        let count_g = count.map(|c| {
            ui.painter()
                .layout_no_wrap(c, regular(12.5), *ON_SURFACE_VARIANT)
        });
        let right_edge = rect.right() - CARD_PAD;
        let count_w = count_g.as_ref().map_or(0.0, |g| g.size().x + 12.0);
        let label_x = score_x + score_w + 10.0;
        let label_room = (right_edge - count_w - label_x).max(40.0);
        let mut label_job =
            egui::text::LayoutJob::simple_singleline(label, semibold(14.0), *ON_SURFACE);
        label_job.wrap = egui::text::TextWrapping::truncate_at_width(label_room);
        let label_g = ui.painter().layout_job(label_job);
        ui.painter().galley(
            pos2(label_x, cy - label_g.size().y / 2.0),
            label_g,
            *ON_SURFACE,
        );
        if let Some(cg) = count_g {
            ui.painter().galley(
                pos2(right_edge - cg.size().x, cy - cg.size().y / 2.0),
                cg,
                *ON_SURFACE_VARIANT,
            );
        }

        cur_y += RATING_ROW_H + row_gap;
    }

    rect.bottom()
}

fn paint_specs_card(
    ui: &Ui,
    publisher_label: &str,
    publisher_name: Option<&str>,
    rows: &[(String, String)],
    left: f32,
    width: f32,
    top: f32,
) -> f32 {
    let inner_w = (width - 2.0 * CARD_PAD).max(80.0);
    let two_col = inner_w >= 320.0;
    let col_gap = 18.0;
    let half_w = if two_col {
        ((inner_w - col_gap) / 2.0).floor()
    } else {
        inner_w
    };

    // Publisher editorial header if available.
    let pub_header = publisher_name.map(|name| {
        let cap = ui
            .painter()
            .layout_no_wrap(publisher_label.to_owned(), semibold(12.0), *ON_SURFACE_VARIANT);
        let val = ui
            .painter()
            .layout(name.to_owned(), bold(18.0), *ON_SURFACE, inner_w);
        (cap, val)
    });

    // Partition specs into short 2-col pairs (e.g. Released + Genres) and full-width rows (e.g. long Time to beat).
    struct LaidCell {
        key: std::sync::Arc<egui::Galley>,
        val: std::sync::Arc<egui::Galley>,
        h: f32,
    }
    enum SpecBand {
        Full(LaidCell),
        Pair(LaidCell, LaidCell),
    }

    let layout_cell = |k: &str, v: &str, w: f32| -> LaidCell {
        let key = ui
            .painter()
            .layout_no_wrap(k.to_owned(), semibold(12.0), *ON_SURFACE_VARIANT);
        let val = ui
            .painter()
            .layout(v.to_owned(), semibold(14.0), *ON_SURFACE, w);
        let h = key.size().y + 3.0 + val.size().y;
        LaidCell { key, val, h }
    };

    let mut bands: Vec<SpecBand> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let (k, v) = &rows[i];
        let is_long = v.chars().count() > 28;
        if two_col && !is_long && i + 1 < rows.len() && rows[i + 1].1.chars().count() <= 28 {
            let a = layout_cell(k, v, half_w);
            let b = layout_cell(&rows[i + 1].0, &rows[i + 1].1, half_w);
            bands.push(SpecBand::Pair(a, b));
            i += 2;
        } else {
            bands.push(SpecBand::Full(layout_cell(k, v, inner_w)));
            i += 1;
        }
    }

    let mut content_h = 0.0;
    if let Some((cap, val)) = &pub_header {
        content_h += cap.size().y + 3.0 + val.size().y;
        if !bands.is_empty() {
            content_h += 16.0;
        }
    }
    for (idx, band) in bands.iter().enumerate() {
        if idx > 0 {
            content_h += 14.0;
        }
        content_h += match band {
            SpecBand::Full(c) => c.h,
            SpecBand::Pair(a, b) => a.h.max(b.h),
        };
    }

    let card_h = CARD_PAD + content_h + CARD_PAD;
    let rect = Rect::from_min_size(pos2(left, top), vec2(width, card_h));
    paint_card_box(ui, rect);

    let mut cur_y = rect.top() + CARD_PAD;
    if let Some((cap, val)) = pub_header {
        let cap_h = cap.size().y;
        let val_h = val.size().y;
        ui.painter()
            .galley(pos2(rect.left() + CARD_PAD, cur_y), cap, *ON_SURFACE_VARIANT);
        ui.painter()
            .galley(pos2(rect.left() + CARD_PAD, cur_y + cap_h + 3.0), val, *ON_SURFACE);
        cur_y += cap_h + 3.0 + val_h;
        if !bands.is_empty() {
            ui.painter().hline(
                rect.left() + CARD_PAD..=rect.right() - CARD_PAD,
                cur_y + 8.0,
                Stroke::new(1.0, crate::theme::shade::TINT_SEPARATOR.get()),
            );
            cur_y += 16.0;
        }
    }

    let paint_cell = |cell: LaidCell, x: f32, y: f32| {
        let kh = cell.key.size().y;
        ui.painter()
            .galley(pos2(x, y), cell.key, *ON_SURFACE_VARIANT);
        ui.painter()
            .galley(pos2(x, y + kh + 3.0), cell.val, *ON_SURFACE);
    };

    for (idx, band) in bands.into_iter().enumerate() {
        if idx > 0 {
            ui.painter().hline(
                rect.left() + CARD_PAD..=rect.right() - CARD_PAD,
                cur_y - 7.0,
                Stroke::new(1.0, crate::theme::shade::TINT_SEPARATOR.get()),
            );
        }
        match band {
            SpecBand::Full(cell) => {
                let h = cell.h;
                paint_cell(cell, rect.left() + CARD_PAD, cur_y);
                cur_y += h + 14.0;
            }
            SpecBand::Pair(a, b) => {
                let h = a.h.max(b.h);
                paint_cell(a, rect.left() + CARD_PAD, cur_y);
                paint_cell(b, rect.left() + CARD_PAD + half_w + col_gap, cur_y);
                cur_y += h + 14.0;
            }
        }
    }

    rect.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_rating_counts_compactly() {
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1k");
        assert_eq!(format_count(12_500), "12.5k");
        assert_eq!(format_count(394_200), "394k");
        assert_eq!(format_count(1_450_000), "1.4M");
    }

    #[test]
    fn rating_colors_follow_thresholds() {
        crate::theme::own_palette();
        assert_eq!(rating_color(92), t::RATING_GOOD);
        assert_eq!(rating_color(75), t::RATING_GOOD);
        assert_eq!(rating_color(64), t::RATING_MID);
        assert_eq!(rating_color(38), t::RATING_LOW);
    }

    #[test]
    fn rating_ring_shapes_stay_within_diameter() {
        crate::theme::own_palette();
        let ctx = Context::default();
        let center = pos2(120.0, 120.0);
        let mut shapes = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            shapes = rating_ring_shapes(ui.ctx(), center, RING_DIAMETER, RING_STROKE, 88);
        });
        out.textures_delta.clear();
        assert!(shapes.len() >= 4, "track, end caps, and arc line");
        let box_rect = Rect::from_center_size(center, vec2(RING_DIAMETER, RING_DIAMETER)).expand(2.0);
        for shape in shapes {
            let b = shape.visual_bounding_rect();
            assert!(
                box_rect.contains_rect(b),
                "ring spilled: {b:?} vs {box_rect:?}"
            );
        }
    }

    #[test]
    fn has_detail_cards_skips_summary_only_facts() {
        let mut facts = Facts::default();
        assert!(!has_detail_cards(&facts));
        facts.summary = Some("Only a synopsis with no ratings or specs.".into());
        assert!(!has_detail_cards(&facts));
        facts.publisher = Some("   ".into());
        assert!(!has_detail_cards(&facts));
        facts.publisher = Some("Studio Ruby".into());
        assert!(has_detail_cards(&facts));
        facts.publisher = None;
        facts.rating = Some(91);
        assert!(has_detail_cards(&facts));
        facts.rating = None;
        facts.genres.push("RPG".into());
        assert!(has_detail_cards(&facts));
    }
}
