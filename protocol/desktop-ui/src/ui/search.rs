//! Immersive full-viewport Library Search stage over a deep midnight-indigo sky gradient with
//! ONE magnified luminous liquid-glass search capsule, bright specular top bevel, optional
//! controller badge, and crisp focus hand-off into results.

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{
    Align, Color32, Frame, Id, Key, Layout, Modifiers, Rect, Sense, Shape, Ui, Vec2, pos2, vec2,
};

use super::design_tokens as t;
use super::glass::{self, Material};
use super::icons::{self, Icon};
use crate::input_source::InputSource;
use crate::theme::{
    Look, ON_SURFACE, ON_SURFACE_VARIANT, bold, high_contrast, look, regular, semibold,
};

/// Stable widget ID of the single active Search `TextEdit`.
pub(super) const STAGE_SEARCH_ID: &str = "stage-search-input";

/// Translated labels passed from `ui/library.rs` so the localization scanner tracks every string.
pub(super) struct StageLabels<'a> {
    pub title: &'a str,
    pub count: String,
    pub hint: &'a str,
}

/// Actions emitted by [`stage_bar`] for `Launcher::all_games` to process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StageBarOutcome {
    pub close_clicked: bool,
    pub step_to_results: bool,
    pub close_empty_enter: bool,
}

/// Full-viewport deep midnight-indigo radial+linear sky gradient backdrop for the active Search stage.
pub(super) fn backdrop_shapes(screen: Rect) -> Vec<Shape> {
    if high_contrast() {
        return vec![Shape::rect_filled(screen, 0.0, *crate::theme::NIGHT)];
    }
    let day = look() == Look::Day;
    let (top, mid, bottom) = if day {
        (t::DAY_SEARCH_SKY_TOP, t::DAY_SEARCH_SKY_BOTTOM, t::DAY_SEARCH_SKY_BOTTOM)
    } else {
        (
            Color32::from_rgb(0x13, 0x13, 0x3A),
            Color32::from_rgb(0x0B, 0x0C, 0x22),
            Color32::from_rgb(0x07, 0x08, 0x11),
        )
    };
    let mut mesh = Mesh::with_texture(egui::TextureId::default());
    let rows = 16usize;
    let cols = 12usize;
    let mix = |a: Color32, b: Color32, t_val: f32| -> Color32 {
        let ch =
            |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t_val).round() as u8;
        Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
    };
    for row in 0..=rows {
        let ty = row as f32 / rows as f32;
        for col in 0..=cols {
            let tx = col as f32 / cols as f32;
            let p = screen.min + vec2(screen.width() * tx, screen.height() * ty);
            let mut c = if ty < 0.45 {
                mix(top, mid, ty / 0.45)
            } else {
                mix(mid, bottom, (ty - 0.45) / 0.55)
            };
            // Luminous indigo-violet crown glow centered behind the Search title and glass capsule.
            if !day {
                let dx = (tx - 0.42) * 1.45;
                let dy = (ty - 0.16) * 2.1;
                let glow = (1.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0).powi(2);
                let r_lift = (glow * 30.0).round() as u8;
                let g_lift = (glow * 24.0).round() as u8;
                let b_lift = (glow * 74.0).round() as u8;
                c = Color32::from_rgb(
                    c.r().saturating_add(r_lift),
                    c.g().saturating_add(g_lift),
                    c.b().saturating_add(b_lift),
                );
            }
            mesh.vertices.push(Vertex {
                pos: p,
                uv: WHITE_UV,
                color: c,
            });
        }
    }
    let stride = (cols + 1) as u32;
    for row in 0..rows as u32 {
        for col in 0..cols as u32 {
            let a = row * stride + col;
            mesh.indices
                .extend([a, a + 1, a + stride + 1, a, a + stride + 1, a + stride]);
        }
    }
    vec![Shape::mesh(mesh)]
}

