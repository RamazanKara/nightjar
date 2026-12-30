//! Virtual on-screen touch gamepad renderer and interactive in-stream layout editor.
//!
//! During live play (`draw_overlay`), the virtual gamepad paints zero-blur, zero-shadow Obsidian
//! Ruby shapes on `Order::Middle` with `interactable(false)` so raw SDL multi-touch events reach
//! `nightjar_policy::onscreen_pad::OnScreenPadRuntime` with zero UI latency.
//!
//! In Layout Editor mode (`draw_editor`), every control becomes draggable with optional grid snap,
//! per-control scale slider, symmetric pair mirroring, Reset to default, and Done/Save.

use egui::{
    Align2, Context, CornerRadius, FontId, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind, pos2,
    vec2,
};
use nightjar_policy::gamepad_constants::button as btn;
use nightjar_policy::onscreen_pad::{
    ControlId, ControlPlacement, OnScreenPadRuntime, PadBounds, PadLayout, StickVisual,
};

use crate::config::PadPreset;
use crate::menu_style;
use crate::strings::tr;
use crate::theme::{obsidian_ruby as ob, semibold, space, text};
use crate::ui::Tone;

/// Brand style for face button labels on the virtual on-screen pad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FaceGlyphStyle {
    #[default]
    Xbox,
    PlayStation,
    Nintendo,
}

/// Interactive state for the in-stream On-Screen Controls Layout Editor.
#[derive(Clone, Debug)]
pub struct EditorState {
    pub active: bool,
    pub preset: Option<PadPreset>,
    pub selected: Option<ControlId>,
    pub snap_to_grid: bool,
    pub mirror: bool,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            active: false,
            preset: None,
            selected: None,
            snap_to_grid: true,
            mirror: true,
        }
    }
}

/// Action emitted by [`draw_editor`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorAction {
    #[default]
    None,
    Changed,
    Reset,
    Switch(PadPreset),
    Done,
}

fn control_label(id: ControlId) -> &'static str {
    match id {
        ControlId::LeftStick => "L",
        ControlId::RightStick => "R",
        ControlId::Dpad => "+",
        ControlId::FaceCluster => "ABXY",
        ControlId::Lb => "LB",
        ControlId::Rb => "RB",
        ControlId::Lt => "LT",
        ControlId::Rt => "RT",
        ControlId::L3 => "L3",
        ControlId::R3 => "R3",
        ControlId::Select => "VIEW",
        ControlId::Start => "MENU",
        ControlId::Guide => "HOME",
    }
}

