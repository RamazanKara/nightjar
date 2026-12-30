//! iOS keyboard behavior without an SDL window or a device.

use super::super::tests::notice;
use super::*;
use crate::config::Settings;
use crate::stream::mobile_runtime::{MobileRuntime, SafeInsets};
use nightjar_policy::touch_modes::{FingerTapAction, TouchAction, TouchConfig, TouchStateMachine};

fn field(serial: u32, top: u16, bottom: u16) -> TextInputNotice {
    TextInputNotice {
        serial,
        rect: Some(FieldRect {
            left: 10000,
            right: 55000,
            top,
            bottom,
        }),
        ..notice(NoticeKind::Raise, InputType::Text)
    }
}

fn tap(f: &mut TextField, point: (f32, f32)) {
    f.finger_down(point, VideoViewport::default(), TouchMode::MultiTouch);
    f.finger_up(true);
}

#[test]
fn only_ios_with_rect_support_requests_positions() {
    assert!(!request(true, false, &HostCapabilities::UNKNOWN).field_rect);
    for version in [0, 1, 2, 3, 4] {
        let caps = HostCapabilities::from_server_info_xml(&format!(
            "<root><TextInputVersion>{version}</TextInputVersion></root>"
        ))
        .unwrap();
        let req = request(true, false, &caps);
        assert_eq!(req.field_rect, version >= 3);
        assert!(!req.surrounding_text && !req.element_ids && req.max_text == 0);
        assert!(!request(false, false, &caps).field_rect);
    }
}

#[test]
fn autofocus_elsewhere_waits_for_a_real_tap_and_dismissal_keeps_host_focus() {
    let mut f = TextField::default();
    let mut n = field(1, 48000, 62000);
    tap(&mut f, (0.95, 0.85));
    f.notice_ios(&n, true, true, false);
    assert!(!f.is_focused(), "Run took focus after an unrelated tap");
    tap(&mut f, (0.5, 0.85));
    assert!(f.is_focused());
    f.started = f.focused;
    f.opened = Some((Instant::now(), 0));
    f.sync_ios(false, false, false, false);
    assert!(
        !f.active() && !f.is_focused() && f.opened.is_none(),
        "Return stops SDL"
    );
    n.kind = NoticeKind::Update;
    n.serial += 1;
    f.notice_ios(&n, true, true, false);
    assert!(!f.is_focused());
    tap(&mut f, (0.5, 0.85));
    assert!(f.is_focused());
    f.put_away(); // menu
    tap(&mut f, (0.5, 0.85));
    assert!(f.is_focused());
    f.started = f.focused;
    tap(&mut f, (0.5, 0.3));
    assert!(!f.is_focused() && f.held(false).is_none());
    n.serial += 1;
    f.notice_ios(&n, true, true, false);
    assert!(!f.is_focused(), "stale field update after tapping X");
    n.serial += 1;
    n.rect = field(0, 12000, 24000).rect;
    f.notice_ios(&n, true, true, false);
    assert!(f.is_focused(), "same tap focused another field");
    f.sync_ios(true, true, false, true);
    assert!(!f.is_focused(), "physical keyboard");
}

/// A window dragged with its field focused (Rubylight#338): the PC tells the new place as soon as
/// it hears of the tap there, and later when nobody taps.
#[test]
fn a_field_tapped_after_a_drag_opens_once_its_new_place_comes() {
    for (answer, opens) in [(Some(40), true), (Some(600), false), (None, false)] {
        let mut f = TextField::default();
        f.notice_ios(&field(1, 12000, 16000), true, true, false);
        f.finger_down((0.5, 0.1), VideoViewport::default(), TouchMode::MultiTouch);
        f.finger_up(false);
        assert!(!f.is_focused(), "a drag");
        if let Some(after) = answer {
            tap(&mut f, (0.5, 0.65));
            assert!(!f.is_focused(), "the field is elsewhere, as far as known");
            f.ios.tap.as_mut().unwrap().0 -= Duration::from_millis(after);
        }
        let mut moved = field(2, 41000, 45000);
        moved.kind = NoticeKind::Update;
        f.notice_ios(&moved, true, true, false);
        assert_eq!(f.is_focused(), opens, "{answer:?} ms after the tap");
        // Whatever came before, a tap at the place the PC told last opens it.
        tap(&mut f, (0.5, 0.65));
        assert!(f.is_focused());
    }
}