/// Renders the circular close pill, bold `"Search"` title, live count, and ONE dramatic `58 pt`
/// luminous liquid-glass search capsule.
#[allow(clippy::too_many_arguments)]
pub(super) fn stage_bar(
    ui: &mut Ui,
    query: &mut String,
    focus_request: &mut bool,
    labels: &StageLabels<'_>,
    source: InputSource,
    swap_face_buttons: bool,
    blocked: bool,
) -> StageBarOutcome {
    let mut outcome = StageBarOutcome::default();
    let ctx = ui.ctx().clone();
    let max_w = ui.available_width();
    let bar_w = max_w.min(820.0);

    ui.horizontal(|ui| {
        ui.set_min_height(42.0);
        ui.spacing_mut().item_spacing.x = 14.0;

        // Circular frosted glass close button.
        let (close_slot, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        let close_resp = ui.interact(
            close_slot,
            Id::unique("stage-search-close"),
            if blocked {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        close_resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                !blocked,
                crate::strings::tr("Back"),
            )
        });
        let feel = glass::feel(&ctx, &close_resp, 1.0, 1.0);
        let r = close_slot.height() / 2.0;
        let mut shapes = Vec::new();
        glass::without_backdrop(&mut shapes, &ctx, close_slot, r, Material::Chrome);
        super::lift_shapes(&mut shapes, &ctx, close_slot, r, feel.hovered, feel.pressed);
        shapes.extend(icons::shapes(
            Icon::Close,
            Rect::from_center_size(close_slot.center(), Vec2::splat(16.0)),
            *ON_SURFACE,
        ));
        if feel.focused {
            glass::focus(&mut shapes, &ctx, close_slot, r, false);
        }
        ui.painter().extend(shapes);
        if close_resp.clicked() {
            outcome.close_clicked = true;
        }

        ui.label(
            egui::RichText::new(labels.title)
                .font(bold(30.0))
                .color(*ON_SURFACE),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                egui::RichText::new(&labels.count)
                    .font(semibold(13.5))
                    .color(*ON_SURFACE_VARIANT),
            );
        });
    });

    ui.add_space(14.0);

    // ONE dramatic 58 pt luminous liquid-glass magnified Search capsule with bright specular top bevel.
    let pill_h = 58.0;
    let (pill_rect, _) = ui.allocate_exact_size(vec2(bar_w, pill_h), Sense::hover());
    let r = pill_h / 2.0;
    let mut bg = Vec::new();
    if high_contrast() {
        glass::solid(&mut bg, &ctx, pill_rect, r, crate::theme::obsidian_ruby::HC_SURFACE);
        glass::rim(
            &mut bg,
            &ctx,
            pill_rect,
            r,
            2.0,
            &|_| crate::theme::obsidian_ruby::HC_RIM,
        );
    } else if look() == Look::Day {
        glass::without_backdrop(&mut bg, &ctx, pill_rect, r, Material::Chrome);
    } else {
        // Deep outer ambient shadow.
        glass::soft(
            &mut bg,
            &ctx,
            pill_rect.translate(vec2(0.0, 10.0)),
            r,
            34.0,
            Color32::from_black_alpha(158),
        );
        // Translucent indigo-smoked glass body.
        glass::solid(
            &mut bg,
            &ctx,
            pill_rect,
            r,
            Color32::from_rgba_premultiplied(18, 22, 38, 186),
        );
        // Convex liquid-glass specular top highlight sheen + subtle bottom bounce.
        let inner_sheen = glass::gradient(
            pill_rect,
            180.0,
            &[
                (0.0, Color32::from_rgba_premultiplied(68, 74, 92, 68)),
                (0.16, Color32::from_rgba_premultiplied(28, 32, 46, 28)),
                (0.46, Color32::TRANSPARENT),
                (0.84, Color32::TRANSPARENT),
                (1.0, Color32::from_rgba_premultiplied(24, 28, 44, 26)),
            ],
        );
        glass::shaded(&mut bg, &ctx, pill_rect, r, &[0.16, 0.46, 0.84], &inner_sheen);
        // Prominent luminous specular top bevel tapering around pill shoulders.
        let glow_rim = glass::gradient(
            pill_rect,
            180.0,
            &[
                (0.0, Color32::from_rgba_unmultiplied(255, 255, 255, 172)),
                (0.22, Color32::from_rgba_unmultiplied(210, 220, 255, 52)),
                (0.75, Color32::from_rgba_unmultiplied(210, 220, 255, 38)),
                (1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 84)),
            ],
        );
        glass::rim(&mut bg, &ctx, pill_rect, r, 1.5, &glow_rim);
    }
    ui.painter().extend(bg);

    let icon_rect = Rect::from_center_size(
        pos2(pill_rect.left() + 29.0, pill_rect.center().y),
        Vec2::splat(22.0),
    );
    icons::paint(ui.painter(), Icon::Search, icon_rect, *ON_SURFACE);

    // Right-side controls: controller glyph pill ONLY when Pad input is active + clear button.
    let mut right_edge = pill_rect.right() - 16.0;
    if matches!(source, InputSource::Pad(_)) {
        let badge_w = 34.0;
        let badge_rect = Rect::from_center_size(
            pos2(right_edge - badge_w / 2.0, pill_rect.center().y),
            vec2(badge_w, 30.0),
        );
        let mut badge_shapes = Vec::new();
        glass::control(&mut badge_shapes, &ctx, badge_rect, 15.0);
        ui.painter().extend(badge_shapes);
        ui.scope_builder(egui::UiBuilder::new().max_rect(badge_rect), |ui| {
            ui.centered_and_justified(|ui| {
                crate::glyphs::show(ui, &source.more(swap_face_buttons));
            });
        });
        right_edge = badge_rect.left() - 8.0;
    }

    if !query.is_empty() && !blocked {
        let clear_rect = Rect::from_center_size(
            pos2(right_edge - 14.0, pill_rect.center().y),
            Vec2::splat(28.0),
        );
        let clear_resp = ui.interact(clear_rect, Id::unique("stage-search-clear"), Sense::click());
        let feel = glass::feel(&ctx, &clear_resp, 1.0, 1.0);
        if feel.hovered || feel.pressed {
            let mut hl = Vec::new();
            super::lift_shapes(&mut hl, &ctx, clear_rect, 14.0, feel.hovered, feel.pressed);
            ui.painter().extend(hl);
        }
        icons::paint(
            ui.painter(),
            Icon::Close,
            Rect::from_center_size(clear_rect.center(), Vec2::splat(14.0)),
            *ON_SURFACE_VARIANT,
        );
        if clear_resp.clicked() {
            query.clear();
        }
        right_edge = clear_rect.left() - 8.0;
    }

    let field_rect = Rect::from_min_max(
        pos2(icon_rect.right() + 14.0, pill_rect.top() + 2.0),
        pos2(
            right_edge.max(icon_rect.right() + 60.0),
            pill_rect.bottom() - 2.0,
        ),
    );
    let field_id = Id::unique(STAGE_SEARCH_ID);

    // Intercept ArrowDown before TextEdit consumes it so D-pad / keyboard steps cleanly into results.
    let had_focus = ctx.memory(|m| m.has_focus(field_id));
    if !blocked
        && had_focus
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))
    {
        ui.memory_mut(|m| m.surrender_focus(field_id));
        outcome.step_to_results = true;
    }

    let edit = egui::TextEdit::singleline(query)
        .id(field_id)
        .interactive(!blocked)
        .frame(Frame::NONE)
        .hint_text(super::widgets::hint(labels.hint, regular(18.0)))
        .font(regular(18.0))
        .text_color(*ON_SURFACE)
        .margin(egui::Margin::ZERO)
        .align(egui::Align2::LEFT_CENTER)
        .min_size(field_rect.size())
        .desired_width(field_rect.width());
    let resp = ui.put(field_rect, edit);
    if !blocked && std::mem::take(focus_request) {
        resp.request_focus();
    }
    if resp.has_focus() && !blocked {
        super::widgets::paint_focus_ring(ui.painter(), pill_rect, r as u8);
    }
    // Single-line TextEdit surrenders focus on Enter; route empty Enter to close_search and
    // non-empty Enter straight into the results grid / keyboard.
    if !blocked && resp.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
        if query.is_empty() {
            outcome.close_empty_enter = true;
        } else {
            outcome.step_to_results = true;
        }
    }

    ui.add_space(12.0);
    outcome
}