fn face_labels(
    style: FaceGlyphStyle,
    swap_face: bool,
) -> (&'static str, &'static str, &'static str, &'static str) {
    let eff = if swap_face && style == FaceGlyphStyle::Xbox {
        FaceGlyphStyle::Nintendo
    } else {
        style
    };
    // (south, east, west, north)
    match eff {
        FaceGlyphStyle::Xbox => ("A", "B", "X", "Y"),
        FaceGlyphStyle::PlayStation => ("×", "○", "□", "△"),
        FaceGlyphStyle::Nintendo => ("B", "A", "Y", "X"),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_control(
    painter: &egui::Painter,
    id: ControlId,
    rect: Rect,
    pressed: bool,
    buttons_mask: u32,
    selected: bool,
    alpha: f32,
    style: FaceGlyphStyle,
    swap_face: bool,
    stick_visual: Option<StickVisual>,
) {
    let center = rect.center();
    let radius = (rect.width().min(rect.height()) * 0.5).max(12.0);
    let fill_for = |is_down: bool| {
        if is_down {
            ob::RUBY_FILL.gamma_multiply((alpha * 0.78).clamp(0.2, 0.94))
        } else {
            ob::SURFACE_HUD_FILL.gamma_multiply((alpha * 0.68).clamp(0.1, 0.85))
        }
    };
    let rim_color = if selected {
        ob::RUBY_FILL
    } else if pressed {
        ob::RUBY_TEXT.gamma_multiply(alpha.clamp(0.3, 1.0))
    } else {
        ob::SURFACE_HUD_RIM.gamma_multiply((alpha * 1.15).clamp(0.2, 0.95))
    };
    let rim_width = if selected { 2.5 } else { 1.4 };
    let ink = ob::SURFACE_HUD_LABEL.gamma_multiply(alpha.clamp(0.35, 1.0));

    match id {
        ControlId::LeftStick | ControlId::RightStick => {
            let ring_center = stick_visual
                .filter(|v| v.active)
                .map_or(center, |v| pos2(v.origin_x, v.origin_y));
            painter.circle_filled(ring_center, radius, fill_for(false));
            painter.circle_stroke(ring_center, radius, Stroke::new(rim_width, rim_color));
            let knob_r = (radius * 0.42).max(10.0);
            let max_travel = (radius - knob_r * 0.65).max(6.0);
            let knob_center = stick_visual.filter(|v| v.active).map_or(ring_center, |v| {
                pos2(
                    ring_center.x + v.deflect_x * max_travel,
                    ring_center.y - v.deflect_y * max_travel,
                )
            });
            let knob_fill = if stick_visual.is_some_and(|v| v.active) {
                ob::RUBY_FILL.gamma_multiply((alpha * 0.85).clamp(0.25, 0.95))
            } else {
                ob::NIGHT_SURFACE_HIGHEST.gamma_multiply((alpha * 0.85).clamp(0.2, 0.9))
            };
            painter.circle_filled(knob_center, knob_r, knob_fill);
            painter.circle_stroke(knob_center, knob_r, Stroke::new(1.5, rim_color));
            painter.text(
                knob_center,
                Align2::CENTER_CENTER,
                control_label(id),
                semibold((knob_r * 0.65).clamp(11.0, 18.0)),
                ink,
            );
        }
        ControlId::Dpad => {
            let arm = radius * 0.36;
            let h_rect = Rect::from_center_size(center, vec2(radius * 1.9, arm * 1.9));
            let v_rect = Rect::from_center_size(center, vec2(arm * 1.9, radius * 1.9));
            let cr = CornerRadius::same(8);
            painter.rect_filled(h_rect, cr, fill_for(pressed));
            painter.rect_filled(v_rect, cr, fill_for(pressed));
            painter.rect_stroke(
                h_rect,
                cr,
                Stroke::new(rim_width, rim_color),
                StrokeKind::Inside,
            );
            painter.rect_stroke(
                v_rect,
                cr,
                Stroke::new(rim_width, rim_color),
                StrokeKind::Inside,
            );
            let arrow_font = FontId::proportional((radius * 0.30).clamp(10.0, 16.0));
            let d = radius * 0.60;
            for (offset, glyph, flag) in [
                (vec2(0.0, -d), "▲", btn::UP),
                (vec2(0.0, d), "▼", btn::DOWN),
                (vec2(-d, 0.0), "◀", btn::LEFT),
                (vec2(d, 0.0), "▶", btn::RIGHT),
            ] {
                let col = if buttons_mask & flag != 0 {
                    ob::RUBY_TEXT
                } else {
                    ink
                };
                painter.text(
                    center + offset,
                    Align2::CENTER_CENTER,
                    glyph,
                    arrow_font.clone(),
                    col,
                );
            }
        }
        ControlId::FaceCluster => {
            if selected {
                painter.circle_stroke(center, radius, Stroke::new(2.0, ob::RUBY_FILL));
            }
            let (s_lbl, e_lbl, w_lbl, n_lbl) = face_labels(style, swap_face);
            let btn_r = (radius * 0.32).max(11.0);
            let dist = radius * 0.58;
            let font = semibold((btn_r * 0.72).clamp(11.0, 17.0));
            for (offset, label, flag) in [
                (vec2(0.0, dist), s_lbl, btn::A),
                (vec2(dist, 0.0), e_lbl, btn::B),
                (vec2(-dist, 0.0), w_lbl, btn::X),
                (vec2(0.0, -dist), n_lbl, btn::Y),
            ] {
                let c = center + offset;
                let down = buttons_mask & flag != 0;
                painter.circle_filled(c, btn_r, fill_for(down));
                painter.circle_stroke(
                    c,
                    btn_r,
                    Stroke::new(
                        if down { 1.8 } else { 1.3 },
                        if down { ob::RUBY_TEXT } else { rim_color },
                    ),
                );
                painter.text(c, Align2::CENTER_CENTER, label, font.clone(), ink);
            }
        }
        other if other.is_pill() => {
            let cr = CornerRadius::same((rect.height() * 0.45).round().clamp(6.0, 18.0) as u8);
            painter.rect_filled(rect, cr, fill_for(pressed));
            painter.rect_stroke(
                rect,
                cr,
                Stroke::new(rim_width, rim_color),
                StrokeKind::Inside,
            );
            painter.text(
                center,
                Align2::CENTER_CENTER,
                control_label(other),
                semibold((rect.height() * 0.42).clamp(10.0, 15.0)),
                ink,
            );
        }
        other => {
            painter.circle_filled(center, radius, fill_for(pressed));
            painter.circle_stroke(center, radius, Stroke::new(rim_width, rim_color));
            painter.text(
                center,
                Align2::CENTER_CENTER,
                control_label(other),
                semibold((radius * 0.55).clamp(10.0, 16.0)),
                ink,
            );
        }
    }
}

fn rect_of(
    bounds: PadBounds,
    id: ControlId,
    placement: ControlPlacement,
    global_scale: f32,
) -> Rect {
    let (cx, cy, w, h) = bounds.control_rect(id, placement, global_scale);
    Rect::from_center_size(pos2(cx, cy), vec2(w, h))
}

/// What the controls stand on in the pane below iPhone Duo's fold, lighter than they are: on the bare
/// black there their dark faces could not be told from it.
pub fn draw_deck(ctx: &Context, pane: Rect) {
    ctx.layer_painter(egui::LayerId::background()).rect_filled(
        pane,
        0.0,
        ob::NIGHT_SURFACE_HIGHEST,
    );
}

/// Paints the live non-interactive virtual on-screen gamepad over the stream video.
#[allow(clippy::too_many_arguments)]
pub fn draw_overlay(
    ctx: &Context,
    bounds: PadBounds,
    layout: &PadLayout,
    runtime: &OnScreenPadRuntime,
    opacity_pct: u32,
    global_scale: f32,
    only_l3_r3: bool,
    style: FaceGlyphStyle,
    swap_face: bool,
) {
    let alpha = (opacity_pct.clamp(10, 100) as f32) / 100.0;
    let buttons = runtime.state.buttons;
    egui::Area::new(Id::unique("nightjar-onscreen-pad"))
        .order(Order::Middle)
        .interactable(false)
        .fade_in(false)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let painter = ui.painter();
            for id in ControlId::ALL {
                if only_l3_r3 && !id.is_l3_r3() {
                    continue;
                }
                let Some(&placement) = layout.controls.get(&id) else {
                    continue;
                };
                if placement.hidden {
                    continue;
                }
                let rect = rect_of(bounds, id, placement, global_scale);
                let stick = match id {
                    ControlId::LeftStick => Some(runtime.left_stick),
                    ControlId::RightStick => Some(runtime.right_stick),
                    _ => None,
                };
                paint_control(
                    painter,
                    id,
                    rect,
                    runtime.is_pressed(id),
                    buttons,
                    false,
                    alpha,
                    style,
                    swap_face,
                    stick,
                );
            }
        });
}

