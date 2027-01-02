//! Shared Android fixtures and touch lifetimes, independent of SDL, UIKit and wall time.
use super::*;
use Edge::{Change, Scroll};
use Input::{Key, Mouse};

fn sample() -> Layout {
    Layout::examples(|s| s).remove(0)
}

fn edges(e: &mut Engine) -> Vec<Edge> {
    let mut result = vec![];
    e.flush(|edge| {
        result.push(edge);
        true
    });
    result
}

#[test]
fn shared_android_fixtures_round_trip_including_untouched_gamepad_controls() {
    for raw in [
        include_str!("../../../../app/src/test/resources/touch-layouts/v1-empty.json"),
        include_str!("../../../../app/src/test/resources/touch-layouts/v1-keyboard-mouse.json"),
        include_str!("../../../../app/src/test/resources/touch-layouts/v2-all-controls.json"),
    ] {
        let l = Layout::parse(raw, "Game").unwrap();
        let exported = l.encode().unwrap();
        assert_eq!(Layout::parse(&exported, "Other"), Some(l));
        let input: serde_json::Value = serde_json::from_str(raw).unwrap();
        let output: serde_json::Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(input["version"], output["version"]);
        for (i, b) in input["buttons"].as_array().unwrap().iter().enumerate() {
            for (key, value) in b.as_object().unwrap() {
                assert_eq!(&output["buttons"][i][key], value);
            }
        }
    }
}

#[test]
fn group_scroll_and_pad_key_import() {
    let json = r#"{"version":1,"touch_zones":[],"custom_buttons":[
     {"id":"g","label":"Paint","binding_kind":"group","cx":0.2,"cy":0.2,"width_scale":1,"height_scale":1,"opacity":90,"toggle":false,"close_after_press":false},
     {"id":"a","label":"Undo","binding_kind":"key_chord","keys":[162,90],"group":"g","cx":0.2,"cy":0.3,"width_scale":1,"height_scale":1,"opacity":70,"toggle":false},
     {"id":"b","label":"Scroll","binding_kind":"mouse_scroll","scroll_direction":-1,"group":"g","cx":0.3,"cy":0.3,"width_scale":1,"height_scale":1,"opacity":80,"toggle":false}]}"#;
    let l = Layout::parse(json, "Game").unwrap();
    assert_eq!(
        l.buttons[1].binding,
        Binding::Keys(vec!["CTRL".into(), "Z".into()])
    );
    assert_eq!(Layout::parse(&l.encode().unwrap(), ""), Some(l));
    for invalid in [
        json.replace("162,90", "162,162"),
        json.replace("162,90", "0"),
        json.replace("key_chord", "other"),
        json.replace("\"group\":\"g\"", "\"group\":\"x\""),
        json.replace("\"id\":\"b\"", "\"id\":\"a\""),
        json.replace("\"cx\":0.2", "\"cx\":2"),
        json.replace("\"version\":1", "\"version\":9"),
    ] {
        assert!(Layout::parse(&invalid, "Game").is_none());
    }
}

#[test]
fn layout_selection_and_duplicate_are_independent() {
    let mut p = Panel::default();
    assert!(!p.enabled());
    assert!(p.add(sample()));
    p.placement = Placement::Left;
    assert!(p.enabled());
    assert!(p.duplicate(0, "Sketch".into()));
    assert!(!p.duplicate(0, "Sketch".into()));
    p.layouts[1].buttons[0].name = "Edited".into();
    assert_eq!(p.layouts[0], sample());
    assert_eq!(
        Layout::parse(&sample().encode().unwrap(), ""),
        Some(sample())
    );
    assert_eq!(p.active().unwrap().touch_mode, Some(TouchMode::Off));
}

#[test]
fn simultaneous_holds_toggle_and_shared_chord_release_once_in_reverse() {
    let l = sample();
    let mut e = Engine::default();
    e.down(1, &l.buttons[8], 0);
    e.up(1);
    e.down(2, &l.buttons[1], 1);
    e.down(3, &l.buttons[6], 2);
    e.down(4, &l.buttons[6], 3);
    e.up(3);
    e.tick(150);
    assert_eq!(
        edges(&mut e),
        [
            Change(Key(0xa0), true),
            Change(Key(0xa2), true),
            Change(Key(90), true),
            Change(Key(32), true),
            Change(Key(90), false),
            Change(Key(0xa2), false)
        ]
    );
    assert!(e.pressed("key8"));
    e.reset();
    e.reset();
    e.up(4);
    e.flush(|_| false);
    assert_eq!(
        edges(&mut e),
        [Change(Key(32), false), Change(Key(0xa0), false)]
    );
    e.tick(1000);
    assert!(edges(&mut e).is_empty());
}

