//! Tests for the mouse mode's pure parts: the cursor request, the window and PC mapping both ways
//! (letterboxed, on a 2x display), what a stick may move, a lock taken before the PC's first state,
//! the carried lock, the motion queued at the switch to relative input and the Mouse line.

use super::*;
use nightjar_policy::cursor_mode::echo_tolerance;

fn ask() -> CursorAsk {
    CursorAsk {
        captured: true,
        absolute: false,
        setting: true,
        host_shapes: true,
        host_position: true,
        sdl_cursor_shows: true,
        overlay_only: false,
        kms_engaged: false,
        automatic: false,
    }
}

#[test]
fn the_host_keeps_its_cursor_when_sdl_cannot_show_one() {
    let desktop = CursorAsk {
        absolute: true,
        ..ask()
    };
    assert_eq!(
        cursor_mode_asked(desktop),
        CursorMode::OsCursor,
        "Local cursor in Desktop pointer mode"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            sdl_cursor_shows: false,
            ..desktop
        }),
        CursorMode::Off,
        "straight to the display on the GPU renderer"
    );
    assert_eq!(
        cursor_mode_asked(ask()),
        CursorMode::OverlaySprite,
        "Captured mouse mode with 0x5542 position sync"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            kms_engaged: true,
            ..ask()
        }),
        CursorMode::Off,
        "KMS direct scanout bypasses draw_overlay so host must keep cursor in video"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            host_position: false,
            ..ask()
        }),
        CursorMode::Off,
        "Captured mouse mode on older host without 0x5542"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            setting: false,
            ..desktop
        }),
        CursorMode::Off,
        "Local cursor off"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            host_shapes: false,
            ..desktop
        }),
        CursorMode::Off,
        "a host without cursor shapes"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            captured: false,
            ..desktop
        }),
        CursorMode::Off,
        "input not captured"
    );
}

/// Automatic mode asks once for both of its modes, whichever input it has; where it cannot run,
/// the request is the one its fallback (Captured, or a Desktop pointer toggled by hand) makes.
#[test]
fn automatic_mode_asks_for_its_state_in_both_modes_while_it_can_run() {
    let automatic = CursorAsk {
        automatic: true,
        ..ask()
    };
    assert_eq!(cursor_mode_asked(automatic), CursorMode::Automatic);
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            absolute: true,
            ..automatic
        }),
        CursorMode::Automatic,
        "absolute input asks the same"
    );
    assert_eq!(automatic_blocked(automatic), None);
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            captured: false,
            ..automatic
        }),
        CursorMode::Off,
        "released: the PC draws its cursor"
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            setting: false,
            ..automatic
        }),
        CursorMode::Off
    );
    assert_eq!(
        automatic_blocked(CursorAsk {
            setting: false,
            ..automatic
        }),
        Some(Blocked::LocalCursorOff)
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            kms_engaged: true,
            ..automatic
        }),
        CursorMode::Off,
        "as Captured straight to the display"
    );
    assert_eq!(
        automatic_blocked(CursorAsk {
            kms_engaged: true,
            ..automatic
        }),
        Some(Blocked::DirectScanout)
    );
    assert_eq!(
        automatic_blocked(CursorAsk {
            sdl_cursor_shows: false,
            ..automatic
        }),
        Some(Blocked::DirectScanout)
    );
    assert_eq!(
        cursor_mode_asked(CursorAsk {
            host_position: false,
            ..automatic
        }),
        CursorMode::Off
    );
    assert_eq!(
        automatic_blocked(CursorAsk {
            host_position: false,
            ..automatic
        }),
        Some(Blocked::Pc)
    );
    assert_eq!(
        automatic_blocked(ask()),
        Some(Blocked::Pc),
        "no state from this PC"
    );
}

/// A 1920x1080 picture pillarboxed in a 2560x1080 window at 1 render pixel per unit: 320 units
/// of bars each side.
fn pillarboxed() -> PointerMap {
    PointerMap {
        flipped: false,
        rect: (320.0, 0.0, 1920.0, 1080.0),
        density: 1.0,
        window: (2560.0, 1080.0),
        picture: (1920, 1080),
    }
}

/// The same picture letterboxed on a 2x display: 1920x1200 window units, 3840x2400 render pixels.
fn letterboxed_hidpi() -> PointerMap {
    PointerMap {
        flipped: false,
        rect: (0.0, 120.0, 3840.0, 2160.0),
        density: 2.0,
        window: (1920.0, 1200.0),
        picture: (1920, 1080),
    }
}

