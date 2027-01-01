//! Exercise real widgets, geometry and fonts with the same rasterizer as the Control Center.
use super::*;
use crate::{
    shot::Canvas,
    strings::{self, Lang},
    theme::{self, Look},
};
use nightjar_policy::shortcut_panel::{Button, Contact, Controller, Grid, Target};
use std::path::Path;

fn drawing() -> Panel {
    Panel {
        placement: Placement::Left,
        layouts: Layout::examples(tr),
        squeeze: Pencil::Popup,
        gesture: Gesture::Three,
        ..Default::default()
    }
}

#[test]
fn valid_changes_apply_once_and_a_partial_key_never_replaces_the_profile() {
    let source = drawing();
    let mut editor = Editor::new(source.clone(), Some(0));
    assert_eq!(editor.keys, keys::chord(&["CTRL".into(), "Z".into()]));
    assert!(editor.valid());
    assert!(editor.changed().is_none());
    editor.panel.layouts[0].buttons[0].opacity = 52;
    let changed = editor.changed().unwrap();
    assert_eq!(changed.layouts[0].buttons[0].opacity, 52);
    assert!(editor.changed().is_none());
    editor.panel.layouts[0].buttons[0].binding = Binding::Keys(vec!["unknown".into()]);
    assert!(!editor.valid());
    assert!(editor.changed().is_none());
    assert_eq!(editor.applied, changed);
    assert_eq!(source, drawing());
}