/// An editor taller than the room above the keyboard, dragged a little: the tap already hits the
/// place known before, and the new place the PC tells for it must not lose the tapped line.
#[test]
fn a_tap_in_a_tall_editor_that_moved_keeps_its_line() {
    let caret = |top, kind, late| {
        let mut f = TextField::default();
        f.notice_ios(&field(1, 6000, 60000), true, true, false);
        tap(&mut f, (0.5, 0.8));
        f.started = f.focused;
        if late {
            f.ios.caret.as_mut().unwrap().1 -= ASKED;
        }
        let mut moved = field(2, top, 62000);
        moved.kind = kind;
        f.notice_ios(&moved, true, true, false);
        f.pan_target(200.0).unwrap().caret
    };
    assert_eq!(caret(8000, NoticeKind::Update, false), Some(0.8));
    assert_eq!(caret(56000, NoticeKind::Update, false), None, "below it");
    assert_eq!(caret(8000, NoticeKind::Raise, false), None, "another field");
    assert_eq!(caret(8000, NoticeKind::Update, true), None, "moved later");
}

/// The search of the PC's console: a tap on its button moves the focus into a new field, which
/// has to be under the finger to count as tapped.
#[test]
fn a_search_opens_the_keyboard_only_in_the_place_of_its_button() {
    for (top, opens) in [(6000, true), (30000, false)] {
        let mut f = TextField::default();
        tap(&mut f, (0.3, 0.1));
        f.notice_ios(&field(1, top, top + 2000), true, true, false);
        assert_eq!(f.is_focused(), opens, "a field from {top}");
    }
}

#[test]
fn lower_retires_focus_and_stale_notices_cannot_restore_it() {
    let mut f = TextField::default();
    let mut n = field(u32::MAX, 14000, 26000);
    tap(&mut f, (0.5, 0.3));
    f.notice_ios(&n, true, true, false);
    f.started = f.focused;
    assert!(f.pan_target(200.0).is_some());
    n.kind = NoticeKind::Lower;
    n.serial = 0;
    f.notice_ios(&n, true, true, false);
    f.notice_ios(&field(u32::MAX, 14000, 26000), true, true, false);
    tap(&mut f, (0.5, 0.3));
    assert!(!f.is_focused() && f.held(false).is_none());
    assert!(f.pan_target(200.0).is_none());
}

#[test]
fn an_outside_release_cancels_even_a_search_hold_that_started_mid_tap() {
    let mut f = TextField::default();
    let mut n = field(1, 42000, 61000);
    n.input_type = InputType::Search;
    f.notice_ios(&n, true, true, false);
    tap(&mut f, (0.5, 0.8));
    f.started = f.focused;
    let before = f.pan_target(200.0);
    f.finger_down((0.5, 0.2), VideoViewport::default(), TouchMode::Direct);
    n.kind = NoticeKind::Lower;
    n.serial += 1;
    f.notice_ios(&n, true, true, false);
    assert!(f.held(false).is_some() && f.pan_target(200.0) == before);
    f.finger_up(true);
    assert!(f.held(false).is_none() && f.pan_target(200.0).is_none());
}