#[test]
fn the_sent_position_is_normalized_as_the_pc_normalizes_its_own() {
    assert_eq!(sent_norm((0, 0, 1920, 1080)), (0, 0));
    assert_eq!(sent_norm((1919, 1079, 1920, 1080)), (65535, 65535));
    assert_eq!(
        sent_norm((960, 540, 1920, 1080)),
        (
            CursorPosition::normalize(960, 1920),
            CursorPosition::normalize(540, 1080)
        )
    );
    assert_eq!(sent_norm((5, 5, 0, 0)), (0, 0), "no reference size");
    // What absolute_position sends, then what the PC would report for that pixel.
    let map = pillarboxed();
    assert_eq!(map.reference(320.0, 0.0), (0, 0, 1920, 1080));
    assert_eq!(
        map.reference(100.0, 2000.0),
        (0, 1079, 1920, 1080),
        "clamped into the picture"
    );
    assert_eq!(map.reference(1280.0, 540.0), (960, 540, 1920, 1080));
    assert_eq!(sent_norm(map.reference(2239.0, 1079.0)), (65535, 65535));
}

#[test]
fn the_local_pointer_counts_only_over_the_picture() {
    let map = pillarboxed();
    assert_eq!(map.local(100.0, 500.0), None, "over the left bar");
    assert_eq!(map.local(2300.0, 500.0), None, "over the right bar");
    assert_eq!(map.local(320.0, 0.0), Some((0, 0)));
    assert_eq!(map.local(2239.0, 1079.0), Some((65535, 65535)));
    assert_eq!(map.local(2240.0, 500.0), None, "just past the picture");
    let hidpi = letterboxed_hidpi();
    assert_eq!(hidpi.local(960.0, 30.0), None, "over the top bar");
    assert_eq!(
        hidpi.local(0.0, 60.0),
        Some((0, 0)),
        "window units are half the render pixels"
    );
    assert_eq!(hidpi.local(960.0, 1250.0), None, "past the window");
    // Fill crops the picture: the part past the window is not under the pointer.
    let filled = PointerMap {
        flipped: false,
        rect: (-240.0, 0.0, 2400.0, 1350.0),
        density: 1.0,
        window: (1920.0, 1080.0),
        picture: (1920, 1080),
    };
    assert!(filled.local(0.0, 1079.0).is_some());
    assert_eq!(filled.local(-1.0, 10.0), None);
}

/// A warp to the PC's position puts the pointer where the next absolute position sends that
/// position back, within the echo tolerance, letterboxed or not, on a 2x display too.
#[test]
fn a_warp_lands_where_the_pc_reported_its_cursor() {
    for map in [pillarboxed(), letterboxed_hidpi()] {
        let tolerance = echo_tolerance(map.picture, map.stream_pixels_per_unit());
        for norm in [
            (0, 0),
            (65535, 65535),
            (32768, 16384),
            (12345, 54321),
            (1, 65534),
        ] {
            let (x, y) = map.window_point(norm);
            assert_eq!(
                (x.fract(), y.fract()),
                (0.0, 0.0),
                "whole window units: {x} {y}"
            );
            let back = map.local(x, y).expect("over the picture");
            assert!(
                back.0.abs_diff(norm.0) <= tolerance.0 && back.1.abs_diff(norm.1) <= tolerance.1,
                "{norm:?} -> ({x}, {y}) -> {back:?} within {tolerance:?} in {map:?}"
            );
        }
    }
    let map = pillarboxed();
    assert_eq!(map.window_point((0, 0)), (320.0, 0.0));
    assert_eq!(map.window_point((65535, 65535)), (2239.0, 1079.0));
    let hidpi = letterboxed_hidpi();
    assert_eq!(hidpi.window_point((0, 0)), (0.0, 60.0));
    assert_eq!(hidpi.window_point((65535, 65535)), (1919.0, 1139.0));
    assert_eq!(
        hidpi.stream_pixels_per_unit(),
        1.0,
        "1920 stream pixels over 1920 window units"
    );
    assert_eq!(pillarboxed().stream_pixels_per_unit(), 1.0);
}

#[test]
fn a_clip_maps_to_a_window_rect_inside_the_picture() {
    let map = pillarboxed();
    // The middle half of the picture: stream pixels 480..=1439 by 270..=809.
    let norm = |px: i32, extent: u32| CursorPosition::normalize(px, extent);
    let clip = [
        norm(480, 1920),
        norm(270, 1080),
        norm(1439, 1920),
        norm(809, 1080),
    ];
    assert_eq!(map.confinement(clip), (800, 270, 960, 540));
    assert_eq!(
        map.confinement([0, 0, 65535, 65535]),
        (320, 0, 1920, 1080),
        "the whole picture, never its bars"
    );
    assert_eq!(
        map.confinement([32768, 32768, 32768, 32768]).2,
        1,
        "a point is one unit wide"
    );
    let hidpi = letterboxed_hidpi();
    assert_eq!(hidpi.confinement([0, 0, 65535, 65535]), (0, 60, 1920, 1080));
}

#[test]
fn a_stick_puts_the_pointer_on_every_pixel_of_the_display() {
    let map = letterboxed_hidpi();
    let step = |norm| map.stick_point((norm, 32768)).0;
    let points: std::collections::BTreeSet<_> =
        (0..=65535).map(|norm| (step(norm) * 2.0) as i32).collect();
    assert_eq!(points.len(), 3840, "every pixel at 200 %");
    assert_eq!(map.stick_point((0, 0)), (0.0, 60.0));
    assert_eq!(map.stick_point((65535, 65535)), (1919.5, 1139.5));
    assert_eq!(map.nearest(5.0, 10.0).1, 0, "from the bar into the picture");
}

