use super::*;

/// Whether `seen` is `colour` under some opacity: premultiplied, its channels keep their ratio.
fn same_colour(seen: Color32, colour: Color32) -> bool {
    let scale = seen.a() as f32 / colour.a() as f32;
    [
        (seen.r(), colour.r()),
        (seen.g(), colour.g()),
        (seen.b(), colour.b()),
    ]
    .iter()
    .all(|(s, c)| (*s as f32 - *c as f32 * scale).abs() <= 2.0)
}

const TEST_WIDTH: f32 = 412.0;

fn run(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    add: impl FnMut(&mut Ui),
) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(1280.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    let mut add = add;
    let mut output = ctx.run_ui(input, |ui| {
        egui::Window::new("Control Center")
            .id(egui::Id::unique("menu-test"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .min_width(TEST_WIDTH)
            .max_width(TEST_WIDTH)
            .show(ui.ctx(), |ui| {
                ui.set_width(TEST_WIDTH);
                add(ui);
            });
    });
    output.textures_delta.clear();
    output
}

/// One frame of a sample menu: the main action's and the switch's places, and whether it changed.
fn sample(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    on: &mut bool,
) -> (egui::Rect, egui::Rect, bool) {
    let mut out = (egui::Rect::NOTHING, egui::Rect::NOTHING, false);
    run(ctx, events, |ui| {
        out.0 = primary(ui, "Return to stream", None).rect;
        let r = switch(ui, Icon::Microphone, "Mute microphone", on);
        out.1 = r.rect;
        out.2 |= r.changed();
    });
    out
}

/// The menu's main action spans its width, a switch sits at its right edge inside the row's
/// padding and turns on a click.
#[test]
fn the_menu_lays_out_across_its_width_and_its_switch_turns() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut on = false;
    sample(&ctx, Vec::new(), &mut on);
    let (wide, knob, _) = sample(&ctx, Vec::new(), &mut on);
    assert!(
        (wide.width() - TEST_WIDTH).abs() < 4.0,
        "the main action spans the panel: {wide:?}"
    );
    assert!(
        (knob.right() - (wide.right() - PAD)).abs() < 2.0,
        "the switch sits at the right edge: {knob:?} in {wide:?}"
    );
    let at = knob.center();
    let click = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    sample(&ctx, vec![egui::Event::PointerMoved(at)], &mut on);
    sample(&ctx, vec![click(true)], &mut on);
    let (_, _, changed) = sample(&ctx, vec![click(false)], &mut on);
    assert!(on && changed, "a click turns the switch on");
}

/// Long translated switch labels (issue #217: Spanish Picture/Audio rows, German, CJK) wrap cleanly
/// inside the space left of the toggle instead of colliding with or clipping under the switch.
#[test]
fn long_switch_labels_wrap_without_overlapping_the_toggle() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let labels = [
        "Bajar la tasa de bits cuando la red está ocupada",
        "Sonido envolvente para auriculares",
        "Bitrate senken, wenn das Netzwerk ausgelastet ist",
        "Kopfhörer-Surround",
    ];
    for width in [360.0f32, 304.0] {
        let mut toggles = [false; 4];
        let mut rects = [Rect::NOTHING; 4];
        let mut group_rect = Rect::NOTHING;
        let mut names = [0.0f32; 4];
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width + 40.0, 600.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Area::new(egui::Id::unique(("switch-wrap", width as u32)))
                    .fixed_pos(Pos2::new(10.0, 10.0))
                    .show(ui.ctx(), |ui| {
                        ui.set_width(width);
                        ui.set_max_width(width);
                        group_rect = ui
                            .scope(|ui| {
                                group(ui, |ui| {
                                    for (i, label) in labels.iter().enumerate() {
                                        names[i] = name_width(ui, label);
                                        rects[i] =
                                            switch(ui, Icon::Speaker, label, &mut toggles[i]).rect;
                                    }
                                });
                            })
                            .response
                            .rect;
                    });
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        assert!(
            group_rect.width() <= width + 1.0,
            "group stayed within {width}: {group_rect:?}"
        );
        for (i, label) in labels.iter().enumerate() {
            let knob = rects[i];
            assert!(
                knob.right() <= group_rect.right(),
                "switch {i} stays inside group: {knob:?} in {group_rect:?}"
            );
            let drawn = shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == *label => Some((
                        t.visual_bounding_rect(),
                        t.galley.rows.len(),
                        t.galley.elided,
                    )),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("label {label:?} was not drawn at width {width}"));
            assert!(
                drawn.0.right() <= knob.left() - 4.0,
                "label {label:?} overlaps toggle at width {width}: text {:?}, toggle {:?}",
                drawn.0,
                knob
            );
            assert!(
                !drawn.2,
                "label {label:?} wrapped instead of truncating at width {width}"
            );
            // On one line where it fits beside the switch, on more only where it does not.
            let room = width - 2.0 * PAD - t::SIZE_SWITCH_W - space::M;
            assert_eq!(
                drawn.1 >= 2,
                names[i] > room,
                "{label:?} is {} wide in {room} at width {width}: {} lines",
                names[i],
                drawn.1
            );
        }
        assert!(
            names[0] > group_rect.width() - t::SIZE_SWITCH_W,
            "the longest label has to wrap at width {width}"
        );
    }
}