#[test]
fn legacy_duo_waits_for_a_tap_and_only_holds_start_search() {
    let mut f = TextField::default();
    let mut n = notice(NoticeKind::Raise, InputType::Search);
    f.notice_ios(&n, true, false, false);
    assert!(!f.is_focused());
    tap(&mut f, (0.5, 0.5));
    f.settle();
    assert!(!f.is_focused());
    f.ios.tap.as_mut().unwrap().0 -= SETTLED;
    f.settle();
    assert!(f.is_focused());
    f.started = f.focused;
    n.kind = NoticeKind::Lower;
    n.serial += 1;
    f.notice_ios(&n, true, false, false);
    assert!(f.held(false).is_some());
    n.kind = NoticeKind::Raise;
    n.serial += 1;
    f.notice_ios(&n, true, false, false);
    assert!(f.is_focused());
    f.put_away();
    tap(&mut f, (0.5, 0.5));
    f.ios.tap.as_mut().unwrap().0 -= ASKED;
    f.settle();
    assert!(!f.is_focused());
}

#[test]
fn letterbox_drags_cancellations_and_pinches_do_not_request_a_keyboard() {
    let mut f = TextField::default();
    let vp = VideoViewport {
        y: 0.25,
        h: 0.5,
        ..Default::default()
    };
    let cfg = TouchConfig {
        mode: TouchMode::Direct,
        ..Default::default()
    };
    let mut sm = TouchStateMachine::default();
    let mut actions = Vec::new();
    let mut event = |kind, id, y| match kind {
        SDL_EVENT_FINGER_DOWN => {
            f.finger_down((0.5, y), vp, cfg.mode);
            sm.finger_down(id, 0.5, y, 0, &cfg, vp, &mut actions);
        }
        SDL_EVENT_FINGER_MOTION => sm.finger_move(id, 0.5, y, 20, &cfg, vp, &mut actions),
        _ => f.finger_up(sm.finger_up(
            id,
            0.5,
            y,
            50,
            kind == SDL_EVENT_FINGER_CANCELED,
            &cfg,
            &mut actions,
        )),
    };
    event(SDL_EVENT_FINGER_DOWN, 1, 0.3);
    event(SDL_EVENT_FINGER_MOTION, 1, 0.5);
    event(SDL_EVENT_FINGER_UP, 1, 0.3);
    event(SDL_EVENT_FINGER_DOWN, 1, 0.3);
    event(SDL_EVENT_FINGER_CANCELED, 1, 0.3);
    event(SDL_EVENT_FINGER_DOWN, 1, 0.3);
    event(SDL_EVENT_FINGER_DOWN, 2, 0.3);
    event(SDL_EVENT_FINGER_UP, 2, 0.3);
    event(SDL_EVENT_FINGER_UP, 1, 0.3);
    assert!(f.ios.tap.is_none());
    f.notice_ios(&field(1, 0, 18000), false, true, false);
    f.finger_down((0.5, 0.1), vp, TouchMode::Direct);
    f.finger_up(true);
    assert!(!f.is_focused(), "a letterbox tap is not a tap at y=0");
}

#[test]
fn trackpad_reopens_only_after_a_single_click_from_the_touch_engine() {
    let cfg = TouchConfig {
        mode: TouchMode::Trackpad,
        three_finger_tap: FingerTapAction::None,
        ..Default::default()
    };
    let vp = VideoViewport::default();
    for (count, duration, clicks) in [(1, 300, false), (3, 80, false), (1, 80, true)] {
        let mut f = TextField::default();
        f.notice_ios(&field(1, 10000, 30000), false, true, false);
        let mut sm = TouchStateMachine::default();
        let mut actions = Vec::new();
        for id in 1..=count {
            f.finger_down((0.5, 0.4), vp, cfg.mode);
            sm.finger_down(id, 0.5, 0.4, 0, &cfg, vp, &mut actions);
        }
        for id in (1..=count).rev() {
            f.finger_up(sm.finger_up(id, 0.5, 0.4, duration, false, &cfg, &mut actions));
        }
        assert_eq!(
            actions
                .iter()
                .any(|a| matches!(a, TouchAction::MouseButton { pressed: true, .. })),
            clicks
        );
        assert_eq!(f.ios.tap.is_some(), clicks);
        if let Some((at, _)) = f.ios.tap.as_mut() {
            *at -= SETTLED;
        }
        f.settle();
        assert_eq!(f.is_focused(), clicks);
    }
}