#[test]
fn tap_repeat_has_no_catchup_burst_and_mouse_toggle_can_be_cancelled() {
    let mut b = sample().buttons.remove(2);
    let mut e = Engine::default();
    e.down(1, &b, 0);
    e.tick(100);
    e.tick(900);
    e.up(1);
    e.tick(1000);
    e.tick(2000);
    assert_eq!(
        edges(&mut e),
        [true, false, true, false].map(|d| Change(Key(0xdb), d))
    );
    b.binding = Binding::Mouse(3);
    b.press = Press::Toggle;
    for id in 1..=3 {
        e.down(id, &b, id);
        e.up(id);
    }
    assert_eq!(
        edges(&mut e),
        [true, false, true].map(|d| Change(Mouse(3), d))
    );
    e.reset();
    assert_eq!(edges(&mut e), [Change(Mouse(3), false)]);
    b.binding = Binding::Scroll(-1);
    b.press = Press::Hold;
    e.down(1, &b, 1);
    e.tick(381);
    e.up(1);
    e.tick(511);
    assert_eq!(edges(&mut e), [Scroll(-1), Scroll(-1)]);
}

#[test]
fn saved_macro_does_not_continue_after_teardown() {
    let mut b = sample().buttons.remove(0);
    b.binding = Binding::Saved(
        serde_json::from_str(
            r#"{"id":"s","name":"Steps","steps":[{"keys":["A"]},{"keys":["B"]}]}"#,
        )
        .unwrap(),
    );
    let mut e = Engine::default();
    e.down(1, &b, 1);
    e.up(1);
    assert_eq!(edges(&mut e), [Change(Key(65), true)]);
    e.reset();
    e.tick(100);
    assert_eq!(edges(&mut e), [Change(Key(65), false)]);
}

#[test]
fn exact_fast_taps_only_even_with_touch_off() {
    for (delay, radius, near, duration, valid) in [
        (50, 10., false, 120, true),
        (90, 10., false, 120, false),
        (50, 34., false, 120, false),
        (50, 10., true, 120, false),
        (50, 10., false, 320, false),
    ] {
        let mut tap = Tap::default();
        tap.down(1, [50., 60.], 0, radius, near);
        tap.down(2, [70., 80.], delay, 10., false);
        assert!(tap.up(1, duration, Gesture::Two).is_none());
        assert_eq!(
            tap.up(2, duration, Gesture::Two),
            valid.then_some([60., 70.])
        );
    }
    let mut tap = Tap::default();
    tap.down(1, [50., 60.], 0, 10., false);
    assert!(tap.long_press(550, true).is_none());
    assert!(tap.long_press(550, false).is_some());
    assert!(tap.long_press(600, false).is_none());
}