/// The primary Return-to-stream capsule truncates its label before the trailing shortcut badge
/// instead of painting Spanish/German labels underneath "Start + Select".
#[test]
fn primary_button_label_never_overlaps_shortcut_cap() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let label = "Volver a la transmisión";
    let keys = "Start + Select";
    let mut shapes = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 200.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::Area::new(egui::Id::unique("primary-narrow"))
                .fixed_pos(Pos2::new(4.0, 4.0))
                .show(ui.ctx(), |ui| {
                    ui.set_width(304.0);
                    primary(ui, label, Some(keys));
                });
        });
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    let rect_of = |needle: &str| {
        shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == needle => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{needle:?} not drawn"))
    };
    let label_rect = rect_of(label);
    let keys_rect = rect_of(keys);
    assert!(
        label_rect.right() < keys_rect.left() - 6.0,
        "label {label_rect:?} collides with badge {keys_rect:?}"
    );
}

/// `note` and `problem` line up with the rows' labels and wrap cleanly inside narrow groups.
#[test]
fn note_and_problem_wrap_inside_group_without_expanding_width() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let hint =
        "Abrir los ajustes del mando sale de la transmisión; el juego sigue ejecutándose en el PC.";
    let err = "Reenviar este dispositivo necesita tu contraseña del sistema, pero no hay ningún indicador gráfico de contraseña disponible aquí.";
    let width = 304.0f32;
    let mut group_rect = Rect::NOTHING;
    let mut shapes = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::Area::new(egui::Id::unique("note-wrap"))
                .fixed_pos(Pos2::new(10.0, 10.0))
                .show(ui.ctx(), |ui| {
                    ui.set_width(width);
                    ui.set_max_width(width);
                    group_rect = ui
                        .scope(|ui| {
                            group(ui, |ui| {
                                note(ui, hint);
                                problem(ui, err);
                            });
                        })
                        .response
                        .rect;
                });
        });
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    assert!(
        group_rect.width() <= width + 1.0,
        "group stayed within {width}: {group_rect:?}"
    );
    for needle in [hint, err] {
        let (bounds, rows) = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == needle => {
                    Some((t.visual_bounding_rect(), t.galley.rows.len()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{needle:?} was not drawn"));
        assert!(rows >= 2, "{needle:?} should wrap across multiple lines");
        assert!(
            bounds.left() >= group_rect.left() + PAD - 2.0,
            "{needle:?} lost indent: {bounds:?} in {group_rect:?}"
        );
        assert!(
            bounds.right() <= group_rect.right(),
            "{needle:?} overflowed group: {bounds:?} in {group_rect:?}"
        );
    }
}

/// Every slider starts at the labels' left edge and its number box ends at the controls' right one, and
/// a slider moves nothing under it (each one used to push the page four points to the left).
#[test]
fn a_slider_fills_its_column_and_leaves_the_next_row_in_place() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    for width in [376.0f32, 328.0] {
        let (mut column, mut sliders) = (Rect::NOTHING, Vec::new());
        for _ in 0..3 {
            sliders.clear();
            run(&ctx, Vec::new(), |ui| {
                ui.set_width(width);
                column = ui.available_rect_before_wrap();
                for (mut volume, name) in [(5u16, "Game volume"), (120, "Voice volume")] {
                    let slider = cards::wide(ui, Icon::Speaker, name, None, |ui| {
                        crate::theme::column_slider(
                            ui,
                            &mut volume,
                            0..=200,
                            5.0,
                            crate::theme::percent,
                            |rail| rail,
                            |field| field.suffix("%"),
                        )
                    });
                    sliders.push(slider.rect);
                }
                sliders.push(cards::status_row(ui, "Video encoder", "62%").shrink2(vec2(PAD, 0.0)));
            });
        }
        for rect in &sliders {
            assert!(
                (rect.left() - column.left() - PAD).abs() <= 1.0
                    && (rect.right() - column.right() + PAD).abs() <= 1.0,
                "{rect:?} does not fill {column:?} at {width}"
            );
        }
    }
}

/// What is done at once is one tile with its explanation: a press on either does it.
#[test]
fn an_explained_action_is_one_press_area() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let detail =
        "Leave the stream. The game keeps running and the session stays suspended on the PC.";
    let mut rect = Rect::NOTHING;
    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = run(&ctx, Vec::new(), |ui| {
            rect = explained(ui, Icon::Leave, "Disconnect", detail, false).rect;
        })
        .shapes;
    }
    let drawn: Vec<Rect> = shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if ["Disconnect", detail].contains(&t.galley.text()) => {
                Some(t.visual_bounding_rect())
            }
            _ => None,
        })
        .collect();
    assert_eq!(drawn.len(), 2, "the name and the explanation");
    assert!(drawn.iter().all(|words| rect.contains_rect(*words)));
    assert!(drawn[0].bottom() <= drawn[1].top() + 1.0);
}