#[test]
fn legacy_duo_accepts_a_native_mouse_or_pen_click_without_a_synthetic_finger() {
    let mut f = TextField::default();
    let n = notice(NoticeKind::Raise, InputType::Text);
    for kind in [SDL_EVENT_MOUSE_BUTTON_DOWN, SDL_EVENT_MOUSE_BUTTON_UP] {
        f.relative_mouse(kind, SDL_MouseID(7), (0, 0));
    }
    f.notice_ios(&n, true, false, false);
    assert!(f.is_focused());
    f.put_away();
    let rect = SDL_FRect {
        x: 0.0,
        y: 0.0,
        w: 640.0,
        h: 480.0,
    };
    for kind in [SDL_EVENT_PEN_DOWN, SDL_EVENT_PEN_UP] {
        f.pen(kind, SDL_PenID(1), (200.0, 100.0), rect, (640, 480));
    }
    f.ios.tap.as_mut().unwrap().0 -= SETTLED;
    f.settle();
    assert!(f.is_focused());
}

#[test]
fn captured_click_accepts_a_raise_and_reopens_a_dismissed_field_but_ignores_drags() {
    let mut f = TextField::default();
    let mouse = SDL_MouseID(7);
    let click = |f: &mut TextField, start, end| {
        f.relative_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, mouse, start);
        f.relative_mouse(SDL_EVENT_MOUSE_BUTTON_UP, mouse, end);
    };
    click(&mut f, (10, 0), (10, 0));
    f.notice_ios(&field(1, 10000, 30000), false, true, false);
    assert!(f.is_focused());
    f.put_away();
    // Both the SDL filter and the main loop can deliver relative motion.
    for end in [(11, 0), (10, 1)] {
        click(&mut f, (10, 0), end);
        assert!(f.ios.tap.is_none());
    }
    click(&mut f, (11, 1), (11, 1));
    f.ios.tap.as_mut().unwrap().0 -= SETTLED;
    f.settle();
    assert!(f.is_focused());
}

#[test]
fn docked_keyboard_shifts_only_the_covered_field_and_tracks_updates() {
    let mut f = TextField::default();
    let mut n = field(1, 50000, 60000);
    f.notice_ios(&n, false, true, false);
    tap(&mut f, (0.5, 0.85));
    f.started = f.focused;
    let base = SDL_FRect {
        x: 0.0,
        y: 200.0,
        w: 1200.0,
        h: 600.0,
    };
    let mut dst = base;
    f.pan_target(200.0)
        .unwrap()
        .apply(&mut dst, 1000, 2.0, 0.0, false);
    assert!((dst.y + dst.h * n.rect.unwrap().bottom_fraction() - 584.0).abs() < 0.01);
    assert!(f.pan_target(0.0).is_none());
    n.kind = NoticeKind::Update;
    n.serial += 1;
    n.rect = field(0, 5000, 14000).rect;
    f.notice_ios(&n, false, true, false);
    dst = base;
    f.pan_target(200.0)
        .unwrap()
        .apply(&mut dst, 1000, 2.0, 0.0, false);
    assert_eq!(dst.y, base.y);
    f.pan_target(200.0)
        .unwrap()
        .apply(&mut dst, 1000, 2.0, 0.0, true);
    assert!(dst.y < base.y);
}

#[test]
fn tall_editor_prefers_the_tapped_line_and_clamps_an_untapped_editor() {
    let mut dst = SDL_FRect {
        x: 0.0,
        y: 100.0,
        w: 800.0,
        h: 1000.0,
    };
    let mut pan = KeyboardPan {
        height: 400.0,
        rect: field(1, 0, 65535).rect,
        caret: None,
    };
    pan.apply(&mut dst, 1000, 1.0, 40.0, false);
    assert_eq!(dst.y, 40.0);
    pan.caret = Some(0.8);
    pan.apply(&mut dst, 1000, 1.0, 40.0, false);
    assert_eq!(dst.y + dst.h * 0.8, 592.0);
}

