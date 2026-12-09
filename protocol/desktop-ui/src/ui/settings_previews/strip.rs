//! Compact horizontal Obsidian Ruby visual preview chips for the `Recommended` Settings landing
//! page: live spring-animated miniature diagrams for **Pacing**, **Video fit**, and **HDR**.

use super::{Ink, Picture};
use crate::config::Settings;
use crate::strings::tr;
use crate::theme::{
    high_contrast, radius, regular, semibold, shade, space, text, ACCENT_TEXT, MOON, ON_SURFACE,
    ON_SURFACE_VARIANT, OUTLINE_VARIANT, SURFACE_LOW,
};
use crate::ui::settings::{
    simple_caps, simple_hdr_name, simple_row_custom, simple_smoothness_name, simple_state,
    SimpleRow,
};
use crate::ui::{glass, spring, Display};
use egui::{pos2, vec2, CornerRadius, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

/// Compact horizontal chip height (roughly half the old 132 px vertical preview cards).
const CHIP_H: f32 = 68.0;
const DIAGRAM_W: f32 = 76.0;
const CHIP_PAD: f32 = 10.0;
const CHIP_GAP: f32 = 10.0;

struct StripChip<'a> {
    key: &'static str,
    title: &'a str,
    value: String,
    picture: Picture,
}

/// Draws the 3 compact horizontal visual chips (`Pacing`, `Video fit`, `HDR`) at the top of `Recommended`.
pub(in crate::ui) fn recommended_strip(
    ui: &mut Ui,
    s: &Settings,
    display: &Display,
    vrr_offered: bool,
    hdr_display: bool,
) {
    let caps = simple_caps(display, hdr_display, vrr_offered);
    let (choices, _) = simple_state(s, display, &caps, vrr_offered);
    let smoothness_custom = simple_row_custom(s, display, &caps, vrr_offered, SimpleRow::Smoothness);
    let hdr_custom = simple_row_custom(s, display, &caps, vrr_offered, SimpleRow::Hdr);

    let smoothness_val = if smoothness_custom {
        tr("Custom").to_owned()
    } else {
        tr(simple_smoothness_name(choices.smoothness)).to_owned()
    };
    let vrr_active = s.vrr && vrr_offered && s.window_mode != crate::config::WindowMode::Windowed;
    let pacing_pic = if vrr_active {
        Picture::PacingVrr
    } else {
        Picture::Pacing(s.frame_pacing, s.vsync)
    };

    let hdr_mode = if hdr_custom {
        if s.hdr { tr("On") } else { tr("Off") }
    } else {
        tr(simple_hdr_name(choices.hdr))
    };
    let hdr_effective = s.hdr
        || (!hdr_custom
            && choices.hdr == nightjar_policy::simple_profile::Hdr::Auto
            && hdr_display);

    let chips = [
        StripChip {
            key: "pacing",
            title: tr("Pacing"),
            value: smoothness_val,
            picture: pacing_pic,
        },
        StripChip {
            key: "video_fit",
            title: tr("Video fit"),
            value: tr(s.video_scaling.label()).to_owned(),
            picture: Picture::Screen {
                scaling: s.video_scaling,
                top: s.align_video_top,
            },
        },
        StripChip {
            key: "hdr",
            title: tr("HDR"),
            value: hdr_mode.to_owned(),
            picture: Picture::Tone { hdr: hdr_effective },
        },
    ];

    let avail = ui.available_width().clamp(180.0, crate::ui::SETTINGS_W);
    let cols = if avail >= 600.0 {
        3
    } else if avail >= 390.0 {
        2
    } else {
        1
    };
    let rows_count = chips.len().div_ceil(cols);
    let total_h =
        rows_count as f32 * CHIP_H + (rows_count.saturating_sub(1)) as f32 * CHIP_GAP;
    let (strip_rect, _) = ui.allocate_exact_size(vec2(avail, total_h), Sense::hover());

    for (idx, chip) in chips.iter().enumerate() {
        let row = idx / cols;
        let col = idx % cols;
        let row_cols = if row + 1 == rows_count {
            chips.len() - row * cols
        } else {
            cols
        };
        let chip_w =
            (avail - (row_cols.saturating_sub(1)) as f32 * CHIP_GAP) / row_cols as f32;
        let x = strip_rect.left() + col as f32 * (chip_w + CHIP_GAP);
        let y = strip_rect.top() + row as f32 * (CHIP_H + CHIP_GAP);
        let rect = Rect::from_min_size(pos2(x, y), vec2(chip_w, CHIP_H));
        paint_chip(ui, rect, chip);
    }
}