#[test]
fn a_reconnect_of_the_same_game_keeps_the_lock_and_nothing_else_does() {
    let auto = AutoMouse::new((1920, 1080), Some(Mode::Relative));
    assert_eq!(auto.policy.locked(), Some(Mode::Relative));
    carry_lock(7, 3, Some(Mode::Absolute));
    assert_eq!(
        take_carried_lock(7, 3, false),
        None,
        "a new stream, not a reconnect"
    );
    assert_eq!(
        take_carried_lock(7, 3, true),
        None,
        "taken by the start before"
    );
    carry_lock(7, 3, Some(Mode::Absolute));
    assert_eq!(take_carried_lock(8, 3, true), None, "another PC");
    carry_lock(7, 3, Some(Mode::Absolute));
    assert_eq!(take_carried_lock(7, 3, true), Some(Mode::Absolute));
    carry_lock(7, 3, None);
    assert_eq!(take_carried_lock(7, 3, true), None);
}

#[test]
fn states_wait_for_the_pass_in_order_and_bounded() {
    let mut auto = AutoMouse::new((1920, 1080), None);
    for seq in 0..(PENDING_STATES as u32 + 5) {
        auto.heard(CursorState {
            visible: true,
            composited: false,
            x_norm: 1,
            y_norm: 2,
            clip: None,
            seq,
        });
    }
    assert_eq!(auto.pending.len(), PENDING_STATES);
    assert_eq!(
        auto.pending.first().map(|s| s.seq),
        Some(5),
        "the oldest go first"
    );
    let state = CursorState {
        visible: true,
        composited: true,
        x_norm: 9,
        y_norm: 8,
        clip: Some([1, 2, 3, 4]),
        seq: 1,
    };
    assert_eq!(
        host_state(&state),
        HostState {
            visible: true,
            composited: true,
            x_norm: 9,
            y_norm: 8,
            clip: Some([1, 2, 3, 4])
        }
    );
}

/// Statistics is short: that the mode follows the PC's cursor is the usual, a lock or a mode that
/// cannot switch is worth a line.
#[test]
fn statistics_names_the_mouse_mode_only_when_it_is_news() {
    let decision = |mode, source| Decision {
        mode,
        source,
        next_update_ms: None,
    };
    assert!(!MouseLine::Automatic(Decision::FALLBACK).notable());
    for mode in [Mode::Absolute, Mode::Relative] {
        assert!(!MouseLine::Automatic(decision(mode, Source::Automatic)).notable());
        assert!(MouseLine::Automatic(decision(mode, Source::Locked)).notable());
    }
    for why in [Blocked::Pc, Blocked::LocalCursorOff, Blocked::DirectScanout] {
        for absolute in [true, false] {
            assert!(MouseLine::Plain { absolute, why }.notable());
        }
    }
}

#[test]
fn the_mouse_line_names_the_mode_and_why() {
    let decision = |mode, source| Decision {
        mode,
        source,
        next_update_ms: None,
    };
    assert_eq!(
        mouse_line(Wording::English, MouseLine::Automatic(Decision::FALLBACK)),
        "captured (waiting for the PC)"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(decision(Mode::Absolute, Source::Automatic))
        ),
        "automatic, desktop pointer"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(decision(Mode::Relative, Source::Automatic))
        ),
        "automatic, captured"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(decision(Mode::Absolute, Source::Locked))
        ),
        "desktop pointer (locked)"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(decision(Mode::Relative, Source::Locked))
        ),
        "captured (locked)"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Plain {
                absolute: false,
                why: Blocked::Pc
            }
        ),
        "captured (this PC can't switch it)"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Plain {
                absolute: false,
                why: Blocked::LocalCursorOff
            }
        ),
        "captured (Local cursor is off)"
    );
    // Locked with the hotkey before the PC's first state: the lock, not the wait.
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(effective(Decision::FALLBACK, Some(Mode::Absolute), None))
        ),
        "desktop pointer (locked)"
    );
    assert_eq!(
        mouse_line(
            Wording::English,
            MouseLine::Automatic(effective(Decision::FALLBACK, Some(Mode::Relative), None))
        ),
        "captured (locked)"
    );
}