#[test]
fn rotated_zoomed_picture_maps_the_same_point_for_direct_and_native_touch() {
    let mut m = MobileRuntime::new();
    let cfg = TouchConfig {
        mode: TouchMode::Direct,
        ..Default::default()
    };
    let mut actions = Vec::new();
    let plain = VideoViewport::default();
    m.touch_sm
        .finger_down(1, 0.45, 0.5, 100, &cfg, plain, &mut actions);
    m.touch_sm
        .finger_down(2, 0.55, 0.5, 105, &cfg, plain, &mut actions);
    m.touch_sm
        .finger_move(1, 0.35, 0.5, 130, &cfg, plain, &mut actions);
    m.touch_sm.reset_contacts(&mut actions);
    (m.zoom_scale, m.pan_x, m.pan_y) = m.touch_sm.zoom_state();
    assert!(m.zoom_scale > 1.5);
    let settings = Settings {
        flip_screen: true,
        ..Default::default()
    };
    m.keyboard_pan = Some(KeyboardPan {
        height: 200.0,
        rect: field(1, 18000, 23000).rect,
        caret: None,
    });
    let area = (1200, 1000);
    let dst = m.video_rect((1920, 1080), area, 2.0, SafeInsets::default(), &settings);
    let vp = m.video_viewport(Some((dst, area)), (600.0, 500.0));
    let point = m.flipped_touch(vp, vp.x + vp.w * 0.6, vp.y + vp.h * 0.7);
    let native = vp.to_video_norm(point.0, point.1);
    assert!((native.0 - 0.4).abs() < 0.0001 && (native.1 - 0.3).abs() < 0.0001);
    actions.clear();
    m.touch_sm
        .finger_down(3, point.0, point.1, 200, &cfg, vp, &mut actions);
    m.map_direct_touch(&cfg, vp, point, &mut actions);
    assert_eq!(
        actions[0],
        TouchAction::AbsoluteMouse {
            nx: native.0,
            ny: native.1
        }
    );
}

#[test]
fn manual_reopen_keeps_password_properties_until_the_host_lowers() {
    let mut f = TextField::default();
    let mut n = field(1, 12000, 24000);
    n.input_type = InputType::Password;
    n.sensitive = true;
    f.notice_ios(&n, false, true, false);
    tap(&mut f, (0.5, 0.3));
    f.put_away();
    f.focus_manual();
    assert_eq!(f.focused, Some(props(&n)));
    assert!(secure(f.focused.unwrap()));
    n.kind = NoticeKind::Lower;
    n.serial += 1;
    f.notice_ios(&n, false, true, false);
    f.focus_manual();
    assert!(!secure(f.focused.unwrap()));
}

#[test]
fn ipad_hide_stops_owned_input_but_keeps_the_same_field_available() {
    let mut f = TextField::default();
    let mut n = field(1, 12000, 24000);
    f.notice_ios(&n, false, true, false);
    tap(&mut f, (0.5, 0.3));
    f.started = f.focused;
    f.sync_ios(true, true, false, false);
    assert!(f.is_focused() && f.pan_target(0.0).is_none(), "floating");
    f.sync_ios(true, false, false, false);
    assert!(
        f.active() && f.wanted(false, true).is_none(),
        "apply must stop SDL"
    );
    f.started = None;
    n.serial += 1;
    n.kind = NoticeKind::Update;
    f.notice_ios(&n, false, true, false);
    assert!(!f.is_focused());
    tap(&mut f, (0.5, 0.3));
    assert!(f.is_focused());

    n.serial += 1;
    n.input_type = InputType::Password;
    f.notice_ios(&n, true, true, false);
    f.closing = Some(Closing::new(Instant::now()));
    f.sync_ios(false, false, false, false);
    assert!(f.closing.is_some() && secure(f.focused.unwrap()));
}