/// Hover lightens a row one step, a little past its words, and focus rings it: nothing moves.
#[test]
fn a_row_lightens_on_hover_and_focus_does_not_move_it() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let frame = |events, focus: bool| {
        let mut rect = Rect::NOTHING;
        let output = run(&ctx, events, |ui| {
            let r = opens(ui, "Reconnect", None);
            if focus {
                r.request_focus();
            }
            rect = r.rect;
        });
        (output.shapes, rect)
    };
    // A new window sizes itself over its first frames.
    frame(Vec::new(), false);
    frame(Vec::new(), false);
    let (_, rest) = frame(Vec::new(), false);
    let fills = |shapes: &[egui::epaint::ClippedShape]| -> Vec<(Rect, Color32)> {
        shapes
            .iter()
            .filter_map(|s| {
                if let egui::Shape::Rect(r) = &s.shape {
                    Some((r.rect, r.fill))
                } else {
                    None
                }
            })
            .collect()
    };
    frame(vec![egui::Event::PointerMoved(rest.center())], false);
    let (shapes, _) = frame(Vec::new(), false);
    // The window is still fading in here, so its colours carry its opacity: compare without it.
    let row = fills(&shapes)
        .into_iter()
        .find(|(r, _)| *r == rest.expand2(vec2(HOVER_OUT, 0.0)))
        .map(|(_, c)| c)
        .expect("the row's fill");
    let expected_fill = shade::TINT_CONTROL_FILL.get();
    assert!(
        row.a() > 0 && row.a() <= expected_fill.a(),
        "hover lays a tint on the row: {row:?}"
    );
    assert!(
        same_colour(row, expected_fill),
        "the control tint under any opacity: {row:?}"
    );
    frame(vec![egui::Event::PointerMoved(Pos2::new(5.0, 5.0))], true);
    let (shapes, rect) = frame(Vec::new(), true);
    assert_eq!(rect, rest, "focus does not move or resize the row");
    let around = |colour: Color32| {
        shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Mesh(m) if m.calc_bounds().contains_rect(rest)
            && m.calc_bounds() != rest
            && m.vertices.iter().any(|v| v.color.a() > 0 && same_colour(v.color, colour)))
        })
    };
    assert!(
        around(shade::FOCUS_RING_COLOR.get()),
        "focus is the luminous ring around the row"
    );
}