/// The mouse mode hotkey before the PC's first state locks the other mode: input takes it at
/// once, and the policy keeps it as a lock, so automatic mode engages locked when the state
/// comes and the lock hotkey then unlocks it as usual.
#[test]
fn a_lock_before_the_first_state_holds_now_and_once_the_state_comes() {
    let locked = |mode| Decision {
        mode,
        source: Source::Locked,
        next_update_ms: None,
    };
    assert_eq!(
        effective(Decision::FALLBACK, None, None),
        Decision::FALLBACK,
        "Captured, waiting"
    );
    assert_eq!(
        effective(Decision::FALLBACK, Some(Mode::Absolute), None),
        locked(Mode::Absolute)
    );
    assert_eq!(
        effective(Decision::FALLBACK, Some(Mode::Relative), None),
        locked(Mode::Relative)
    );
    let running = Decision {
        mode: Mode::Relative,
        source: Source::Automatic,
        next_update_ms: Some(5),
    };
    assert_eq!(
        effective(running, None, None),
        running,
        "a running decision stays as it is"
    );

    // The desktop's M before any state: the other of the input now (Captured), as a lock.
    let mut auto = AutoMouse::new((1920, 1080), None);
    assert_eq!(
        auto.policy.flip_and_lock(0),
        None,
        "the policy has no mode to flip yet"
    );
    auto.policy.restore_lock(Some(Mode::Absolute));
    assert_eq!(auto.policy.decision(), Decision::FALLBACK);
    assert_eq!(
        effective(auto.policy.decision(), auto.policy.locked(), auto.resume),
        locked(Mode::Absolute)
    );
    // The PC's first state says its cursor is hidden: the lock holds, automatic mode engaged.
    let hidden = HostState {
        visible: false,
        composited: false,
        x_norm: 100,
        y_norm: 100,
        clip: None,
    };
    auto.policy.on_state(10, hidden, None, (200, 200));
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    assert_eq!(auto.policy.decision().source, Source::Locked);
    // The lock hotkey returns to automatic: a hidden cursor wants relative input on the next
    // motion, as ever.
    let unlocked = auto.policy.toggle_lock(20).expect("automatic mode runs");
    assert_eq!(
        (unlocked.mode, unlocked.source),
        (Mode::Absolute, Source::Automatic)
    );
    assert!(auto.policy.awaiting_relative(20));
    // Input released keeps the lock for the capture after it.
    auto.policy.restore_lock(Some(Mode::Relative));
    auto.policy.set_unavailable(30);
    assert_eq!(
        effective(auto.policy.decision(), auto.policy.locked(), auto.resume),
        locked(Mode::Relative)
    );
}

/// Clicking another window and then the stream again: releasing the mouse in desktop pointer
/// keeps desktop pointer, so taking it back neither starts relative input nor warps the pointer to
/// where the PC's cursor was left. The pointer's position goes to the PC first, and the PC's first
/// state, still at the old place, is not followed.
#[test]
fn a_released_desktop_pointer_comes_back_where_the_pointer_is() {
    assert_eq!(resume_mode(true, Mode::Absolute), Some(Mode::Absolute));
    assert_eq!(
        resume_mode(true, Mode::Relative),
        Some(Mode::Relative),
        "a game's capture comes back as capture"
    );
    assert_eq!(
        resume_mode(true, Mode::Fallback),
        None,
        "nothing chosen yet: Captured"
    );
    assert_eq!(
        resume_mode(false, Mode::Absolute),
        None,
        "the picture's path blocks it: Captured"
    );

    let state = |x_norm, y_norm| HostState {
        visible: true,
        composited: false,
        x_norm,
        y_norm,
        clip: None,
    };
    let tolerance = (200, 200);
    let mut auto = AutoMouse::new((1920, 1080), None);
    auto.policy
        .on_state(0, state(32768, 32768), None, tolerance);
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    // Focus goes to another window: the request goes off.
    let last = auto.policy.decision().mode;
    auto.policy.set_unavailable(10);
    auto.resume = resume_mode(true, last);
    let waiting = effective(auto.policy.decision(), auto.policy.locked(), auto.resume);
    assert_eq!(
        (waiting.mode, waiting.source),
        (Mode::Absolute, Source::Automatic),
        "desktop pointer while it waits for the PC"
    );
    assert_eq!(
        mouse_line(Wording::English, MouseLine::Automatic(waiting)),
        "automatic, desktop pointer"
    );
    // A click on the stream elsewhere: the pointer's position goes to the PC first.
    auto.policy.note_sent(10000, 50000);
    let pointer = Some((10000, 50000));
    assert_eq!(
        auto.policy
            .on_state(20, state(65535, 32768), pointer, tolerance),
        None,
        "where the PC's cursor was left is not followed"
    );
    assert_eq!(
        effective(auto.policy.decision(), auto.policy.locked(), auto.resume).mode,
        Mode::Absolute,
        "still desktop pointer: no switch, so no warp"
    );
    assert_eq!(
        auto.policy
            .on_state(30, state(10000, 50000), pointer, tolerance),
        None,
        "the PC's cursor came to the pointer"
    );
}