#[test]
fn both_pencil_gestures_dispatch_their_own_action_and_default_to_right_click() {
    for squeeze in [true, false] {
        let mut c = Controller::new(Panel::default(), TouchMode::Direct);
        assert!(c.pencil(squeeze, None, 0));
        c.panel = session().panel;
        for action in [
            Pencil::Off,
            Pencil::PencilOnly,
            Pencil::Popup,
            Pencil::Shortcut(
                serde_json::from_str(r#"{"id":"one","name":"One","keys":["A"]}"#).unwrap(),
            ),
        ] {
            if squeeze {
                c.panel.squeeze = action.clone()
            } else {
                c.panel.double_tap = action.clone()
            }
            assert!(!c.pencil(squeeze, Some([0.1, 0.3]), 5));
            match action {
                Pencil::Off => {
                    assert_eq!(c.touch, TouchMode::Direct);
                    assert!(c.popup.is_none());
                }
                Pencil::PencilOnly => {
                    assert_eq!(c.touch, TouchMode::Off);
                    c.pencil(squeeze, None, 6);
                    assert_eq!(c.touch, TouchMode::Direct);
                }
                Pencil::Popup => {
                    assert_eq!(c.popup, Some([0.1, 0.3]));
                    c.panel.center_popup = true;
                    c.pencil(squeeze, Some([0.1, 0.3]), 6);
                    assert_eq!(c.popup, Some([0.5, 0.5]));
                }
                Pencil::Shortcut(_) => {
                    assert_eq!(edges(&mut c.engine), [Change(Key(65), true)]);
                    c.tick(500, [800., 600.]);
                    assert_eq!(edges(&mut c.engine), [Change(Key(65), false)]);
                }
                Pencil::RightClick => unreachable!(),
            }
        }
    }
}

#[test]
fn cancel_during_backpressure_releases_only_the_accepted_prefix() {
    let mut e = Engine::default();
    e.down(1, &sample().buttons[1], 0);
    e.flush(|edge| edge == Change(Key(162), true));
    e.reset();
    e.flush(|_| false);
    e.reset();
    assert_eq!(edges(&mut e), [Change(Key(162), false)]);
    e.reset();
    assert!(edges(&mut e).is_empty());
}

fn session() -> Controller {
    Controller::new(
        Panel {
            layouts: Layout::examples(|s| s),
            placement: Placement::Left,
            gesture: Gesture::Two,
            squeeze: Pencil::Popup,
            ..Panel::default()
        },
        TouchMode::Direct,
    )
}

fn contact(c: &mut Controller, id: u64, phase: Contact, target: Target, now: u64) -> bool {
    c.finger(id, phase, target, ([200., 300.], [800., 600.]), 10., now)
}

#[test]
fn pencil_only_takes_exact_taps_without_forwarding_palms_or_contact_tails() {
    use Contact::*;
    use Target::*;
    let mut c = session();
    assert_eq!(c.touch, TouchMode::Off);
    for (i, p) in [(1, Down), (2, Down), (1, Up), (2, Up)] {
        assert!(contact(&mut c, i, p, Outside, i * 10));
    }
    assert_eq!(c.popup, Some([0.25, 0.5]));
    c.cancel();
    c.pen(Some(true), 25);
    for (i, p) in [(1, Down), (2, Down), (1, Up), (2, Up)] {
        assert!(contact(&mut c, i, p, Outside, 30 + i * 10));
    }
    assert!(c.popup.is_none());
    assert!(contact(&mut c, 5, Down, Button(6), 80));
    assert_eq!(edges(&mut c.engine), [Change(Key(32), true)]);
    assert!(contact(&mut c, 6, Down, PencilOnly, 100));
    assert_eq!(c.touch, TouchMode::Direct);
    assert!(contact(&mut c, 6, Up, Outside, 105));
    assert!(contact(&mut c, 5, Up, Outside, 120));
    assert_eq!(edges(&mut c.engine), [Change(Key(32), false)]);
    assert!(!contact(&mut c, 7, Down, Outside, 125));
}

#[test]
fn every_exit_releases_latched_keys_and_held_chords() {
    use Contact::*;
    use Target::*;
    for exit in [Close, Layouts, Layout(1), Outside, Padding] {
        let mut c = session();
        for (i, p, target) in [
            (1, Down, Button(8)),
            (1, Up, Button(8)),
            (2, Down, Button(7)),
        ] {
            assert!(contact(&mut c, i, p, target, i * 10));
        }
        assert_eq!(
            edges(&mut c.engine),
            [Change(Key(160), true), Change(Key(164), true)]
        );
        match exit {
            Outside => c.cancel(),
            Padding => {
                contact(&mut c, 2, Cancel, Outside, 60);
            }
            _ => {
                contact(&mut c, 3, Down, exit, 60);
            }
        }
        assert_eq!(
            edges(&mut c.engine),
            [Change(Key(164), false), Change(Key(160), false)]
        );
        if exit == Layout(1) {
            assert_eq!(c.touch, TouchMode::Direct);
        }
        c.tick(500, [800., 600.]);
        assert!(edges(&mut c.engine).is_empty());
    }
}

#[test]
fn pencil_popup_closes_on_lift_and_group_can_stay_open() {
    use Contact::*;
    use Target::*;
    let mut c = session();
    c.pencil(true, Some([0.1, 0.2]), 0);
    assert_eq!(c.popup, Some([0.1, 0.2]));
    assert!(contact(&mut c, 1, Down, Button(6), 20));
    assert!(c.popup.is_some());
    assert_eq!(edges(&mut c.engine), [Change(Key(32), true)]);
    assert!(contact(&mut c, 1, Up, Outside, 150));
    assert!(c.popup.is_none());
    assert_eq!(edges(&mut c.engine), [Change(Key(32), false)]);
    c.panel.layouts[0].buttons[0].binding = Binding::Group {
        close_after_press: false,
    };
    c.panel.layouts[0].buttons[1].group = "key0".into();
    for (i, p) in [(0, Down), (0, Up), (1, Down), (1, Up)] {
        contact(&mut c, i, p, Button(i as usize), 200 + i);
    }
    assert_eq!(c.group, Some(0));
    contact(&mut c, 8, Down, Close, 220);
    assert_eq!(c.group, None);
}

#[test]
fn hit_grid_respects_notch_home_indicator_and_hover_at_all_corners() {
    use crate::panel_follow::Rect;
    let mut c = session();
    let mut grid = Grid::default();
    for (width, height, side, top, bottom) in [
        (1194., 834., 0., 24., 20.),
        (852., 393., 59., 0., 21.),
        (393., 852., 0., 59., 34.),
        (568., 320., 0., 0., 0.),
    ] {
        let safe = Rect {
            x: side,
            y: top,
            w: width - 2. * side,
            h: height - top - bottom,
        };
        for popup in [
            None,
            Some([0., 0.]),
            Some([0., 1.]),
            Some([1., 0.]),
            Some([1., 1.]),
        ] {
            c.popup = popup;
            grid.arrange(&c, [width, height], safe);
            assert!(!grid.targets.is_empty());
            for &(r, t) in &grid.targets {
                assert!(
                    r.x >= side
                        && r.y >= top
                        && r.x + r.w <= width - side + 0.001
                        && r.y + r.h <= height - bottom + 0.001,
                    "{r:?} outside {safe:?}"
                );
                assert!(r.w >= 44. && r.h >= 44.);
                assert_eq!(grid.hit([r.x + r.w / 2., r.y + r.h / 2.]), t);
            }
            assert_eq!(grid.hit([0., 0.]), Target::Outside);
        }
    }
}

#[test]
fn conflicting_android_views_cannot_change_a_key_and_the_export_has_both_views() {
    let l = sample();
    let mut file: serde_json::Value = serde_json::from_str(&l.encode().unwrap()).unwrap();
    assert_eq!(file["buttons"][0]["keys"], "CTRL + Z");
    assert_eq!(
        file["custom_buttons"][0]["keys"],
        serde_json::json!([162, 90])
    );
    file["custom_buttons"][0]["keys"] = serde_json::json!([162, 88]);
    assert!(Layout::parse(&file.to_string(), "Game").is_none());
}

#[test]
fn shared_panel_file_round_trips_the_group_wheel_and_keyboard_views() {
    let source =
        include_str!("../../../../app/src/test/resources/touch-layouts/v1-shortcut-panel.json");
    let l = Layout::parse(source, "").unwrap();
    assert_eq!(l.buttons.len(), 3);
    assert_eq!(
        l.buttons[0].binding,
        Binding::Group {
            close_after_press: false
        }
    );
    assert_eq!(l.buttons[1].group, "tools");
    assert_eq!(l.buttons[2].binding, Binding::Scroll(1));
    assert_eq!(Layout::parse(&l.encode().unwrap(), ""), Some(l));
}

#[test]
fn edit_copy_move_remove_and_reuse_a_slot_without_losing_children() {
    let mut panel = session().panel;
    let name = panel.available_name("Photoshop");
    assert_eq!(name, "Photoshop (2)");
    assert!(panel.duplicate(panel.selected, name));
    let l = &mut panel.layouts[panel.selected];
    let mut group = l.new_button("Tools").unwrap();
    group.binding = Binding::Group {
        close_after_press: true,
    };
    l.buttons[0].group.clone_from(&group.id);
    l.buttons.push(group);
    l.move_button(1, 1);
    assert_eq!(l.buttons[l.positions("")[0]].name, "Brush −");
    assert!(l.valid());
    l.remove_button(9);
    assert!(l.buttons[0].group.is_empty());
    l.remove_button(6);
    l.buttons.push(l.new_button("Again").unwrap());
    assert!(l.valid());
    assert_eq!(Layout::parse(&l.encode().unwrap(), ""), Some(l.clone()));
    assert_eq!(panel.layouts[0], sample());
}

#[test]
fn fold_move_switch_and_open_in_one_event_batch_refreshes_the_hit_grid() {
    use crate::panel_follow::Rect;
    let mut c = session();
    let mut grid = Grid::default();
    grid.arrange(
        &c,
        [1194., 834.],
        Rect {
            x: 0.,
            y: 24.,
            w: 1194.,
            h: 790.,
        },
    );
    for (i, t) in [
        Target::Close,
        Target::Handle,
        Target::Move,
        Target::Layouts,
        Target::Layout(1),
    ]
    .into_iter()
    .enumerate()
    {
        let r = grid.targets.iter().find(|(_, hit)| *hit == t).unwrap().0;
        let pos = [r.x + r.w / 2., r.y + r.h / 2.];
        assert_eq!(grid.hit(pos), t);
        for phase in [Contact::Down, Contact::Up] {
            assert!(c.finger(2, phase, t, (pos, [1194., 834.]), 10., 100 + i as u64));
            grid.refresh(&c);
        }
        if t == Target::Move {
            assert!(grid.bounds.x > 600.);
        }
    }
    assert_eq!(c.panel.selected, 1);
    assert_eq!(c.touch, TouchMode::Direct);
    assert!(!grid.targets.iter().any(|(_, t)| *t == Target::Button(8)));
}

#[test]
fn pad_geometry_and_macro_steps_survive_an_export_without_reordering_the_grid() {
    let mut l = sample();
    l.buttons[0].binding = Binding::Group {
        close_after_press: true,
    };
    l.buttons[1].binding = Binding::Scroll(1);
    l.buttons[1].height = 0.087;
    l.buttons[2].group = l.buttons[0].id.clone();
    l.buttons[2].binding = Binding::Saved(
        serde_json::from_str(
            r#"{"id":"macro","name":"Steps","steps":[{"keys":["A"]},{"keys":["B"]}]}"#,
        )
        .unwrap(),
    );
    l.buttons[3].binding = Binding::Saved(
        serde_json::from_str(r#"{"id":"one","name":"Copy","keys":["CTRL","C"]}"#).unwrap(),
    );
    let json = l.encode().unwrap();
    let loaded = Layout::parse(&json, "").unwrap();
    assert_eq!(l, loaded);
    assert_eq!(l.positions(""), loaded.positions(""));
}

#[test]
fn an_edit_press_never_sends_the_tap_or_toggle_and_a_hold_never_opens_edit() {
    use Contact::*;
    use Target::*;
    for index in [0, 8] {
        let mut c = session();
        assert!(contact(&mut c, 1, Down, Button(index), 100));
        assert!(edges(&mut c.engine).is_empty());
        c.tick(749, [800., 600.]);
        assert!(c.edit.is_none());
        c.tick(750, [800., 600.]);
        assert_eq!(c.edit, Some(Some(index)));
        assert!(contact(&mut c, 1, Up, Button(index), 800));
        assert!(edges(&mut c.engine).is_empty());
    }
    let mut c = session();
    assert!(contact(&mut c, 1, Down, Button(6), 100));
    assert_eq!(edges(&mut c.engine), [Change(Key(32), true)]);
    c.tick(10_000, [800., 600.]);
    assert!(c.edit.is_none());
    assert!(contact(&mut c, 1, Up, Outside, 10_500));
    assert_eq!(edges(&mut c.engine), [Change(Key(32), false)]);
}

#[test]
fn changing_pages_cancels_pending_taps_and_releases_keys_but_keeps_the_group() {
    use Contact::*;
    use Target::*;
    let mut c = session();
    c.group = Some(3);
    contact(&mut c, 1, Down, Button(8), 10);
    contact(&mut c, 2, Down, Button(7), 20);
    assert_eq!(edges(&mut c.engine), [Change(Key(164), true)]);
    contact(&mut c, 3, Down, Next, 50);
    assert_eq!(c.page, 1);
    assert_eq!(c.group, Some(3));
    assert_eq!(edges(&mut c.engine), [Change(Key(164), false)]);
    for id in 1..=3 {
        assert!(contact(&mut c, id, Up, Outside, 100));
    }
    c.tick(1000, [800., 600.]);
    assert!(edges(&mut c.engine).is_empty());
    assert!(c.edit.is_none());
}

#[test]
fn a_popup_tap_holds_its_chord_until_the_transport_has_had_time_to_send_it() {
    use Contact::*;
    use Target::*;
    let mut c = session();
    c.pencil(true, None, 0);
    contact(&mut c, 1, Down, Button(0), 100);
    contact(&mut c, 1, Up, Button(0), 120);
    c.tick(120, [800., 600.]);
    assert_eq!(
        edges(&mut c.engine),
        [Change(Key(162), true), Change(Key(90), true)]
    );
    c.tick(300, [800., 600.]);
    assert!(c.popup.is_none());
    assert_eq!(
        edges(&mut c.engine),
        [Change(Key(90), false), Change(Key(162), false)]
    );
}

#[test]
fn long_blank_and_control_filenames_import_without_failing() {
    let raw = include_str!("../../../../app/src/test/resources/touch-layouts/v1-empty.json");
    let overlong = "a".repeat(120);
    let l = Layout::parse(raw, &overlong).expect("overlong filename");
    assert_eq!(l.name.encode_utf16().count(), shortcuts::MAX_NAME);
    assert!(l.valid());

    let emoji_edge = format!("{}{}", "x".repeat(79), "🎨");
    let l = Layout::parse(raw, &emoji_edge).expect("emoji at utf16 boundary");
    assert_eq!(l.name.encode_utf16().count(), 79);
    assert!(l.valid());

    for blank in ["", "   \t\n  ", "\u{0007}\u{001f}"] {
        let l = Layout::parse(raw, blank).expect("blank or control filename");
        assert_eq!(l.name, "Layout");
        assert!(l.valid());
    }

    let with_ctrl = Layout::parse(raw, "My\u{0000} Pad\n").expect("control chars in filename");
    assert_eq!(with_ctrl.name, "My Pad");
    assert!(with_ctrl.valid());

    let mut panel = Panel::default();
    let first = panel.available_name(&with_ctrl.name);
    assert_eq!(first, "My Pad");
    let mut c = with_ctrl.clone();
    c.name = first;
    assert!(panel.add(c));
    assert_eq!(panel.available_name(&with_ctrl.name), "My Pad (2)");
}

#[test]
fn android_pad_metadata_unknown_fields_and_unshown_controls_round_trip() {
    let raw = r#"{
      "version": 1,
      "relative_aim": true,
      "future_top": {"nested": [1, 2]},
      "touch_zones": [
        {"id": "look", "kind": "look_mouse", "left": 0.5, "top": 0.0, "right": 1.0, "bottom": 1.0, "opacity": 40}
      ],
      "buttons": [
        {
          "id": "jump",
          "name": "Jump",
          "type": "keyboard",
          "keys": "SPACE",
          "toggle": false,
          "x": 0.1,
          "y": 0.1,
          "width": 0.1,
          "height": 0.06,
          "future_portable_field": "keep-me"
        }
      ],
      "custom_buttons": [
        {
          "id": "jump",
          "label": "Jump",
          "shape": "round",
          "binding_kind": "key",
          "keys": [32],
          "cx": 0.15,
          "cy": 0.13,
          "width_scale": 1.0,
          "height_scale": 1.09,
          "opacity": 90,
          "toggle": false,
          "drag_aim": true,
          "haptic": "tick",
          "secondary": "key:45",
          "picture": "custom_pic",
          "future_custom_field": 42
        },
        {
          "id": "pad_lb",
          "label": "LB",
          "shape": "round",
          "binding_kind": "gamepad_button",
          "gamepad_button": "lb",
          "cx": 0.2,
          "cy": 0.2,
          "width_scale": 1.0,
          "height_scale": 1.0,
          "opacity": 80,
          "toggle": false
        },
        {
          "id": "aim_slider",
          "label": "Zoom",
          "shape": "pill",
          "binding_kind": "slider",
          "slider": "RY:v:spring",
          "cx": 0.8,
          "cy": 0.4,
          "width_scale": 1.0,
          "height_scale": 2.0,
          "opacity": 75,
          "toggle": false
        },
        {
          "id": "swap",
          "label": "Next",
          "shape": "rect",
          "binding_kind": "switch_layout",
          "switch_preset_id": "combat",
          "switch_toggle_back": true,
          "cx": 0.9,
          "cy": 0.1,
          "width_scale": 1.0,
          "height_scale": 1.0,
          "opacity": 85,
          "toggle": false
        }
      ]
    }"#;

    let loaded = Layout::parse(raw, "Pad").expect("Android pad layout with extra fields");
    assert_eq!(loaded.buttons.len(), 1);
    assert_eq!(loaded.buttons[0].id, "jump");
    assert_eq!(loaded.unshown_count(), 3);

    let v2 = Layout::parse(
        include_str!("../../../../app/src/test/resources/touch-layouts/v2-all-controls.json"),
        "Game",
    )
    .unwrap();
    assert_eq!(v2.unshown_count(), 5);

    let exported = loaded.encode().expect("encode");
    let out: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(out["relative_aim"], serde_json::json!(true));
    assert_eq!(out["future_top"], serde_json::json!({"nested": [1, 2]}));
    assert_eq!(out["touch_zones"].as_array().unwrap().len(), 1);
    assert_eq!(out["touch_zones"][0]["id"], "look");
    assert_eq!(out["buttons"][0]["future_portable_field"], "keep-me");
    let custom = out["custom_buttons"].as_array().unwrap();
    assert_eq!(custom.len(), 4);
    let jump_pad = custom.iter().find(|v| v["id"] == "jump").unwrap();
    assert_eq!(jump_pad["shape"], "round");
    assert_eq!(jump_pad["drag_aim"], true);
    assert_eq!(jump_pad["haptic"], "tick");
    assert_eq!(jump_pad["secondary"], "key:45");
    assert_eq!(jump_pad["picture"], "custom_pic");
    assert_eq!(jump_pad["future_custom_field"], 42);
    for id in ["pad_lb", "aim_slider", "swap"] {
        assert!(custom.iter().any(|v| v["id"] == id), "missing {id}");
    }
    assert_eq!(Layout::parse(&exported, "Other"), Some(loaded));
}

#[test]
fn unknown_newer_touch_mode_and_press_round_trip() {
    let raw = r#"{
      "version": 1,
      "name": "Future",
      "touch_mode": "future_mode",
      "buttons": [
        {
          "id": "a",
          "name": "A",
          "type": "keyboard",
          "keys": "A",
          "toggle": false,
          "press": "double_tap_future",
          "x": 0.1,
          "y": 0.1,
          "width": 0.1,
          "height": 0.06
        }
      ],
      "custom_buttons": [
        {
          "id": "b",
          "label": "B",
          "binding_kind": "mouse_scroll",
          "scroll_direction": 1,
          "toggle": true,
          "press": "latch_future",
          "cx": 0.5,
          "cy": 0.5,
          "width_scale": 1.0,
          "height_scale": 1.0,
          "opacity": 80
        }
      ]
    }"#;
    let loaded = Layout::parse(raw, "Fallback").expect("unknown enums should import");
    assert_eq!(loaded.touch_mode, None);
    assert_eq!(loaded.buttons[0].press, Press::Hold);
    assert_eq!(loaded.buttons[1].press, Press::Toggle);
    let exported = loaded.encode().unwrap();
    let out: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(out["touch_mode"], "future_mode");
    assert_eq!(out["buttons"][0]["press"], "double_tap_future");
    let custom = out["custom_buttons"].as_array().unwrap();
    let b = custom.iter().find(|v| v["id"] == "b").unwrap();
    assert_eq!(b["press"], "latch_future");
    assert_eq!(Layout::parse(&exported, "Other"), Some(loaded));
}