/// A disabled main action (Resume while End or Close game runs) loses its amber and says so to
/// a screen reader; enabled, it is amber.
#[test]
fn a_disabled_main_action_dims_and_says_so() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    for enabled in [true, false] {
        let (mut rect, mut fill, mut disabled) = (Rect::NOTHING, None, None);
        for _ in 0..4 {
            let output = run(&ctx, Vec::new(), |ui| {
                rect = ui
                    .add_enabled_ui(enabled, |ui| primary(ui, "Resume", None))
                    .inner
                    .rect;
            });
            // Its amber comes as a mesh. The window may still be fading in: compare red with blue.
            let amber = output.shapes.iter().any(|s| match &s.shape {
                egui::Shape::Mesh(m) if rect.contains_rect(m.calc_bounds().shrink(1.0)) => {
                    m.vertices.iter().any(|v| {
                        v.color.a() > 0 && f32::from(v.color.r()) > 1.5 * f32::from(v.color.b())
                    })
                }
                _ => false,
            });
            fill = Some(amber);
            let tree = output
                .platform_output
                .accesskit_update
                .expect("AccessKit is on");
            disabled = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some("Resume"))
                .map(|(_, n)| n.is_disabled())
                .or(disabled);
        }
        let fill = fill.expect("the action's fill");
        assert_eq!(fill, enabled, "amber only while it works");
        assert_eq!(
            disabled,
            Some(!enabled),
            "a screen reader hears whether Resume works"
        );
    }
}

/// A PC command's long name stays inside the menu: it ends in an ellipsis, and the button is
/// no wider than the room.
#[test]
fn a_long_button_label_is_cut_with_an_ellipsis() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let long =
        "Restart the streaming service and reload every display profile on the living room PC";
    let (mut rect, mut room, mut drawn) = (Rect::NOTHING, 0.0, None);
    for _ in 0..3 {
        let output = run(&ctx, Vec::new(), |ui| {
            room = ui.available_width();
            rect = button(ui, long).rect;
        });
        drawn = output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == long => {
                Some((t.galley.elided, t.visual_bounding_rect()))
            }
            _ => None,
        });
    }
    assert!(
        rect.width() <= room + 0.5 && room <= TEST_WIDTH,
        "{rect:?} in {room}"
    );
    let (elided, bounds) = drawn.expect("the label is drawn");
    assert!(elided, "the long label ends in an ellipsis");
    assert!(
        rect.contains_rect(bounds),
        "the label stays inside its button: {bounds:?} in {rect:?}"
    );
    let short = run(&ctx, Vec::new(), |ui| {
        button(ui, "Run command");
    });
    assert!(short.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Run command" && !t.galley.elided)), "a short label stays whole");
}

/// A shortcut's keys wider than its tile close up and stay whole: the German shortcuts page
/// cut Task-Manager's to "Ctrl + Shift +…".
#[test]
fn keys_too_wide_for_a_tile_close_up_instead_of_being_cut() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let texts = |width: f32, detail: &str| {
        let mut out = Vec::new();
        for _ in 0..2 {
            let output = run(&ctx, Vec::new(), |ui| {
                let card = cards::Card {
                    icon: None,
                    label: "Task-Manager",
                    state: Some(detail),
                    on: None,
                    cap: None,
                };
                cards::card(ui, egui::Id::unique("keys"), width, &card);
            });
            out = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.galley.elided)),
                    _ => None,
                })
                .collect();
        }
        out
    };
    // Two points short of what the keys need with their spaces.
    let mut whole = 0.0;
    run(&ctx, Vec::new(), |ui| {
        let font = regular(text::LABEL);
        let keys = "Ctrl + Shift + Esc".to_owned();
        let keys = ui.painter().layout_no_wrap(keys, font, Color32::WHITE);
        whole = keys.size().x;
    });
    let narrow = texts(whole + 2.0 * 11.0 - 2.0, "Ctrl + Shift + Esc");
    assert!(narrow.iter().all(|(_, elided)| !elided), "{narrow:?}");
    assert!(
        narrow.iter().any(|(text, _)| text == "Ctrl+Shift+Esc"),
        "{narrow:?}"
    );
    let wide = texts(220.0, "Ctrl + Shift + Esc");
    assert!(
        wide.iter().any(|(text, _)| text == "Ctrl + Shift + Esc"),
        "room enough keeps the spaces: {wide:?}"
    );
}