/// Motion queued at the switch to relative input, split at the clicks and wheel turns between
/// it: what is ahead of the first goes with the switch, and the rest once the click it followed
/// has gone, so no motion overtakes a click.
#[test]
fn queued_motion_never_overtakes_a_queued_click() {
    let split = split_queued_motion([
        Queued::Motion(1.0, 2.0),
        Queued::Other,
        Queued::Motion(3.0, 4.0),
        Queued::Click(100),
        Queued::Motion(5.0, 0.0),
        Queued::Click(110),
        Queued::Click(120),
        Queued::Motion(0.5, 0.5),
        Queued::Motion(0.5, 0.5),
    ]);
    assert_eq!(
        split,
        QueuedMotion {
            first: (4.0, 6.0),
            after_clicks: vec![(100, (5.0, 0.0)), (120, (1.0, 1.0))],
        },
        "a click with no motion behind it holds nothing"
    );
    assert_eq!(
        split_queued_motion(std::iter::empty()),
        QueuedMotion::default()
    );

    let mut auto = AutoMouse::new((1920, 1080), None);
    auto.after_clicks = split.after_clicks.into();
    assert_eq!(
        auto.motion_after_click(90),
        None,
        "a click from before the switch"
    );
    assert_eq!(auto.motion_after_click(100), Some((5.0, 0.0)));
    assert_eq!(auto.motion_after_click(110), None);
    // A click the stream never handled still lets its motion go with the next one.
    assert_eq!(auto.motion_after_click(130), Some((1.0, 1.0)));
    assert!(auto.after_clicks.is_empty());
}

/// Focus-loss, minimize, hide, and close events stop queued-motion recovery so movement generated
/// after focus left the stream never leaks to the host before focus-loss releases input.
#[test]
fn queued_motion_recovery_stops_at_focus_loss_barriers() {
    use sdl3_sys::everything::*;

    let motion_event = |xrel: f32, yrel: f32| {
        let mut e = SDL_Event::default();
        e.r#type = SDL_EVENT_MOUSE_MOTION.0;
        e.motion.xrel = xrel;
        e.motion.yrel = yrel;
        e
    };
    let click_event = |ts: u64| {
        let mut e = SDL_Event::default();
        e.r#type = SDL_EVENT_MOUSE_BUTTON_DOWN.0;
        e.common.timestamp = ts;
        e
    };
    let kind_event = |kind: SDL_EventType| {
        let mut e = SDL_Event::default();
        e.r#type = kind.0;
        e
    };

    for barrier_kind in [
        SDL_EVENT_WINDOW_FOCUS_LOST,
        SDL_EVENT_WINDOW_MINIMIZED,
        SDL_EVENT_WINDOW_HIDDEN,
        SDL_EVENT_WINDOW_CLOSE_REQUESTED,
        SDL_EVENT_QUIT,
    ] {
        let events = [
            motion_event(2.0, -3.0),
            click_event(50),
            motion_event(4.0, 5.0),
            kind_event(barrier_kind),
            motion_event(100.0, 200.0),
            click_event(60),
            motion_event(300.0, 400.0),
        ];
        let mut motions_counted = 0usize;
        let split = split_queued_motion(events.iter().map(|event| {
            let (kind, is_motion) =
                super::super::automatic_mouse::classify_queued_event(event, false);
            if is_motion {
                motions_counted += 1;
            }
            kind
        }));
        assert_eq!(
            split,
            QueuedMotion {
                first: (2.0, -3.0),
                after_clicks: vec![(50, (4.0, 5.0))],
            },
            "barrier {:#x} must stop queued-motion recovery",
            barrier_kind.0
        );
        assert_eq!(
            motions_counted, 2,
            "barrier {:#x} must stop counting SDL motions at the barrier",
            barrier_kind.0
        );
    }

    // Immediate barrier before any motion recovers nothing.
    assert_eq!(
        split_queued_motion([Queued::Barrier, Queued::Motion(10.0, 20.0)]),
        QueuedMotion::default()
    );
}