#[test]
fn a_keyboard_reported_hidden_stays_while_its_field_is_edited() {
    let mut f = TextField::default();
    f.notice_ios(&field(1, 12000, 24000), false, true, false);
    tap(&mut f, (0.5, 0.3));
    f.started = f.focused;
    // The didHide of the keyboard before this one, or of one taken off its dock.
    f.sync_ios(true, false, true, false);
    assert!(f.is_focused() && f.active());
    // The iPad's hide key ends the editing.
    f.sync_ios(true, false, false, false);
    assert!(!f.is_focused());
}

#[test]
fn settling_without_a_field_leaves_the_full_window_for_a_first_raise() {
    for age in [400, 500] {
        let mut f = TextField::default();
        tap(&mut f, (0.5, 0.3));
        f.ios.tap.as_mut().unwrap().0 -= Duration::from_millis(age);
        f.settle();
        f.notice_ios(&field(1, 12000, 24000), false, true, false);
        assert_eq!(f.is_focused(), age == 400);
    }
}

#[test]
fn pencil_and_absolute_clicks_use_the_panned_picture_and_reject_drags() {
    let rect = SDL_FRect {
        x: 100.0,
        y: -300.0,
        w: 1000.0,
        h: 1000.0,
    };
    let map = PointerMap {
        rect: (rect.x, rect.y, rect.w, rect.h),
        window: (600.0, 500.0),
        density: 2.0,
        picture: (1000, 1000),
        flipped: false,
    };
    let mut f = TextField::default();
    let pen = SDL_PenID(1);
    let mouse = SDL_MouseID(1);
    f.pen(SDL_EVENT_PEN_DOWN, pen, (600.0, 500.0), rect, (1200, 1000));
    f.pen(SDL_EVENT_PEN_UP, pen, (600.0, 500.0), rect, (1200, 1000));
    f.notice_ios(&field(1, 48000, 56000), false, true, false);
    assert!(f.is_focused());
    f.put_away();
    f.pen(SDL_EVENT_PEN_DOWN, pen, (600.0, 500.0), rect, (1200, 1000));
    f.pen(
        SDL_EVENT_PEN_MOTION,
        pen,
        (600.0, 650.0),
        rect,
        (1200, 1000),
    );
    f.pen(SDL_EVENT_PEN_UP, pen, (600.0, 500.0), rect, (1200, 1000));
    assert!(!f.is_focused());
    f.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, mouse, 300.0, 250.0, &map);
    f.mouse(SDL_EVENT_MOUSE_MOTION, mouse, 300.0, 180.0, &map);
    f.mouse(SDL_EVENT_MOUSE_BUTTON_UP, mouse, 300.0, 250.0, &map);
    assert!(!f.is_focused());
    for kind in [SDL_EVENT_MOUSE_BUTTON_DOWN, SDL_EVENT_MOUSE_BUTTON_UP] {
        f.mouse(kind, mouse, 300.0, 250.0, &map);
    }
    assert!(f.is_focused());
    assert_eq!(map.reference(300.0, 250.0), (500, 800, 1000, 1000));
    assert_eq!(
        map.window_point(map.local(300.0, 250.0).unwrap()),
        (300.0, 250.0)
    );
}

/// An older PC says nothing of where the field is, so its field opens the keyboard by itself, but
/// not over a game, nor late.
#[test]
fn a_field_of_an_older_pc_opens_no_keyboard_while_a_controller_plays() {
    let mut f = TextField::default();
    let mut n = notice(NoticeKind::Raise, InputType::Text);
    f.notice_ios(&n, false, false, true);
    n.kind = NoticeKind::Update;
    n.serial += 1;
    f.notice_ios(&n, false, false, false);
    assert!(!f.is_focused(), "the same field after the game");

    let mut f = TextField::default();
    n.kind = NoticeKind::Raise;
    f.notice_ios(&n, false, false, false);
    assert!(f.is_focused());
}
