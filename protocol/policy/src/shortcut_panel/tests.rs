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
    assert!(p.duplicate("Sketch".into()));
    assert!(!p.duplicate("Sketch".into()));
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
    e.reset();
    assert_eq!(
        edges(&mut e),
        [true, false, true, false].map(|d| Change(Mouse(3), d))
    );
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
    e.reset();
    e.tick(100);
    assert_eq!(
        edges(&mut e),
        [Change(Key(65), true), Change(Key(65), false)]
    );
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
fn system_preference_and_squeeze_end_gate_every_pencil_action() {
    assert_eq!(Panel::default().double_tap, Pencil::RightClick);
    assert_eq!(Panel::default().squeeze, Pencil::RightClick);
    for a in [Pencil::Popup, Pencil::PencilOnly, Pencil::RightClick] {
        assert_eq!(a.action(true, true), Some(&a));
        assert_eq!(a.action(false, true), None);
        assert_eq!(a.action(true, false), None);
    }
    assert_eq!(Pencil::Off.action(true, true), None);
}