/// Releasing an older left-button press while the direct-input filter has already pressed right
/// during present must keep `buttons_held` true so Automatic mode does not warp mid-drag.
#[test]
fn filter_held_button_prevents_mid_drag_return_to_absolute_on_queued_release() {
    use std::collections::HashSet;

    let mut auto = AutoMouse::new((1920, 1080), None);
    let visible = HostState {
        visible: true,
        composited: false,
        x_norm: 32768,
        y_norm: 32768,
        clip: None,
    };
    let hidden = HostState {
        visible: false,
        ..visible
    };
    // Enter Relative mode during a left-button drag.
    auto.policy.on_state(0, visible, None, (200, 200));
    auto.policy.on_state(10, hidden, None, (200, 200));
    assert!(auto.policy.on_local_motion(20));
    assert_eq!(auto.policy.decision().mode, Mode::Relative);

    let mut mouse_down: HashSet<u8> = HashSet::from([1]); // Left pressed on main loop.
    // During present, filter sent Left-Up then Right-Down: filter holds Right (button 3).
    let mut filter_buttons: HashSet<u8> = HashSet::from([3]);

    // 1. follow_mouse reconciles before dispatching queued SDL events: Right is held.
    let held = buttons_held(!mouse_down.is_empty(), !filter_buttons.is_empty());
    assert!(held);
    auto.policy.set_buttons_held(30, held);
    // Host reports visible/free cursor: held button keeps Relative mode.
    auto.policy.on_state(30, visible, None, (200, 200));
    assert_eq!(auto.policy.decision().mode, Mode::Relative);

    // 2. Main loop dispatches queued Left-Up (SENT), emptying `mouse_down`, while Right is still
    //    filter-held: `mouse_buttons_changed` must still see `buttons_held == true`.
    super::super::input::reconcile_sent_press(
        &mut mouse_down,
        1,
        false,
        filter_buttons.contains(&1),
    );
    assert!(mouse_down.is_empty());
    let held_after_left_up = buttons_held(!mouse_down.is_empty(), !filter_buttons.is_empty());
    assert!(
        held_after_left_up,
        "filter-held right button keeps drag active"
    );
    assert_eq!(
        auto.policy.set_buttons_held(35, held_after_left_up).mode,
        Mode::Relative,
        "must not warp to Absolute mid right-button drag"
    );

    // 3. Main loop dispatches queued Right-Down, then filter + main loop process Right-Up.
    super::super::input::reconcile_sent_press(
        &mut mouse_down,
        3,
        true,
        filter_buttons.contains(&3),
    );
    filter_buttons.remove(&3);
    super::super::input::reconcile_sent_press(
        &mut mouse_down,
        3,
        false,
        filter_buttons.contains(&3),
    );
    assert!(mouse_down.is_empty() && filter_buttons.is_empty());
    let held_after_right_up = buttons_held(!mouse_down.is_empty(), !filter_buttons.is_empty());
    assert!(!held_after_right_up);
    assert_eq!(
        auto.policy.set_buttons_held(40, held_after_right_up).mode,
        Mode::Absolute,
        "returns to Absolute once all buttons are up"
    );
}

/// Automatic mode asks for `CursorMode::Automatic` identically across Desktop Pointer (`absolute:
/// true`) and Captured (`absolute: false`), so mode transitions never resend `0x5540` or thrash
/// the host's dynamic `CursorPolicy`.
#[test]
fn automatic_mode_cursor_request_is_invariant_across_absolute_and_relative_transitions() {
    let desktop = CursorAsk {
        captured: true,
        absolute: true,
        setting: true,
        host_shapes: true,
        host_position: true,
        sdl_cursor_shows: true,
        overlay_only: false,
        kms_engaged: false,
        automatic: true,
    };
    let captured = CursorAsk {
        absolute: false,
        ..desktop
    };
    assert_eq!(cursor_mode_asked(desktop), CursorMode::Automatic);
    assert_eq!(cursor_mode_asked(captured), CursorMode::Automatic);
}

/// A menu's pointer is this device's, so a PC cursor back in the video would be a second one: the
/// PC goes on leaving it out until the menu closes, in every mouse mode it left it out in.
#[test]
fn the_pc_keeps_its_cursor_out_of_the_video_while_a_menu_has_the_mouse() {
    for (automatic, absolute) in [(true, true), (true, false), (false, true), (false, false)] {
        let menu = CursorAsk {
            captured: false,
            automatic,
            absolute,
            ..ask()
        };
        assert_eq!(cursor_mode_asked(menu), CursorMode::Off, "off on this side");
        assert!(keeps_cursor_out(menu, true, true));
        assert!(
            !keeps_cursor_out(menu, true, false),
            "input released without a menu shows the PC's own cursor"
        );
        assert!(
            !keeps_cursor_out(menu, false, true),
            "a cursor that is in the video stays there"
        );
        for shown in [
            CursorAsk {
                captured: true,
                ..menu
            },
            CursorAsk {
                setting: false,
                ..menu
            },
            CursorAsk {
                sdl_cursor_shows: false,
                ..menu
            },
            CursorAsk {
                overlay_only: true,
                ..menu
            },
        ] {
            assert!(!keeps_cursor_out(shown, true, true), "{shown:?}");
        }
    }
}

/// Apple TV: UIKit shows no pointer, so the sprite is the cursor in absolute input too, and
/// automatic mode is still negotiated.
#[test]
fn a_system_without_a_pointer_draws_the_sprite_in_both_modes() {
    for absolute in [false, true] {
        let manual = CursorAsk {
            absolute,
            overlay_only: true,
            ..ask()
        };
        assert_eq!(cursor_mode_asked(manual), CursorMode::OverlaySprite);
        for off in [
            CursorAsk {
                host_position: false,
                ..manual
            },
            CursorAsk {
                kms_engaged: true,
                ..manual
            },
            CursorAsk {
                setting: false,
                ..manual
            },
            CursorAsk {
                captured: false,
                ..manual
            },
        ] {
            assert_eq!(cursor_mode_asked(off), CursorMode::Off, "{off:?}");
        }
        assert_eq!(
            cursor_mode_asked(CursorAsk {
                automatic: true,
                ..manual
            }),
            CursorMode::Automatic
        );
    }
}