#[test]
fn a_file_cannot_bring_two_controls_of_one_name_or_something_that_is_no_way_to_press() {
    let file = |kept: &str, press: &str, mode: &str| {
        format!(
            r#"{{"version":1,"name":"A","touch_mode":{mode},
            "buttons":[{{"id":"a","name":"A","type":"keyboard","keys":"A","toggle":false,
            "press":{press},"x":0.1,"y":0.1,"width":0.1,"height":0.06}}],
            "custom_buttons":[{{"id":"{kept}","label":"B","binding_kind":"gamepad_button",
            "gamepad_button":"a","toggle":false,"cx":0.5,"cy":0.5,"width_scale":1.0,
            "height_scale":1.0,"opacity":80}}]}}"#
        )
    };
    let good = Layout::parse(&file("b", r#""later""#, r#""later""#), "F").unwrap();
    assert!(Layout::parse(&good.encode().unwrap(), "F").is_some());
    assert!(Layout::parse(&file("a", r#""later""#, r#""later""#), "F").is_none());
    for bad in ["7", "{}", "[1]", "true"] {
        assert!(
            Layout::parse(&file("b", bad, "null"), "F").is_none(),
            "{bad}"
        );
        assert!(
            Layout::parse(&file("b", "null", bad), "F").is_none(),
            "{bad}"
        );
    }

    let mut settings = good.clone();
    settings
        .preserve
        .fields
        .insert("buttons".into(), serde_json::json!([]));
    assert!(!settings.valid());
    let mut many = good;
    let one = many.preserve.custom_buttons[0].clone();
    many.preserve.custom_buttons = (0..256)
        .map(|n| {
            let mut item = one.clone();
            item["id"] = format!("pad{n}").into();
            item
        })
        .collect();
    assert!(!many.valid());
    many.preserve.custom_buttons.pop();
    assert!(many.valid());
}

#[test]
fn choosing_how_a_button_is_pressed_replaces_what_a_newer_app_had_set() {
    let raw = r#"{"version":1,"name":"A","buttons":[{"id":"a","name":"A","type":"keyboard",
        "keys":"A","toggle":false,"press":"later","x":0.1,"y":0.1,"width":0.1,"height":0.06}]}"#;
    let mut layout = Layout::parse(raw, "F").unwrap();
    layout.buttons[0].press = Press::Tap;
    layout.press_chosen("a");
    let back = Layout::parse(&layout.encode().unwrap(), "F").unwrap();
    assert_eq!(back.buttons[0].press, Press::Tap);
    assert!(back.preserve.button_fields.is_empty());
}

#[test]
fn popup_hold_allows_pencil_outside_and_closes_on_first_pencil_touch_after_release() {
    use Contact::*;
    use Target::*;
    let mut c = session();
    c.panel.stay_open = true;
    c.pencil(true, Some([0.3, 0.4]), 0);
    assert_eq!(c.popup, Some([0.3, 0.4]));

    // Hold Pick color (Alt, button 7) with finger 1.
    assert!(contact(&mut c, 1, Down, Button(7), 10));
    assert_eq!(edges(&mut c.engine), [Change(Key(164), true)]);

    // Pencil touches outside while finger 1 holds Alt: NOT consumed, popup stays, Alt stays down.
    assert!(!c.pen_outside());
    assert_eq!(c.popup, Some([0.3, 0.4]));
    assert!(edges(&mut c.engine).is_empty());

    // Finger 1 releases Alt: key goes up, popup stays open (stay_open = true).
    assert!(contact(&mut c, 1, Up, Button(7), 50));
    assert_eq!(edges(&mut c.engine), [Change(Key(164), false)]);
    assert_eq!(c.popup, Some([0.3, 0.4]));

    // First Pencil touch outside after release: closes popup AND is NOT consumed (reaches PC).
    assert!(!c.pen_outside());
    assert!(c.popup.is_none());
}

#[test]
fn per_button_keep_open_overrides_panel_setting_and_round_trips_android_json() {
    use Contact::*;
    use Target::*;

    // Default panel: stay_open = false ("Close after one press").
    let mut c = session();
    c.panel.stay_open = false;
    c.panel.layouts[0].buttons[0].keep_open = KeepOpen::Panel; // Undo (Tap) -> closes
    c.panel.layouts[0].buttons[7].keep_open = KeepOpen::Stay; // Pick color (Hold) -> stays

    c.pencil(true, Some([0.2, 0.3]), 0);
    assert!(contact(&mut c, 1, Down, Button(7), 10));
    assert!(contact(&mut c, 1, Up, Button(7), 30));
    assert!(
        c.popup.is_some(),
        "KeepOpen::Stay must keep popup open even when panel closes after one press"
    );

    // Undo (KeepOpen::Panel) still closes after its tap completes.
    assert!(contact(&mut c, 2, Down, Button(0), 40));
    assert!(contact(&mut c, 2, Up, Button(0), 50));
    c.tick(300, [800., 600.]);
    assert!(
        c.popup.is_none(),
        "KeepOpen::Panel follows panel stay_open=false"
    );

    // Flip panel to stay_open = true; KeepOpen::Close must still close after pressing.
    c.panel.stay_open = true;
    c.panel.layouts[0].buttons[0].keep_open = KeepOpen::Close;
    c.pencil(true, Some([0.2, 0.3]), 400);
    assert!(contact(&mut c, 3, Down, Button(0), 410));
    assert!(contact(&mut c, 3, Up, Button(0), 420));
    c.tick(700, [800., 600.]);
    assert!(
        c.popup.is_none(),
        "KeepOpen::Close must close popup even when panel stay_open=true"
    );

    // Export / import round-trip, default omission, and unknown future value preservation.
    let mut layout = sample();
    layout.buttons[0].keep_open = KeepOpen::Close;
    layout.buttons[7].keep_open = KeepOpen::Stay;
    let encoded = layout.encode().expect("encode");
    let json: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(json["buttons"][0]["keep_open"], "close");
    assert_eq!(json["buttons"][7]["keep_open"], "stay");
    assert!(
        json["buttons"][1].get("keep_open").is_none(),
        "default KeepOpen::Panel is omitted for clean older-version compatibility"
    );
    let parsed = super::Layout::parse(&encoded, "Game").expect("parse");
    assert_eq!(parsed, layout);

    // Unknown newer keep_open string loads as Panel and round-trips untouched until chosen.
    let future = r#"{"version":1,"name":"Future","buttons":[{"id":"a","name":"A","type":"keyboard",
        "keys":"A","toggle":false,"keep_open":"until_zoom","x":0.1,"y":0.1,"width":0.1,"height":0.06}]}"#;
    let mut loaded = super::Layout::parse(future, "F").expect("future keep_open");
    assert_eq!(loaded.buttons[0].keep_open, KeepOpen::Panel);
    let re = serde_json::from_str::<serde_json::Value>(&loaded.encode().unwrap()).unwrap();
    assert_eq!(re["buttons"][0]["keep_open"], "until_zoom");
    loaded.buttons[0].keep_open = KeepOpen::Stay;
    loaded.keep_open_chosen("a");
    let chosen = super::Layout::parse(&loaded.encode().unwrap(), "F").unwrap();
    assert_eq!(chosen.buttons[0].keep_open, KeepOpen::Stay);
    assert!(chosen.preserve.button_fields.is_empty());
}

