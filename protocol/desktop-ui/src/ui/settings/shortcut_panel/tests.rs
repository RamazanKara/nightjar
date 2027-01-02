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

#[test]
fn reverting_invalid_layout_from_new_button_subpage_returns_to_layouts_without_panic() {
    for subpage in [Page::Label(9), Page::Action(9)] {
        let mut editor = Editor::new(drawing(), None);
        editor.editing = 0;
        editor.page = Page::Layout;
        // Clear the layout name so editor.valid() becomes false while applied keeps 9 buttons.
        editor.panel.layouts[0].name.clear();
        assert!(!editor.valid());
        let new_btn = editor.panel.layouts[0].new_button("Extra").unwrap();
        editor.panel.layouts[0].buttons.push(new_btn);
        editor.page = subpage;

        let ctx = egui::Context::default();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(393., 852.));
        let press_esc = egui::RawInput {
            screen_rect: Some(bounds),
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(press_esc, |ui| {
            let _ = editor.show(ui.ctx(), &[], None);
        });
        out.textures_delta.clear();
        assert_eq!(editor.panel.layouts[0].buttons.len(), 9);
        assert_eq!(editor.page, Page::Layouts);
        // Rendering the next frame must also succeed cleanly.
        let next = egui::RawInput {
            screen_rect: Some(bounds),
            ..Default::default()
        };
        let mut out = ctx.run_ui(next, |ui| {
            let _ = editor.show(ui.ctx(), &[], None);
        });
        out.textures_delta.clear();
    }

    // Direct out-of-bounds page states also fall back to Page::Layouts without panicking.
    for stale in [Page::Button(99), Page::Label(99), Page::Action(99)] {
        let mut editor = Editor::new(drawing(), None);
        editor.editing = 0;
        editor.page = stale;
        let ctx = egui::Context::default();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(393., 852.),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = editor.show(ui.ctx(), &[], None);
        });
        out.textures_delta.clear();
        assert_eq!(editor.page, Page::Layouts);
    }
}

#[test]
fn live_hud_exposes_accesskit_nodes_with_raw_user_names_and_toggle_state() {
    strings::with_lang(Lang::De, || {
        let mut panel = drawing();
        panel.layouts[0].name = "General".to_owned();
        panel.layouts[0].buttons[0].name = "Edit".to_owned();
        let mut state = Controller::new(panel, TouchMode::Trackpad);
        // Latch the toggle button ("Straight line", index 8) so we verify Toggled::True.
        state.finger(
            1,
            Contact::Down,
            Target::Button(8),
            ([50., 50.], [1194., 834.]),
            9.,
            0,
        );
        state.finger(
            1,
            Contact::Up,
            Target::Button(8),
            ([50., 50.], [1194., 834.]),
            9.,
            10,
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        let mut grid = Grid::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1194., 834.),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            crate::ui::shortcut_panel::draw(ui.ctx(), &state, &mut grid, 1.);
        });
        out.textures_delta.clear();
        let update = out
            .platform_output
            .accesskit_update
            .expect("shortcut HUD accesskit update");
        let labels: Vec<_> = update.nodes.iter().filter_map(|(_, n)| n.label()).collect();
        // User-entered names must never be translated in German.
        assert!(
            labels.contains(&"General"),
            "missing layout name in {labels:?}"
        );
        assert!(
            labels.contains(&"Edit"),
            "missing button name in {labels:?}"
        );
        assert!(
            !labels.contains(&"Allgemein"),
            "user name was translated in {labels:?}"
        );
        assert!(
            !labels.contains(&"Bearbeiten"),
            "user button name was translated in {labels:?}"
        );
        assert!(
            labels.contains(&tr("Only the Pencil draws")),
            "missing pencil-only switch in {labels:?}"
        );
        let toggled_on = update.nodes.iter().any(|(_, n)| {
            n.label() == Some(state.panel.layouts[0].buttons[8].name.as_str())
                && n.toggled() == Some(egui::accesskit::Toggled::True)
        });
        assert!(toggled_on, "toggle button should report Toggled::True");
    });
}