/// Renders the interactive in-stream Layout Editor for dragging, scaling, snapping, mirroring,
/// and resetting virtual gamepad controls.
#[allow(clippy::too_many_arguments)]
pub fn draw_editor(
    ctx: &Context,
    bounds: PadBounds,
    layout: &mut PadLayout,
    global_scale: f32,
    opacity_pct: u32,
    style: FaceGlyphStyle,
    swap_face: bool,
    editor: &mut EditorState,
) -> EditorAction {
    let mut action = EditorAction::None;
    let alpha = ((opacity_pct.clamp(30, 100) as f32) / 100.0).max(0.55);
    let screen = ctx.content_rect();

    egui::Area::new(Id::unique("nightjar-osc-editor-canvas"))
        .order(Order::Foreground)
        .interactable(true)
        .fade_in(false)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            let painter = ui.painter();
            painter.rect_filled(screen, 0.0, ob::DRAWER_SCRIM);

            if editor.snap_to_grid {
                let grid_stroke = Stroke::new(1.0, ob::SURFACE_HUD_LABEL.gamma_multiply(0.1));
                for step in 1..20 {
                    let t = step as f32 * 0.05;
                    let gx = bounds.x + t * bounds.w;
                    let gy = bounds.y + t * bounds.h;
                    painter.line_segment(
                        [pos2(gx, bounds.y), pos2(gx, bounds.y + bounds.h)],
                        grid_stroke,
                    );
                    painter.line_segment(
                        [pos2(bounds.x, gy), pos2(bounds.x + bounds.w, gy)],
                        grid_stroke,
                    );
                }
            }

            for id in ControlId::ALL {
                let Some(&placement) = layout.controls.get(&id) else {
                    continue;
                };
                if placement.hidden {
                    continue;
                }
                let rect = rect_of(bounds, id, placement, global_scale);
                let resp = ui.interact(
                    rect,
                    Id::unique(("osc-edit", id as u8)),
                    Sense::click_and_drag(),
                );
                if resp.clicked() || resp.drag_started() {
                    editor.selected = Some(id);
                }
                if resp.dragged() {
                    let delta = resp.drag_delta();
                    let next_cx = (rect.center().x - bounds.x + delta.x) / bounds.w.max(1.0);
                    let next_cy = (rect.center().y - bounds.y + delta.y) / bounds.h.max(1.0);
                    layout.move_control(id, next_cx, next_cy, editor.snap_to_grid, editor.mirror);
                    action = EditorAction::Changed;
                }
                let updated = layout.controls.get(&id).copied().unwrap_or(placement);
                let updated_rect = rect_of(bounds, id, updated, global_scale);
                paint_control(
                    ui.painter(),
                    id,
                    updated_rect,
                    false,
                    0,
                    editor.selected == Some(id),
                    alpha,
                    style,
                    swap_face,
                    None,
                );
            }
        });

    let top_y = if bounds.below_mm > 0. {
        super::safe_area::safe_area(ctx).inset_rect(screen).top()
    } else {
        bounds.y
    } + 8.0;
    egui::Area::new(Id::unique("nightjar-osc-editor-toolbar"))
        .order(Order::Tooltip)
        .interactable(true)
        .fade_in(false)
        .anchor(Align2::CENTER_TOP, vec2(0.0, top_y))
        .show(ctx, |ui| {
            ui.set_max_width((screen.width() - 2.0 * space::M).max(200.0));
            super::stream_hud::capsule(
                ui,
                egui::Margin::same(space::S as i8),
                f32::from(crate::theme::radius::PANEL),
                |ui| action = toolbar(ui, layout, editor).unwrap_or(action),
            );
        });

    action
}