/// With "Back opens the stream menu" on, the sheet lists Select for the menu as the Help
/// page does (both through `Style::stream_press`); with it off, it doesn't.
#[test]
fn the_sheet_lists_select_for_the_controls_when_back_opens_them() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    let quit = GamepadQuitCombo::StartSelectLbRb;
    let binding = shortcuts::pad_in(Scope::Stream)
        .find(|b| b.action == Action::StreamControls)
        .expect("the controls' buttons");
    let select = glyphs::spoken(&[Style::Xbox.piece(shortcuts::Button::Back)]);
    for back_opens in [false, true] {
        // AccessKit sends only what changed after the first frame: gather every frame's names.
        let mut names = Vec::new();
        for _ in 0..3 {
            let output = run(&ctx, Vec::new(), |ui| {
                sheet(
                    ui,
                    Style::Xbox,
                    quit,
                    Default::default(),
                    back_opens,
                    false,
                    true,
                );
            });
            let tree = output
                .platform_output
                .accesskit_update
                .expect("AccessKit is on");
            names.extend(
                tree.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned)),
            );
        }
        let pieces = Style::Xbox.stream_press(binding, quit, back_opens);
        let row = format!(
            "{}: {}",
            tr(Action::StreamControls.label()),
            glyphs::spoken(&pieces)
        );
        assert!(names.contains(&row), "{row} on the sheet: {names:#?}");
        assert_eq!(row.ends_with(&format!(" {select}")), back_opens, "{row}");
    }
}