#[test]
fn settings_line_translates_more_exposes_selected_state_and_never_retranslates_user_names() {
    strings::with_lang(Lang::De, || {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(393., 852.),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = line(ui, "General", "Tap", Some(Icon::Keyboard), End::Menu(true));
            let _ = line(ui, "Edit", "Hold", Some(Icon::Keyboard), End::Menu(false));
        });
        out.textures_delta.clear();
        let update = out
            .platform_output
            .accesskit_update
            .expect("settings line accesskit update");

        let general = update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("General"))
            .map(|(_, n)| n)
            .expect("user name 'General' must not be translated");
        assert_eq!(general.description(), Some("Tap"));
        assert_eq!(general.toggled(), Some(egui::accesskit::Toggled::True));

        let edit = update
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Edit"))
            .map(|(_, n)| n)
            .expect("user name 'Edit' must not be translated");
        assert_eq!(edit.description(), Some("Hold"));
        assert_eq!(edit.toggled(), Some(egui::accesskit::Toggled::False));

        let more_nodes: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some("Mehr"))
            .map(|(_, n)| n.description())
            .collect();
        assert_eq!(more_nodes, vec![Some("General"), Some("Edit")]);
        assert!(!update.nodes.iter().any(|(_, n)| n.label() == Some("More")));
    });
}

#[test]
fn shortcut_panel_value_text_reports_apple_pencil_when_only_pencil_is_customized() {
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let style = crate::glyphs::Style::Xbox;
    let mut s = Settings::default();
    assert_eq!(
        value_text_for("shortcut_panel", &s, &display, style, false),
        tr("Off")
    );

    s.shortcut_panel = Some(Box::new(Panel {
        placement: Placement::Off,
        squeeze: Pencil::PencilOnly,
        ..Default::default()
    }));
    assert_eq!(
        value_text_for("shortcut_panel", &s, &display, style, false),
        "Apple Pencil"
    );

    s.shortcut_panel = Some(Box::new(Panel {
        placement: Placement::Off,
        double_tap: Pencil::Off,
        ..Default::default()
    }));
    assert_eq!(
        value_text_for("shortcut_panel", &s, &display, style, false),
        "Apple Pencil"
    );

    s.shortcut_panel = Some(Box::new(drawing()));
    assert_eq!(
        value_text_for("shortcut_panel", &s, &display, style, false),
        "Photoshop"
    );
}

#[test]
fn importing_layouts_reports_unshown_button_count() {
    let mut editor = Editor::new(drawing(), None);
    let mut one = Layout {
        name: "Pad".into(),
        touch_mode: None,
        buttons: vec![],
        gamepad: vec![serde_json::json!({"id": "a"})],
        preserve: Default::default(),
    };
    editor.apply_imported(Ok(Some(one.clone())));
    assert_eq!(editor.problem, Some(Notice::ImportedUnshown(1)));

    one.preserve.custom_buttons.extend([
        serde_json::json!({"id": "s1"}),
        serde_json::json!({"id": "s2"}),
    ]);
    editor.apply_imported(Ok(Some(one)));
    assert_eq!(editor.problem, Some(Notice::ImportedUnshown(3)));

    editor.apply_imported(Ok(Some(Layout {
        name: "Clean".into(),
        touch_mode: None,
        buttons: vec![],
        gamepad: vec![],
        preserve: Default::default(),
    })));
    assert_eq!(editor.problem, None);
    assert_eq!(editor.panel.layouts[editor.panel.selected].name, "Clean");
    assert_eq!(
        editor.panel.layouts[editor.panel.selected - 1].name,
        "Pad (2)"
    );
}

#[test]
fn button_editor_exposes_keep_open_after_pressing_and_tracks_changes() {
    let mut editor = Editor::new(drawing(), Some(7));
    assert_eq!(
        editor.panel.layouts[0].buttons[7].keep_open,
        KeepOpen::Panel
    );

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    theme::own_look(Look::Night);
    theme::apply(&ctx);
    let mut out = egui::FullOutput::default();
    for frame in 0..2 {
        let raw = egui::RawInput {
            time: Some(f64::from(frame) * 0.1),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600., 900.),
            )),
            ..Default::default()
        };
        out = ctx.run_ui(raw, |ui| {
            let _ = editor.show(ui.ctx(), &[], None);
        });
        out.textures_delta.clear();
    }
    let update = out
        .platform_output
        .accesskit_update
        .expect("button editor accesskit update");
    let labels: Vec<_> = update.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(
        labels
            .iter()
            .any(|l| l.contains("Keep open after pressing")),
        "missing Keep open after pressing option in {labels:?}"
    );

    editor.panel.layouts[0].buttons[7].keep_open = KeepOpen::Stay;
    let changed = editor.changed().expect("keep_open change should apply");
    assert_eq!(changed.layouts[0].buttons[7].keep_open, KeepOpen::Stay);
}