/// The editor's tools: the size of the control that is chosen, how controls move, and the way out.
fn toolbar(
    ui: &mut egui::Ui,
    layout: &mut PadLayout,
    editor: &mut EditorState,
) -> Option<EditorAction> {
    let mut action = None;
    // The words and the slider stand on the buttons' middle.
    ui.spacing_mut().interact_size.y = crate::ui::Size::CONTROL.height;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(space::S);
        ui.add_space(space::S);
        ui.label(
            egui::RichText::new(tr("Controls layout"))
                .font(semibold(text::CONTROL))
                .color(super::stream_hud::inks().0),
        );
        if let Some(current) = editor.preset {
            ui.label(tr("For this game"));
            for (preset, label) in [
                (PadPreset::Default, tr("Default")),
                (PadPreset::Compact, tr("Compact")),
                (PadPreset::Fps, tr("Shooter")),
            ] {
                let selected = preset == current;
                let tone = if selected {
                    Tone::Selected
                } else {
                    Tone::Plain
                };
                let response = menu_style::small_button(ui, label, tone);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, label)
                });
                if response.clicked() && !selected {
                    editor.selected = None;
                    action = Some(EditorAction::Switch(preset));
                }
            }
        }
        if let Some(chosen) = editor.selected
            && let Some(placed) = layout.controls.get(&chosen).copied()
        {
            let mut percent = (placed.scale * 100.0).round();
            let changed = ui
                .scope(|ui| {
                    ui.set_max_width(260.0);
                    crate::theme::slider(
                        ui,
                        &mut percent,
                        60.0..=180.0,
                        5.0,
                        crate::theme::percent,
                        |rail| rail.step_by(5.0),
                        |field| field.suffix("%").max_decimals(0),
                    )
                })
                .inner
                .changed();
            if changed {
                layout.scale_control(chosen, percent / 100.0, editor.mirror);
                action = Some(EditorAction::Changed);
            }
        }
        for (label, on) in [
            (tr("Snap to grid"), &mut editor.snap_to_grid),
            (tr("Mirror pairs"), &mut editor.mirror),
        ] {
            let tone = if *on { Tone::Selected } else { Tone::Plain };
            let response = menu_style::small_button(ui, label, tone);
            if response.clicked() {
                *on = !*on;
            }
            response
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, label));
        }
        if menu_style::button(ui, tr("Reset")).clicked() {
            action = Some(EditorAction::Reset);
        }
        if menu_style::small_button(ui, tr("Done"), Tone::Primary).clicked() {
            editor.active = false;
            action = Some(EditorAction::Done);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_and_editor_render_without_panicking() {
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        let bounds = PadBounds {
            below_mm: 0.,
            x: 40.0,
            y: 20.0,
            w: 760.0,
            h: 350.0,
        };
        let mut layout = PadLayout::default_landscape();
        let runtime = OnScreenPadRuntime::new();
        let mut editor = EditorState {
            active: true,
            selected: Some(ControlId::LeftStick),
            preset: Some(PadPreset::Compact),
            ..EditorState::default()
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(844.0, 390.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            draw_overlay(
                ui.ctx(),
                bounds,
                &layout,
                &runtime,
                65,
                1.0,
                false,
                FaceGlyphStyle::Xbox,
                false,
            );
            let _ = draw_editor(
                ui.ctx(),
                bounds,
                &mut layout,
                1.0,
                65,
                FaceGlyphStyle::Xbox,
                false,
                &mut editor,
            );
        });
        assert!(!out.shapes.is_empty());
        out.textures_delta.clear();
    }
}