#[test]
fn pointer_region_lock_confines_to_video_rect_and_releases_when_inactive() {
    let map = pillarboxed();
    let hidpi = letterboxed_hidpi();
    // Disabled and no automatic host clip -> unconfined.
    assert_eq!(map.effective_confinement(true, None, false), None);
    // Explicit pointer region lock active in absolute mode -> confined to exact video rect (excluding bars).
    assert_eq!(
        map.effective_confinement(true, None, true),
        Some((320, 0, 1920, 1080))
    );
    assert_eq!(
        hidpi.effective_confinement(true, None, true),
        Some((0, 60, 1920, 1080))
    );
    // Unfocused, Control Center open, input released, or relative mode -> immediately unconfined.
    assert_eq!(map.effective_confinement(false, None, true), None);
    // Host-requested automatic clip takes precedence over full-video region lock when active.
    let norm = |px: i32, extent: u32| CursorPosition::normalize(px, extent);
    let sub_clip = [
        norm(480, 1920),
        norm(270, 1080),
        norm(1439, 1920),
        norm(809, 1080),
    ];
    assert_eq!(
        map.effective_confinement(true, Some(sub_clip), true),
        Some((800, 270, 960, 540))
    );
    assert_eq!(map.effective_confinement(false, Some(sub_clip), true), None);
}

#[test]
fn flipped_pointer_inverts_both_warps_and_clips_inside_the_picture() {
    let map = PointerMap {
        flipped: true,
        ..pillarboxed()
    };
    assert_eq!(map.local(320.0, 0.0), Some((65535, 65535)));
    assert_eq!(map.window_point((65535, 65535)), (320.0, 0.0));
    assert_eq!(map.confinement([0, 0, 65535, 65535]), (320, 0, 1920, 1080));
}

const PRESS: CameraPress = CameraPress {
    window: 7,
    origin: (70.5, 96.0),
};
const FREE: HostState = HostState {
    visible: true,
    composited: false,
    x_norm: 4096,
    y_norm: 9000,
    clip: None,
};

fn right_pressed() -> AutoMouse {
    let mut auto = AutoMouse::new((1920, 1080), None);
    auto.policy.on_state(0, FREE, None, (1, 1));
    auto.press_right(PRESS);
    auto.policy.set_buttons_held(1, true);
    auto
}

fn captured_drag() -> AutoMouse {
    let mut auto = right_pressed();
    assert_eq!(auto.start_drag(2, (4.0, -1.0), || true), Some((4.0, -1.0)));
    assert_eq!(auto.policy.decision().mode, Mode::Relative);
    auto
}

#[test]
fn camera_drag_plain_click_and_refused_capture_never_warp_or_claim_motion() {
    let mut auto = right_pressed();
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    assert_eq!(
        auto.start_drag(2, (0.0, 0.0), || panic!("stationary click")),
        None
    );
    assert_eq!(auto.finish_drag(3), None);
    assert_eq!(
        auto.start_drag(4, (1.0, 2.0), || panic!("already up")),
        None
    );

    let mut auto = right_pressed();
    assert_eq!(auto.start_drag(2, (1.0, 2.0), || false), None);
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    assert_eq!(auto.start_drag(3, (3.0, 4.0), || panic!("no retry")), None);
    assert_eq!(auto.finish_drag(4), None);
}

#[test]
fn camera_drag_first_motion_and_mixed_buttons_restore_the_press_point() {
    let mut auto = right_pressed();
    let first = auto.start_drag(2, (4.0, -1.0), || true);
    assert_eq!(first, Some((4.0, -1.0)));
    assert_eq!(auto.policy.set_buttons_held(3, true).mode, Mode::Relative);
    assert_eq!(
        auto.policy.on_state(
            3,
            HostState {
                x_norm: 50000,
                ..FREE
            },
            None,
            (1, 1)
        ),
        None
    );
    assert_eq!(auto.finish_drag(4), Some(PRESS));
    assert_eq!(
        auto.policy.set_buttons_held(4, true).mode,
        Mode::Absolute,
        "left still down"
    );
    assert_eq!(auto.finish_drag(5), None);
    assert_eq!(auto.policy.set_buttons_held(5, false).mode, Mode::Absolute);
}

#[test]
fn camera_drag_focus_loss_menu_and_reconnect_forget_the_gesture() {
    for (focused, menu) in [(false, false), (true, true)] {
        let mut auto = captured_drag();
        assert_eq!(auto.capture_changed(2, true, true, false), None);
        assert_eq!(auto.capture_changed(3, true, focused, menu), Some(PRESS));
        assert_eq!(auto.camera, CameraDrag::Idle);
        auto.press_right(PRESS);
        auto.capture_changed(3, false, focused, menu);
        auto.policy.set_unavailable(3);
        auto.policy.on_state(4, FREE, None, (1, 1));
        assert_eq!(
            auto.start_drag(5, (3.0, 2.0), || panic!("stale press")),
            None
        );
        assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    }
    let old = captured_drag();
    let mut new = AutoMouse::new(old.picture, old.policy.locked());
    new.policy.on_state(4, FREE, None, (1, 1));
    assert_eq!(new.camera, CameraDrag::Idle);
    assert_eq!(new.policy.decision().mode, Mode::Absolute);
}