/// Extract a top-level function from an LF or CRLF checkout. Only its final
/// brace starts in column zero.
fn function_source(source: &str, signature: &str) -> String {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("missing {signature}"));
    source[start..]
        .lines()
        .take_while(|line| *line != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

/// What `app/overlay.rs` draws over the stream: `draw_overlay` with the sheet and the Session
/// page, and the Control Center its host (`app/control_center.rs`) draws with its pages.
fn stream_overlay_source() -> (String, String) {
    let overlay = function_source(
        include_str!("../../../desktop/src/app/overlay.rs"),
        "pub(crate) fn draw_overlay(",
    );
    let center = [
        include_str!("../../../desktop/src/app/control_center.rs"),
        include_str!("../../../desktop/src/app/control_center/pages.rs"),
        include_str!("../../../desktop/src/app/control_center/tuning.rs"),
    ]
    .concat();
    (overlay, center)
}

/// Every action the 6.x stream menu had is still in the Control Center (its host and pages run it
/// with these pieces), and the menu lists the sheet of shortcuts.
#[test]
fn the_stream_menu_keeps_every_action() {
    let (overlay, center) = stream_overlay_source();
    let menu = format!("{overlay}{center}");
    for action in [
        "s.toggle_menu(window, pads)",
        "s.overlay_visible = false",
        "s.overlay_mode) = (true, mode)",
        "s.overlay_corner",
        "s.set_video_scaling(",
        "s.mute_microphone(",
        "s.toggle_controller_mouse(",
        "s.set_host_audio(",
        "s.export_statistics = true",
        "s.clipboard(true)",
        "s.clipboard(false)",
        "s.send_shortcut(",
        "s.choose_live_bitrate(mode)",
        "s.set_bitrate(s.bitrate_kbps)",
        "s.keep_start_bitrate()",
        "s.change_rates()",
        // The doctor's trial and its undo (the classic `health_trial` on a host without Stream
        // Doctor 2.0) and Copy report, from the Stream Doctor card.
        "s.doctor_pick(Pick::Apply(",
        "s.doctor_pick(Pick::UndoBitrate)",
        "s.copy_report(",
        "s.set_quality(",
        "s.set_mode(",
        "pads.set_audio(",
        "pads.set_audio_input(",
        "self.next = Some(Page::UsbDevices)",
        "self.usb.page(ui, panel, input.focus_first)",
        "usb_show_refusal(",
        "s.server_command(",
        "session_page_requested = true",
        "Exit::Reconnect",
        "s.exit = Some(Exit::User)",
        "Some(stream::Sheet::FromMenu)",
        "menu_style::sheet(",
    ] {
        assert!(menu.contains(action), "the stream menu lost {action}");
    }
    // Why the PC offers no USB devices shows without opening a fold.
    assert!(
        !menu.contains("|ui| nightjar_desktop_ui::stream_overlay_widgets::usb_show_refusal("),
        "the USB refusal is folded away"
    );
    // Align video to top lives in the settings only.
    assert!(
        !menu.contains("Align video to top"),
        "the stream menu has no Align video to top"
    );
}

fn compact_ws(source: &str) -> String {
    source.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// nightjar#52 and #63, and the Control Center's promise to the stream: with nothing to show the
/// overlay runs no pass at all; the Control Center and the pages in its place draw only inside the
/// open menu's check; the HUD stands on its own surface; nothing samples the video. Opened, the
/// first card takes the focus, so A right after opening never leaves.
#[test]
fn a_closed_menu_adds_nothing_to_the_stream() {
    let (overlay, center) = stream_overlay_source();
    let run = overlay.find("gui.run(").expect("the pass");
    let before_run = compact_ws(&overlay[..run]);
    for guard in [
        "!s.overlay_visible",
        "toast.is_none()",
        "!input_only",
        "!s.menu_visible",
    ] {
        assert!(
            before_run.contains(guard),
            "no pass at all with nothing to show (missing {guard})"
        );
    }
    let hud = include_str!("../ui/stream_hud.rs");
    assert!(
        !hud.contains("glass::") && hud.contains("ob::SURFACE_HUD_FILL"),
        "the HUD stands on its own surface, not on glass"
    );
    assert!(
        !overlay.contains("glass::"),
        "the overlay paints through the HUD and the Control Center"
    );
    for source in [overlay.as_str(), center.as_str(), hud] {
        assert!(
            !source.contains("LIVE_BACKDROP"),
            "nothing reads the stream"
        );
    }
    assert!(
        center.contains("blur_available: false"),
        "no blur pass samples the video"
    );
    let drawn: Vec<usize> = ["control_center::show_page(", "control_center::show("]
        .iter()
        .flat_map(|needle| overlay.match_indices(needle).map(|(at, _)| at))
        .collect();
    assert_eq!(
        drawn.len(),
        3,
        "the Session page, the sheet and the Control Center"
    );
    for at in drawn {
        let opened = overlay[..at]
            .rfind("if s.menu_visible")
            .expect("under the open menu's check");
        assert!(
            !overlay[opened..at].contains("\n        }\n"),
            "the panel stands inside that check"
        );
    }
    assert!(
        center.contains("let focus_first = ctx.memory(|m| m.focused().is_none());"),
        "the first card takes the focus"
    );
}

/// The ways out stand on the row beside Return to stream, after More, each drawn once; every one but a plain
/// Leave asks first. Reconnect is one row, on Power and under a problem it solves.
#[test]
fn leaving_sits_on_the_row_after_more() {
    let (overlay, center) = stream_overlay_source();
    let drawer = compact_ws(&function_source(&center, "fn drawer(")).replace("( ", "(");
    let at = |needle: &str| {
        drawer
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} in the Control Center"))
    };
    assert!(
        at("menu.page.question(quits)") < at("stream_menu::row("),
        "an open question stands in the row's place"
    );
    assert!(
        at("stream_menu::row_leave(id)") < at("next = Some(Page::Confirm(exit))"),
        "a way out of the row goes through its question"
    );
    assert_eq!(
        center.matches("Exit::Reconnect").count(),
        1,
        "Reconnect is one row"
    );
    let menu = include_str!("../stream_menu.rs");
    let row = function_source(menu, "pub fn row<'a>(");
    let at = |needle: &str| {
        row.find(needle)
            .unwrap_or_else(|| panic!("{needle} on the row"))
    };
    assert!(
        at("right.push(more)") < at("way_out(id, disconnect_quits)"),
        "More, then the ways out"
    );
    assert_eq!(row.matches("way_out(").count(), 1, "one set of ways out");
    let ways = function_source(menu, "fn way_out(");
    assert_eq!(
        ways.matches("tr(\"Leave\")").count(),
        1,
        "Leave is drawn once"
    );
    assert_eq!(
        ways.matches("tr(\"Quit game\")").count(),
        1,
        "one exit when leaving quits"
    );
    for source in [overlay.as_str(), center.as_str()] {
        for name in ["tr(\"Leave\")", "tr(\"Return to stream\")"] {
            assert!(!source.contains(name), "{name} is the row's");
        }
    }
    let cards = function_source(menu, "pub fn tab_cards_for_platform(");
    assert!(
        cards.contains("focus_first && index == 0"),
        "the first card takes the focus"
    );
}
