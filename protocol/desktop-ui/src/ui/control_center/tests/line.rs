//! The tuning line: the picture's settings one at a time, by keys and controller, and Undo.

use super::*;

fn tuned(mut demo: Demo) -> (Context, Demo) {
    let ctx = context();
    demo.picture_modes = true;
    demo.settle(&ctx);
    ctx.memory_mut(|m| m.request_focus(item_id(stream_menu::PICTURE)));
    demo.settle(&ctx);
    demo.press(&ctx, Key::Enter);
    assert_eq!(demo.state.view(), View::Tune);
    (ctx, demo)
}

fn knob() -> Id {
    Id::unique("control-center-knob")
}

fn value(at: usize) -> Id {
    Id::unique(("control-center-knob-value", at))
}

fn done() -> Id {
    Id::unique("control-center-done")
}

fn undo() -> Id {
    Id::unique("control-center-undo")
}

/// Picture opens it on the bitrate, whose slider has the focus: Left and Right turn it at once.
#[test]
fn left_and_right_turn_the_bitrate_and_undo_takes_it_back() {
    for demo in [Demo::new(), Demo::tv()] {
        let (ctx, mut demo) = tuned(demo);
        assert_eq!(focused(&ctx), Some(knob()));
        demo.press(&ctx, Key::ArrowRight);
        demo.press(&ctx, Key::ArrowRight);
        assert!(demo.kbps > 40_000);
        demo.press(&ctx, Key::ArrowLeft);
        demo.press(&ctx, Key::ArrowLeft);
        demo.press(&ctx, Key::ArrowLeft);
        assert!(demo.kbps < 40_000);
        assert_eq!(focused(&ctx), Some(knob()), "the arrows stay on the slider");
        demo.state.request_undo();
        demo.settle(&ctx);
        assert_eq!(demo.kbps, 40_000, "the controller's button takes it back");
        demo.press(&ctx, Key::ArrowRight);
        demo.frame(&ctx, key(Key::Z, Modifiers::COMMAND));
        demo.settle(&ctx);
        assert_eq!(demo.kbps, 40_000, "so do the keys");
        // With nothing to take back, it does nothing and can't be pressed.
        demo.state.request_undo();
        demo.frame(&ctx, Vec::new());
        assert_eq!(demo.shown.press, None);
        assert!(!targets(&ctx).iter().any(|(id, _)| *id == undo()));
    }
}

#[test]
fn a_bitrate_between_two_steps_is_sent_only_once_it_is_turned() {
    let mut demo = Demo::new();
    demo.kbps = 12_345;
    let (ctx, mut demo) = tuned(demo);
    demo.settle(&ctx);
    assert_eq!(demo.kbps, 12_345);
    assert!(demo.state.back(&ctx));
    demo.settle(&ctx);
    assert_eq!(demo.kbps, 12_345);
}

#[test]
fn up_and_down_walk_the_settings_and_leave_the_line_at_both_ends() {
    for demo in [Demo::new(), Demo::tv()] {
        let (ctx, mut demo) = tuned(demo);
        for setting in [1, 2] {
            demo.press(&ctx, Key::ArrowDown);
            assert_eq!(demo.state.setting, setting);
            assert_eq!(focused(&ctx), Some(value(0)), "the current value has it");
        }
        demo.press(&ctx, Key::ArrowDown);
        assert_eq!(
            focused(&ctx),
            Some(done()),
            "past the last one, out of the line"
        );
        demo.press(&ctx, Key::ArrowUp);
        assert_eq!((focused(&ctx), demo.state.setting), (Some(value(0)), 2));
        demo.press(&ctx, Key::ArrowUp);
        demo.press(&ctx, Key::ArrowUp);
        assert_eq!((focused(&ctx), demo.state.setting), (Some(knob()), 0));
        demo.press(&ctx, Key::ArrowUp);
        assert_eq!(focused(&ctx), Some(pill::pill_id()));
        demo.press(&ctx, Key::ArrowDown);
        assert_eq!(focused(&ctx), Some(knob()));
        // The triggers and Ctrl+Tab do the same and stop at the ends.
        for (forward, setting) in [(true, 1), (true, 2), (true, 2), (false, 1)] {
            demo.state.request_step(forward);
            demo.settle(&ctx);
            assert_eq!(demo.state.setting, setting);
        }
        demo.frame(&ctx, key(Key::Tab, Modifiers::CTRL));
        demo.settle(&ctx);
        assert_eq!((demo.state.setting, demo.state.view()), (2, View::Tune));
    }
}