#[test]
#[ignore = "writes real egui captures under NIGHTJAR_SHOTS"]
fn shortcut_panel_captures() {
    let dir = std::path::PathBuf::from(std::env::var("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for lang in [Lang::En, Lang::De, Lang::Ru] {
        strings::with_lang(lang, || {
            for device in ["ipad", "iphone"] {
                for view in [
                    "pinned",
                    "popup",
                    "fold-left",
                    "fold-right",
                    "own",
                    "layouts",
                    "editor",
                    "pencil",
                ] {
                    if lang != Lang::En
                        && !matches!(
                            view,
                            "pinned" | "editor" | "fold-left" | "layouts" | "pencil" | "popup"
                        )
                    {
                        continue;
                    }
                    for look in [Look::Night, Look::Day] {
                        if look == Look::Day && !matches!(view, "layouts" | "editor" | "pencil") {
                            continue;
                        }
                        capture(&dir, device, view, lang, look);
                    }
                }
            }
        });
    }
    theme::own_palette();
}

fn capture(dir: &Path, device: &str, view: &str, lang: Lang, look: Look) {
    let settings = matches!(view, "layouts" | "editor" | "pencil");
    let (w, h) = match (device, settings) {
        ("ipad", _) => (1194, 834),
        (_, false) => (852, 393),
        _ => (393, 852),
    };
    let ctx = egui::Context::default();
    theme::own_look(look);
    theme::apply(&ctx);
    theme::fonts_for(&ctx, lang);
    theme::set_over_video(&ctx, !settings);
    let scale = if lang == Lang::En { 1. } else { 1.3 };
    use crate::ui::safe_area::{MobileContext, SafeAreaInsets, set_mobile_context};
    use nightjar_policy::viewport_scale::FormFactor;
    ctx.set_zoom_factor(scale);
    let (side, top, bottom) = match (device, settings) {
        ("ipad", _) => (0., 24., 20.),
        (_, true) => (0., 59., 34.),
        (_, false) => (59., 0., 21.),
    };
    set_mobile_context(
        &ctx,
        MobileContext {
            safe: SafeAreaInsets {
                left: side / scale,
                right: side / scale,
                top: top / scale,
                bottom: bottom / scale,
            },
            form: if device == "ipad" {
                FormFactor::Desktop
            } else {
                FormFactor::Phone
            },
            touch_device: true,
            finger: true,
            ..Default::default()
        },
    );
    let mut editor = Editor::new(drawing(), (view == "editor").then_some(6));
    if view == "pencil" {
        editor.page = Page::Pencil;
    }
    let mut state = Controller::new(drawing(), TouchMode::Trackpad);
    if view == "popup" {
        state.pencil(true, Some([0.45, 0.52]), 0);
    }
    if view.starts_with("fold") {
        state.folded = true;
    }
    if view == "fold-right" || view == "own" {
        state.panel.placement = Placement::Right;
    }
    if view == "own" {
        let l = &mut state.panel.layouts[0];
        l.name = "Editing".to_owned();
        l.buttons = [
            ("Undo", "CTRL+Z"),
            ("Redo", "CTRL+SHIFT+Z"),
            ("Cut", "CTRL+X"),
            ("Copy", "CTRL+C"),
            ("Paste", "CTRL+V"),
            ("Duplicate", "CTRL+D"),
            ("Save", "CTRL+S"),
            ("Save as", "CTRL+SHIFT+S"),
            ("New", "CTRL+N"),
            ("Open", "CTRL+O"),
            ("Find", "CTRL+F"),
            ("Replace", "CTRL+H"),
            ("Select all", "CTRL+A"),
            ("Deselect", "ESC"),
            ("Zoom in", "CTRL+EQUALS"),
            ("Zoom out", "CTRL+MINUS"),
            ("Fit", "CTRL+0"),
            ("Full size", "CTRL+1"),
            ("Preview", "SPACE"),
            ("Enter", "ENTER"),
        ]
        .iter()
        .enumerate()
        .map(|(i, &(name, keys))| Button::new(i, name, keys, Press::Tap))
        .collect();
        state.set_touch(TouchMode::Trackpad);
    }
    if view == "pinned" && device == "ipad" {
        for (i, c) in [(8, Contact::Down), (8, Contact::Up), (6, Contact::Down)] {
            state.finger(
                i as u64,
                c,
                Target::Button(i),
                ([50., 50.], [1194., 834.]),
                9.,
                0,
            );
        }
    }
    let art = (!settings)
        .then(|| image::open(dir.join(format!("{device}-canvas.png"))).ok())
        .flatten()
        .map(|im| {
            let pixels = im.into_rgba8();
            ctx.load_texture(
                "picture",
                egui::ColorImage::from_rgba_unmultiplied([w, h], pixels.as_raw()),
                Default::default(),
            )
        });
    let mut grid = Grid::default();
    let mut textures = egui::TexturesDelta::default();
    let mut shapes = Vec::new();
    let bounds =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32) / scale);
    for frame in 0..5 {
        let raw = egui::RawInput {
            time: Some(f64::from(frame) * 0.25),
            predicted_dt: 0.25,
            screen_rect: Some(bounds),
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            ui.painter().rect_filled(
                bounds,
                0,
                if look == Look::Day {
                    egui::Color32::from_gray(242)
                } else {
                    egui::Color32::from_rgb(28, 27, 34)
                },
            );
            if let Some(texture) = &art {
                ui.painter().image(
                    texture.id(),
                    bounds,
                    egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    egui::Color32::WHITE,
                );
            }
            if settings {
                editor.show(ui.ctx(), &[], Some(&mut vec![]));
            } else {
                crate::ui::shortcut_panel::draw(ui.ctx(), &state, &mut grid, 1.);
            }
        });
        textures.append(output.textures_delta);
        shapes = output.shapes;
    }
    let primitives = ctx.tessellate(shapes, scale);
    let mut canvas = Canvas::new(w, h);
    canvas.update_textures(&textures);
    textures.clear();
    canvas.paint(&primitives, scale);
    if !settings {
        let r = grid.bounds;
        assert!(r.w > 0. && r.h > 0.);
        for &(rect, target) in &grid.targets {
            assert_eq!(
                grid.hit([rect.x + rect.w / 2., rect.y + rect.h / 2.]),
                target
            );
            assert!(rect.w >= 44. && rect.h >= 44.);
            assert!(rect.x * scale >= side - 0.01 && rect.y * scale >= top - 0.01);
            assert!(
                (rect.x + rect.w) * scale <= w as f32 - side + 0.01
                    && (rect.y + rect.h) * scale <= h as f32 - bottom + 0.01
            );
        }
        println!(
            "{device}-{view}-{lang:?} {} {} {} {} {}",
            r.x * scale,
            r.y * scale,
            r.w * scale,
            r.h * scale,
            grid.targets.len()
        );
    }
    canvas.save(&dir.join(format!("{device}-{view}-{lang:?}-{look:?}.png").to_lowercase()));
}