fn paint_chip(ui: &mut Ui, rect: Rect, chip: &StripChip<'_>) {
    let id = Id::unique(("recommended-preview", chip.key));
    let resp = ui.interact(rect, id.with("a11y"), Sense::hover());
    let a11y_label = format!("{}: {}", chip.title, chip.value);
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::Role::Image, true, &a11y_label));

    let mut pose = chip.picture.pose();
    for (at, value) in pose.iter_mut().enumerate().take(chip.picture.numbers()) {
        *value = spring::animate(ui.ctx(), id.with(at), *value, spring::FOCUS);
    }
    if !ui.is_rect_visible(rect) {
        return;
    }

    let ink = Ink::now();
    let mut shapes = Vec::new();
    glass::group(
        &mut shapes,
        ui.ctx(),
        rect,
        f32::from(radius::CONTROL),
        shade::TINT_CONTROL_FILL.get(),
    );
    ui.painter().extend(shapes);

    let inner = rect.shrink(CHIP_PAD);
    let stage = Rect::from_min_size(inner.min, vec2(DIAGRAM_W.min(inner.width() * 0.42), inner.height()));
    let stage_round = CornerRadius::same(radius::SMALL);
    if high_contrast() {
        ui.painter().rect_stroke(
            stage,
            stage_round,
            Stroke::new(1.0, *OUTLINE_VARIANT),
            StrokeKind::Inside,
        );
    } else {
        ui.painter().rect_filled(stage, stage_round, *SURFACE_LOW);
        ui.painter().rect_stroke(
            stage,
            stage_round,
            Stroke::new(1.0, shade::TINT_SEPARATOR.get()),
            StrokeKind::Inside,
        );
    }

    let plot = stage.shrink2(vec2(6.0, 5.0));
    let mut drawn: Vec<Shape> = Vec::new();
    chip.picture.paint(&pose, plot, &ink, &mut drawn);
    ui.painter()
        .with_clip_rect(stage.intersect(ui.clip_rect()))
        .extend(drawn);

    // Compact title + ruby dot + live value beside the miniature diagram.
    let text_left = stage.right() + space::S + 2.0;
    let text_w = (inner.right() - text_left).max(40.0);
    let painter = ui.painter();
    let mut title_job = egui::text::LayoutJob::simple_singleline(
        chip.title.to_owned(),
        semibold(text::LABEL),
        *ON_SURFACE,
    );
    title_job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
    let title_g = painter.layout_job(title_job);

    let mut val_job = egui::text::LayoutJob::simple_singleline(
        chip.value.clone(),
        regular(text::CAPTION),
        *ON_SURFACE_VARIANT,
    );
    val_job.wrap = egui::text::TextWrapping::truncate_at_width((text_w - 11.0).max(24.0));
    let val_g = painter.layout_job(val_job);

    let block_h = title_g.size().y + 3.0 + val_g.size().y;
    let top = inner.center().y - block_h / 2.0;
    painter.galley(pos2(text_left, top), title_g, *ON_SURFACE);

    let val_y = top + block_h - val_g.size().y;
    let dot_color = if high_contrast() { *ACCENT_TEXT } else { *MOON };
    painter.circle_filled(pos2(text_left + 3.0, val_y + val_g.size().y / 2.0), 3.0, dot_color);
    painter.galley(pos2(text_left + 10.0, val_y), val_g, *ON_SURFACE_VARIANT);
}