/// Moving along the scalings shows each on the game; frame generation may ask the PC, so only a press takes
/// one.
#[test]
fn a_value_that_shows_is_taken_while_moving_and_one_that_asks_the_pc_when_pressed() {
    let (ctx, mut demo) = tuned(Demo::new());
    demo.press(&ctx, Key::ArrowDown);
    for scaling in [1, 2, 3, 3] {
        demo.press(&ctx, Key::ArrowRight);
        assert_eq!(demo.scaling, scaling);
        assert_eq!(focused(&ctx), Some(value(scaling)));
    }
    demo.press(&ctx, Key::ArrowLeft);
    assert_eq!(demo.scaling, 2);
    demo.press(&ctx, Key::ArrowDown);
    demo.press(&ctx, Key::ArrowRight);
    assert_eq!((focused(&ctx), demo.frames), (Some(value(1)), 0));
    demo.press(&ctx, Key::Enter);
    assert_eq!(demo.frames, 1);
    // Undo takes back every setting the line changed, whichever shows.
    demo.state.request_undo();
    demo.settle(&ctx);
    assert_eq!((demo.scaling, demo.frames), (0, 0));
}

/// The picture shows a scaling as the focus reaches it: one that keeps the focus while it is taken back stays
/// taken back, and the focus goes along, so that the next step starts from there.
#[test]
fn a_scaling_taken_back_under_the_focus_stays_taken_back() {
    let by_controller = |demo: &mut Demo, ctx: &Context| {
        demo.state.request_undo();
        demo.frame(ctx, Vec::new());
    };
    let by_keys = |demo: &mut Demo, ctx: &Context| {
        demo.frame(ctx, key(Key::Z, Modifiers::COMMAND));
    };
    for undo in [by_controller as fn(&mut Demo, &Context), by_keys] {
        // To either side of where it began.
        for (began, way, there) in [(0, Key::ArrowRight, 1), (2, Key::ArrowLeft, 1)] {
            let mut demo = Demo::new();
            demo.scaling = began;
            let (ctx, mut demo) = tuned(demo);
            demo.press(&ctx, Key::ArrowDown);
            demo.press(&ctx, way);
            assert_eq!(
                (demo.scaling, focused(&ctx)),
                (there, Some(value(there))),
                "it shows as the focus reaches it"
            );
            undo(&mut demo, &ctx);
            assert_eq!((demo.shown.press, demo.scaling), (Some(Press::Undo), began));
            for frame in 0..6 {
                demo.frame(&ctx, Vec::new());
                assert_eq!(demo.scaling, began, "frame {frame} after it");
            }
            assert_eq!(focused(&ctx), Some(value(began)));
            demo.press(&ctx, way);
            assert_eq!(demo.scaling, there);
        }
    }
}

/// A on the slider leaves the bitrate to Nightjar and takes it back, and the focus is never lost.
#[test]
fn auto_is_one_press_on_the_slider_away_and_back() {
    let (ctx, mut demo) = tuned(Demo::new());
    demo.press(&ctx, Key::Enter);
    assert!(demo.adaptive_bitrate);
    let auto = Id::unique("control-center-knob-auto");
    assert_eq!(focused(&ctx), Some(auto), "the slider rests while it is on");
    let before = demo.kbps;
    demo.press(&ctx, Key::ArrowRight);
    assert_eq!(demo.kbps, before);
    ctx.memory_mut(|m| m.request_focus(auto));
    demo.settle(&ctx);
    demo.press(&ctx, Key::Enter);
    assert!(!demo.adaptive_bitrate);
    assert_eq!(focused(&ctx), Some(knob()));
}

/// Undo pressed by its own button goes dim under the focus: the focus goes on to Done.
#[test]
fn every_part_is_reached_and_none_is_a_dead_end() {
    let (ctx, mut demo) = tuned(Demo::new());
    demo.press(&ctx, Key::ArrowRight);
    for _ in 0..3 {
        demo.press(&ctx, Key::ArrowDown);
    }
    assert_eq!(focused(&ctx), Some(done()));
    demo.press(&ctx, Key::ArrowLeft);
    assert_eq!(focused(&ctx), Some(undo()));
    demo.press(&ctx, Key::Enter);
    assert_eq!(demo.kbps, 40_000);
    assert_eq!(focused(&ctx), Some(done()));
    demo.press(&ctx, Key::Enter);
    assert_eq!(demo.state.view(), View::Row);
    assert_eq!(
        focused(&ctx),
        Some(item_id(stream_menu::PICTURE)),
        "back on the tile that led here"
    );
}

#[test]
fn a_pointer_steps_the_bitrate_and_picks_a_setting() {
    let (ctx, mut demo) = tuned(Demo::new());
    let step = |sign: &str| Id::unique(("control-center-knob-step", sign));
    demo.click(&ctx, rect_of(&ctx, step("+")).center());
    assert!(demo.kbps > 40_000);
    demo.click(&ctx, rect_of(&ctx, step("−")).center());
    assert_eq!(demo.kbps, 40_000);
    let scaling = Id::unique(("control-center-setting", 1usize));
    demo.click(&ctx, rect_of(&ctx, scaling).center());
    assert_eq!(demo.state.setting, 1);
    demo.click(&ctx, rect_of(&ctx, value(2)).center());
    assert_eq!(demo.scaling, 2);
    demo.click(&ctx, rect_of(&ctx, done()).center());
    assert_eq!(demo.state.view(), View::Row);
}