#[test]
fn camera_drag_respects_manual_locks_and_a_game_that_takes_the_mouse() {
    let mut auto = captured_drag();
    assert_eq!(auto.policy.toggle_lock(3).unwrap().mode, Mode::Relative);
    assert_eq!(auto.finish_drag(3), None);
    assert_eq!(auto.policy.set_buttons_held(4, false).mode, Mode::Relative);
    assert_eq!(auto.policy.locked(), Some(Mode::Relative));

    let mut auto = captured_drag();
    assert_eq!(auto.policy.flip_and_lock(3), Some(Mode::Absolute));
    assert_eq!(auto.finish_drag(3), Some(PRESS));
    auto.press_right(PRESS);
    assert_eq!(auto.camera, CameraDrag::Idle);
    assert_eq!(auto.policy.locked(), Some(Mode::Absolute));

    let hidden = HostState {
        visible: false,
        ..FREE
    };
    let mut auto = right_pressed();
    auto.policy.on_state(2, hidden, None, (1, 1));
    assert_eq!(
        auto.start_drag(3, (1.0, 2.0), || panic!("game owns the mouse")),
        None
    );
    assert!(auto.policy.on_local_motion(3));

    let mut auto = captured_drag();
    auto.policy.on_state(3, hidden, None, (1, 1));
    assert_eq!(auto.finish_drag(4), None);
    assert_eq!(auto.policy.set_buttons_held(4, false).mode, Mode::Relative);
}

#[test]
fn camera_drag_system_keys_release_disarms_the_press_before_capture_is_reapplied() {
    let mut auto = right_pressed();
    assert_eq!(auto.release_buttons(2), None);
    assert_eq!(auto.capture_changed(3, true, true, false), None);
    assert_eq!(
        auto.start_drag(4, (6.0, 0.0), || panic!(
            "synthetic right-up must disarm the drag"
        )),
        None
    );
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
}

#[test]
fn camera_drag_fullscreen_releases_the_capture_before_the_next_motion() {
    let mut auto = captured_drag();
    assert_eq!(auto.release_buttons(3), Some(PRESS));
    assert_eq!(auto.camera, CameraDrag::Idle);
    assert_eq!(auto.policy.decision().mode, Mode::Absolute);
    assert_eq!(
        auto.finish_drag(4),
        None,
        "physical release cannot restore a stale point"
    );
}

#[test]
fn camera_drag_synthetic_release_respects_a_manual_lock_and_an_ordinary_press() {
    let mut auto = captured_drag();
    assert_eq!(auto.policy.toggle_lock(3).unwrap().mode, Mode::Relative);
    assert_eq!(auto.release_buttons(4), None);
    assert_eq!(auto.camera, CameraDrag::Idle);
    assert_eq!(auto.policy.locked(), Some(Mode::Relative));
    let mut ordinary = AutoMouse::new((1920, 1080), None);
    ordinary.policy.on_state(0, FREE, None, (1, 1));
    ordinary.policy.set_buttons_held(1, true);
    assert_eq!(ordinary.release_buttons(2), None);
    assert_eq!(ordinary.policy.decision().mode, Mode::Absolute);
}

#[test]
fn a_touch_scroll_runs_on_only_where_no_game_holds_the_pointer() {
    // Desktop pointer, and Captured; the PC says nothing.
    assert!(pointer_is_free(true, None, false));
    assert!(!pointer_is_free(false, None, false));
    // The PC says that a game holds its cursor; touch alone left the input absolute.
    assert!(!pointer_is_free(true, Some(true), false));
    assert!(pointer_is_free(true, Some(false), false));
    // Locked to Captured on a desktop.
    assert!(!pointer_is_free(false, Some(false), true));
    // A Mac.
    assert!(pointer_is_free(false, None, true));
}

/// A Mac says where its pointer is and keeps it in the video. Only the Siri Remote's click asks.
#[test]
fn a_host_without_shapes_is_asked_for_positions_on_apple_tv_alone() {
    let mac = CursorAsk {
        host_shapes: false,
        ..ask()
    };
    let tv = CursorAsk {
        overlay_only: true,
        ..mac
    };
    for absolute in [false, true] {
        let on = |ask| cursor_mode_asked(CursorAsk { absolute, ..ask });
        assert_eq!(on(mac), CursorMode::Off);
        assert_eq!(on(tv), CursorMode::PositionOnly);
    }
    for off in [
        CursorAsk {
            captured: false,
            ..tv
        },
        CursorAsk {
            host_position: false,
            ..tv
        },
    ] {
        assert_eq!(cursor_mode_asked(off), CursorMode::Off);
    }
}
