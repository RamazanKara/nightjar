//! Shortcut controls over the picture. The stream router shares the exact hit rectangles.
pub(super) mod keys;
use super::{
    design_tokens as tokens,
    icons::{self, Icon},
};
use crate::strings::tr;
use crate::theme::{regular, semibold};
use egui::{Color32, Context, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use nightjar_policy::{
    panel_follow,
    shortcut_panel::{Binding, Button, Controller, Grid, Placement, Press, Target},
    touch_modes::TouchMode,
};

const INK: Color32 = tokens::SURFACE_HUD_LABEL;
const QUIET: Color32 = Color32::from_rgb(214, 211, 219);
const DARK: Color32 = Color32::from_rgb(32, 31, 36);

fn rect(r: panel_follow::Rect) -> Rect {
    Rect::from_min_size(pos2(r.x, r.y), vec2(r.w, r.h))
}

fn glyph(p: &Painter, i: Icon, center: Pos2, size: f32, ink: Color32) {
    icons::paint(p, i, Rect::from_center_size(center, vec2(size, size)), ink);
}

fn icon(name: &str) -> Option<Icon> {
    Some(match name {
        "undo" => Icon::Undo,
        "redo" => Icon::Redo,
        "brush" => Icon::Brush,
        "eraser" => Icon::Eraser,
        "hand" => Icon::Hand,
        "dropper" => Icon::Dropper,
        "line" => Icon::StraightLine,
        "keyboard" => Icon::Keyboard,
        "mouse" => Icon::Mouse,
        "group" => Icon::Folder,
        "minus" => Icon::Minus,
        "plus" => Icon::Plus,
        "menu" => Icon::Dots,
        "map" => Icon::Grid,
        "swap_layout" => Icon::Split,
        "fire" => Icon::Bolt,
        "scope" => Icon::Eye,
        _ => return None,
    })
}

fn label(p: &Painter, r: Rect, name: &str, size: f32, ink: Color32, quiet: bool, left: bool) {
    let mut font = if quiet { regular(size) } else { semibold(size) };
    let width = r.width().max(1.);
    loop {
        let line = p.layout_no_wrap(name.into(), font.clone(), ink);
        let text = if line.size().x > width && !quiet && r.height() >= font.size * 2.15 {
            p.layout(name.into(), font.clone(), ink, width)
        } else {
            line
        };
        let fits = text.size().x <= width && text.size().y <= r.height();
        if fits || font.size <= 9. {
            let text = if fits {
                text
            } else {
                let mut job = egui::text::LayoutJob::simple_singleline(name.into(), font, ink);
                job.wrap.max_width = width;
                job.wrap.max_rows = 1;
                job.wrap.break_anywhere = true;
                p.layout_job(job)
            };
            let at = pos2(
                if left {
                    r.left()
                } else {
                    r.center().x - text.size().x / 2.
                },
                r.center().y - text.size().y / 2.,
            );
            p.with_clip_rect(r.expand(0.5)).galley(at, text, ink);
            break;
        }
        font.size -= 0.5;
    }
}

fn subtitle(b: &Button) -> String {
    let key = match &b.binding {
        Binding::Keys(keys) => keys::chord(keys).replace(" + ", "+"),
        Binding::Saved(s) => s.name.clone(),
        Binding::Group { .. } => tr("Group").into(),
        Binding::Scroll(1) => tr("Scroll up").into(),
        Binding::Scroll(_) => tr("Scroll down").into(),
        Binding::Mouse(n) => format!("{} {n}", tr("Mouse")),
    };
    if b.press == Press::Hold {
        format!("{} · {key}", keys::hold_label())
    } else {
        key
    }
}

fn toggle(p: &Painter, r: Rect, name: &str, key: &str, i: Option<Icon>, on: bool, scale: f32) {
    let h = r.height();
    let center = r.center();
    if let Some(i) = i {
        glyph(
            p,
            i,
            pos2(r.left() + 19., center.y),
            20.,
            if on && !key.is_empty() {
                tokens::COLOR_MOON_INK
            } else {
                INK
            },
        );
    }
    let track = Rect::from_center_size(pos2(r.right() - 27., center.y), vec2(37., 23.));
    p.rect_filled(
        track,
        12.,
        if on {
            tokens::COLOR_MOON
        } else {
            Color32::from_rgb(132, 129, 139)
        },
    );
    p.circle_filled(
        track.center() + vec2(if on { 7. } else { -7. }, 0.),
        9.5,
        INK,
    );
    let mut words = Rect::from_min_max(
        pos2(r.left() + if i.is_some() { 38. } else { 9. }, r.top() + 2.),
        pos2(track.left() - 7., r.bottom() - 2.),
    );
    let caption = if h <= 48. && !key.is_empty() {
        format!("{name}  ·  {key}")
    } else {
        name.to_owned()
    };
    if h > 48. && !key.is_empty() {
        words.max.y = center.y + 4.;
        label(
            p,
            Rect::from_min_max(
                pos2(words.left(), center.y + 4.),
                pos2(words.right(), r.bottom() - 4.),
            ),
            key,
            12. * scale,
            QUIET,
            true,
            true,
        );
    }
    label(
        p,
        words,
        &caption,
        if h <= 48. { 13. } else { 15. } * scale,
        INK,
        false,
        true,
    );
}

fn key(p: &Painter, mut r: Rect, b: &Button, down: bool, paired: bool, joined: bool, scale: f32) {
    let mut p = p.clone();
    p.set_opacity(f32::from(b.opacity) / 100.);
    let switch = b.press == Press::Toggle;
    let pressed = down && !switch;
    let bg = if pressed {
        INK
    } else if down {
        tokens::COLOR_MOON.gamma_multiply(0.24)
    } else {
        Color32::from_white_alpha(30)
    };
    if joined && !down {
        let first = b.icon == "undo";
        let radius = tokens::RADIUS_CONTROL as u8;
        let corners = if first {
            egui::CornerRadius {
                ne: 0,
                se: 0,
                ..egui::CornerRadius::same(radius)
            }
        } else {
            egui::CornerRadius {
                nw: 0,
                sw: 0,
                ..egui::CornerRadius::same(radius)
            }
        };
        p.rect_filled(r, corners, bg);
        if first {
            p.vline(
                r.right(),
                r.top() + 5. ..=r.bottom() - 5.,
                Stroke::new(1., Color32::from_white_alpha(42)),
            );
        }
    } else {
        p.rect_filled(r, tokens::RADIUS_CONTROL, bg);
    }
    if switch {
        if down {
            p.rect_stroke(
                r,
                tokens::RADIUS_CONTROL,
                Stroke::new(1., tokens::COLOR_MOON_INK),
                StrokeKind::Inside,
            );
        }
        toggle(&p, r, &b.name, &subtitle(b), icon(&b.icon), down, scale);
        return;
    }
    let ink = if pressed { DARK } else { INK };
    let small = if pressed { DARK } else { QUIET };
    let short = r.height() <= 56.;
    let glyph_size = if short { 18. } else { 21. };
    let text_size = if short { 13. } else { 15. };
    r = r.shrink2(vec2(5., if short { 2. } else { 4. }));
    if let Some(i) = icon(&b.icon) {
        glyph(
            &p,
            i,
            pos2(r.center().x, r.top() + glyph_size / 2. + 1.),
            glyph_size,
            ink,
        );
        r.min.y += glyph_size + 1.;
    }
    let sub = subtitle(b);
    if paired {
        label(&p, r, &sub, 12. * scale, small, true, false);
        return;
    }
    // Center the name and its shortcut together, including on a tall key without a glyph.
    let name_size = text_size * scale;
    let key_size = if short { 11. } else { 12. } * scale;
    let name_height = p
        .layout_no_wrap(b.name.clone(), semibold(name_size), ink)
        .size()
        .y;
    let key_height = p
        .layout_no_wrap(sub.clone(), regular(key_size), small)
        .size()
        .y;
    let block = (name_height + key_height + 2. * scale).min(r.height());
    let top = r.center().y - block / 2.;
    let bottom = top + block;
    let mut line = r;
    line.min.y = bottom - key_height.min(block * 0.46);
    line.max.y = bottom;
    r.min.y = top;
    r.max.y = line.min.y;
    label(&p, r, &b.name, name_size, ink, false, false);
    label(&p, line, &sub, key_size, small, true, false);
}

/// A compact key face over a sample dark surface, in either app theme.
pub(super) fn preview(ui: &mut egui::Ui, b: &Button) {
    let size = vec2(
        if b.width >= 0.15 { 180. } else { 108. },
        (60. * b.height / 0.055).clamp(48., 92.),
    );
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(r, tokens::RADIUS_CONTROL, Color32::from_rgb(25, 24, 30));
    let mut button = b.clone();
    button.icon.clear();
    key(ui.painter(), r, &button, false, false, false, 1.);
}

/// Called only while a panel or its handle is visible. An unchanged revision reuses the overlay.
pub fn draw(ctx: &Context, state: &Controller, grid: &mut Grid, scale: f32) {
    let screen = ctx.content_rect();
    let mut safe = super::safe_area::safe_area(ctx).inset_rect(screen);
    if screen.height() < 520. {
        safe.min.y = safe.top().max(34.);
        safe.max.y = safe.bottom().min(screen.bottom() - 21.);
    }
    grid.arrange(
        state,
        [screen.width(), screen.height()],
        panel_follow::Rect {
            x: safe.left(),
            y: safe.top(),
            w: safe.width(),
            h: safe.height(),
        },
    );
    let Some(layout) = state.panel.active() else {
        return;
    };
    if grid.targets.is_empty() {
        return;
    }
    let p = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("shortcut buttons"),
    ));
    let bounds = rect(grid.bounds);
    p.rect_filled(
        bounds,
        tokens::RADIUS_PANEL,
        Color32::from_rgba_unmultiplied(20, 19, 25, if grid.drawing { 220 } else { 237 }),
    );
    p.rect_stroke(
        bounds,
        tokens::RADIUS_PANEL,
        Stroke::new(1., tokens::SURFACE_HUD_RIM),
        StrokeKind::Inside,
    );
    let right = state.panel.placement == Placement::Right;
    if let Some(size) = grid.brush_size {
        let bar = rect(size);
        p.rect_filled(bar, tokens::RADIUS_CONTROL, Color32::from_white_alpha(23));
        label(
            &p,
            bar.shrink2(vec2(53., 3.)),
            tr("Brush size"),
            15. * scale,
            INK,
            false,
            false,
        );
    }
    for &(bounds, target) in &grid.targets {
        let r = rect(bounds);
        let at = r.center();
        match target {
            Target::Button(index) => {
                let b = &layout.buttons[index];
                let paired = grid.brush_size.is_some_and(|s| s.y == bounds.y);
                let joined =
                    grid.drawing && !grid.compact && matches!(b.icon.as_str(), "undo" | "redo");
                key(&p, r, b, state.engine.pressed(&b.id), paired, joined, scale);
            }
            Target::Move => glyph(&p, Icon::Grip, at, 21., QUIET),
            Target::Handle => {
                glyph(&p, Icon::Keyboard, at - vec2(0., 7.), 24., INK);
                glyph(
                    &p,
                    if right { Icon::Back } else { Icon::Right },
                    at + vec2(0., 13.),
                    16.,
                    INK,
                );
            }
            Target::Layouts => {
                let name = if state.layouts {
                    tr("Shortcut layouts")
                } else if let Some(index) = state.group {
                    &layout.buttons[index].name
                } else {
                    &layout.name
                };
                let font_size = 16. * scale;
                let width = p
                    .layout_no_wrap(name.into(), semibold(font_size), INK)
                    .size()
                    .x;
                let pair =
                    Rect::from_center_size(at, vec2((width + 23.).min(r.width() - 4.), r.height()));
                let mut title = pair;
                title.max.x -= 22.;
                label(&p, title, name, font_size, INK, false, false);
                glyph(&p, Icon::Down, pos2(pair.right() - 8., at.y), 16., INK);
            }
            Target::Close => glyph(
                &p,
                if state.layouts || state.group.is_some() {
                    Icon::Back
                } else if state.popup.is_some() {
                    Icon::Close
                } else if right {
                    Icon::Unfold
                } else {
                    Icon::Fold
                },
                at,
                20.,
                INK,
            ),
            Target::PencilOnly => toggle(
                &p,
                r.shrink2(vec2(6., 0.)),
                tr("Only the Pencil draws"),
                "",
                Some(Icon::Pencil),
                state.touch == TouchMode::Off,
                scale,
            ),
            Target::Edit | Target::Layout(_) => {
                let (name, i) = match target {
                    Target::Layout(index) => (
                        &*state.panel.layouts[index].name,
                        if index == state.panel.selected {
                            Icon::Check
                        } else {
                            Icon::Right
                        },
                    ),
                    _ => (tr("Edit"), Icon::Pencil),
                };
                p.rect_filled(r, tokens::RADIUS_CONTROL, Color32::from_white_alpha(26));
                let mut title = r.shrink(8.);
                title.max.x -= 25.;
                label(&p, title, name, 15. * scale, INK, false, true);
                glyph(&p, i, pos2(r.right() - 19., at.y), 19., INK);
            }
            Target::Next => glyph(&p, Icon::Right, at, 20., INK),
            Target::Padding | Target::Outside => {}
        }
    }
    if ctx
        .accesskit_node_builder(egui::Id::unique("shortcut buttons"), |_| ())
        .is_some()
    {
        let layer_id = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("shortcut buttons"),
        );
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("shortcut buttons a11y"),
            egui::UiBuilder::new().layer_id(layer_id).max_rect(bounds),
        );
        for &(target_bounds, target) in &grid.targets {
            if matches!(target, Target::Padding | Target::Outside) {
                continue;
            }
            let r = rect(target_bounds);
            let id = egui::Id::unique(("shortcut hud target", target_key(target)));
            let response = ui.interact(r, id, egui::Sense::hover());
            match target {
                Target::Button(index) => {
                    let b = &layout.buttons[index];
                    let down = state.engine.pressed(&b.id);
                    if b.press == Press::Toggle {
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(egui::Role::Switch, true, down, &b.name)
                        });
                    } else {
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, &b.name)
                        });
                    }
                    let detail = subtitle(b);
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(b.name.as_str());
                        if !detail.is_empty() {
                            node.set_description(detail.as_str());
                        }
                    });
                }
                Target::Move => {
                    let name = tr("Switch sides");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                }
                Target::Handle => {
                    let detail = tr("Show buttons");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &layout.name)
                    });
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(layout.name.as_str());
                        node.set_description(detail);
                    });
                }
                Target::Layouts => {
                    let name = if state.layouts {
                        tr("Shortcut layouts")
                    } else if let Some(index) = state.group {
                        &layout.buttons[index].name
                    } else {
                        &layout.name
                    };
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(name);
                    });
                }
                Target::Close => {
                    let name = if state.layouts || state.group.is_some() {
                        tr("Back")
                    } else {
                        tr("Close")
                    };
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                }
                Target::PencilOnly => {
                    let name = tr("Only the Pencil draws");
                    let on = state.touch == TouchMode::Off;
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Switch, true, on, name)
                    });
                }
                Target::Edit => {
                    let name = tr("Edit");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                }
                Target::Layout(index) => {
                    let name = &state.panel.layouts[index].name;
                    let on = index == state.panel.selected;
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name)
                    });
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(name.as_str());
                    });
                }
                Target::Next => {
                    let name = tr("Next");
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                }
                Target::Padding | Target::Outside => {}
            }
        }
    }
}

fn target_key(target: Target) -> (u8, usize) {
    match target {
        Target::Button(i) => (0, i),
        Target::Move => (1, 0),
        Target::Handle => (2, 0),
        Target::Layouts => (3, 0),
        Target::Close => (4, 0),
        Target::PencilOnly => (5, 0),
        Target::Edit => (6, 0),
        Target::Layout(i) => (7, i),
        Target::Next => (8, 0),
        Target::Padding => (9, 0),
        Target::Outside => (10, 0),
    }
}