#[test]
fn popup_without_hover_opens_at_last_pencil_touch_until_one_minute_or_turn() {
    use crate::panel_follow::Rect;

    let mut c = session();
    c.panel.double_tap = Pencil::Popup;
    c.panel.squeeze = Pencil::Popup;

    // Never touched and no hover -> middle as today.
    c.pencil(false, None, 100);
    assert_eq!(c.popup, Some([0.5, 0.5]));
    c.cancel();

    // Touch near bottom-right corner -> double-tap without hover opens there (kept inside screen).
    c.pen_touch([0.98, 0.96], 1_000);
    c.pencil(false, None, 1_500);
    assert_eq!(c.popup, Some([0.98, 0.96]));
    let mut grid = Grid::default();
    let safe = Rect {
        x: 0.,
        y: 24.,
        w: 1194.,
        h: 790.,
    };
    grid.arrange(&c, [1194., 834.], safe);
    assert!(
        grid.bounds.x >= safe.x
            && grid.bounds.y >= safe.y
            && grid.bounds.x + grid.bounds.w <= safe.x + safe.w + 0.001
            && grid.bounds.y + grid.bounds.h <= safe.y + safe.h + 0.001,
        "popup at edge must stay inside screen: {:?}",
        grid.bounds
    );

    // With hover, hover still wins over last touch.
    c.pencil(true, Some([0.2, 0.3]), 2_000);
    assert_eq!(c.popup, Some([0.2, 0.3]));

    // Still within 1 minute (59,999 ms later) -> uses last touch.
    c.pencil(true, None, 60_999);
    assert_eq!(c.popup, Some([0.98, 0.96]));

    // After 1 minute without a touch (60,000 ms) -> middle as today.
    c.pencil(true, None, 61_000);
    assert_eq!(c.popup, Some([0.5, 0.5]));

    // Fresh touch, then device turns -> middle as today.
    c.pen_touch([0.25, 0.75], 70_000);
    c.pencil(false, None, 70_500);
    assert_eq!(c.popup, Some([0.25, 0.75]));
    c.clear_pen_touch();
    c.pencil(false, None, 71_000);
    assert_eq!(c.popup, Some([0.5, 0.5]));

    // center_popup still forces middle even with a recent touch.
    c.pen_touch([0.25, 0.75], 72_000);
    c.panel.center_popup = true;
    c.pencil(false, None, 72_500);
    assert_eq!(c.popup, Some([0.5, 0.5]));
}
