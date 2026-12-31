//! The row and the question before a way out: where the focus starts and goes, and what is pressed.

use super::*;

fn on_tile(ctx: &Context, id: &str) -> bool {
    focused(ctx) == Some(item_id(id))
}

/// Every place the row has, walked with `key` from where the focus is, until it moves no more.
fn walked(demo: &mut Demo, ctx: &Context, k: Key) -> Vec<Id> {
    let mut seen = vec![focused(ctx).expect("a place to start from")];
    for _ in 0..24 {
        demo.press(ctx, k);
        let now = focused(ctx).expect("the focus is never lost");
        if seen.last() == Some(&now) {
            return seen;
        }
        assert!(!seen.contains(&now), "it goes round in circles");
        seen.push(now);
    }
    panic!("it never stops: {seen:?}");
}

#[test]
fn opening_puts_the_focus_on_return_to_stream() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    assert!(
        on_tile(&ctx, "close"),
        "A right after opening goes back to the game"
    );
    demo.press(&ctx, Key::Enter);
    assert!(demo.resumed);
    // Wherever the focus was left, the next opening starts there again.
    for id in ["quit_game", stream_menu::MORE] {
        ctx.memory_mut(|m| m.request_focus(item_id(id)));
        demo.settle(&ctx);
        assert!(on_tile(&ctx, id));
        demo.state.closed();
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .textures_delta
                .clear();
        }
        demo.settle(&ctx);
        assert!(on_tile(&ctx, "close"));
    }
}

#[test]
fn left_and_right_walk_every_tile_and_stop_at_the_ends() {
    for mut demo in [Demo::new(), Demo::tv()] {
        let ctx = context();
        demo.available.pc_keyboard = true;
        demo.settle(&ctx);
        let want = [
            "pc_keyboard",
            stream_menu::SCREENSHOT,
            "overlay",
            "microphone",
            stream_menu::MUTE_AUDIO,
            "close",
            stream_menu::PICTURE,
            "clipboard_send",
            stream_menu::MORE,
            "disconnect",
            "quit_game",
        ];
        // A TV leaves out what has no room there, and More has it.
        let shown: Vec<Id> = want
            .into_iter()
            .map(item_id)
            .filter(|id| targets(&ctx).iter().any(|(at, _)| at == id))
            .collect();
        assert!(demo.form == FormFactor::Tv || shown.len() == want.len());
        walked(&mut demo, &ctx, Key::ArrowLeft);
        assert_eq!(focused(&ctx), shown.first().copied());
        assert_eq!(walked(&mut demo, &ctx, Key::ArrowRight), shown);
    }
}

/// Up reaches what stands over the row from every tile, and Down comes back: nothing is a dead end.
#[test]
fn up_and_down_reach_the_pill_the_help_and_the_notice() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.vitals.health = Health::Poor;
    demo.vitals.can_ease = true;
    demo.notice = Some("The controller’s battery is low.");
    demo.settle(&ctx);
    let row: Vec<Id> = targets(&ctx)
        .into_iter()
        .filter(|(_, rect)| rect.bottom() > 700.0)
        .map(|(id, _)| id)
        .collect();
    assert!(row.len() > 8);
    for id in row {
        ctx.memory_mut(|m| m.request_focus(id));
        demo.settle(&ctx);
        let up = walked(&mut demo, &ctx, Key::ArrowUp);
        assert_eq!(
            up.last(),
            Some(&Id::unique("control-center-notice")),
            "Up from {id:?} went {up:?}"
        );
        assert_eq!(up.len(), 3, "row, pill or help, notice: {up:?}");
        let down = walked(&mut demo, &ctx, Key::ArrowDown);
        assert_eq!(down.len(), 3, "and back down: {down:?}");
    }
    // Along the line over the row.
    ctx.memory_mut(|m| m.request_focus(pill::pill_id()));
    demo.settle(&ctx);
    demo.press(&ctx, Key::ArrowRight);
    assert_eq!(focused(&ctx), Some(Id::unique("control-center-ease")));
    demo.press(&ctx, Key::Enter);
    assert!(demo.adaptive_bitrate, "one press eases the stream");
}

#[test]
fn the_help_for_a_struggling_stream_shows_only_where_it_helps() {
    let ctx = context();
    for (health, can_ease, helps) in [
        (Health::Poor, true, true),
        (Health::Poor, false, false),
        (Health::Fair, true, false),
        (Health::Good, true, false),
        (Health::Unknown, true, false),
    ] {
        let mut demo = Demo::new();
        demo.vitals = Vitals {
            health,
            can_ease,
            battery: None,
            pad_battery: None,
        };
        let shown = texts(&demo.settle(&ctx));
        let found = shown.iter().any(|(text, _)| text == "Use Auto bitrate");
        assert_eq!(found, helps, "{health:?}, {can_ease}");
        assert!(shown.iter().any(|(text, _)| text == demo.vitals.word()));
    }
}

#[test]
fn without_a_picture_the_stream_struggles_and_no_bitrate_is_offered() {
    use rubylight_native_api::doctor::HostProblem;
    let ctx = context();
    for (problem, word) in [
        (HostProblem::PictureStopped, "Stream struggling"),
        (HostProblem::DisplayLost, "Stream struggling"),
        (HostProblem::SoundStopped, "Stream good"),
    ] {
        let mut demo = Demo::new();
        demo.vitals = Vitals::new(Health::Good, &[problem], None, true);
        let shown = texts(&demo.settle(&ctx));
        let says = |words: &str| shown.iter().any(|(text, _)| text == words);
        assert!(says(word), "{problem:?}: {shown:?}");
        assert!(!says("Use Auto bitrate"), "{problem:?}");
    }
    let weak = Vitals::new(Health::Poor, &[HostProblem::SoundStopped], None, true);
    assert!(weak.can_ease, "a note takes no help away");
}

#[test]
fn the_controllers_battery_stands_beside_the_devices() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.vitals.battery = Some(76);
    let shown = |demo: &mut Demo| {
        let shapes = demo.settle(&ctx);
        let words = |of: &str| texts(&shapes).iter().any(|(text, _)| text == of);
        (words("64%"), words("76%"))
    };
    assert_eq!(
        shown(&mut demo),
        (false, true),
        "a controller that says nothing"
    );
    demo.vitals.pad_battery = Some(64);
    assert_eq!(shown(&mut demo), (true, true));
}

#[test]
fn the_triggers_go_from_group_to_group() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.available.pc_keyboard = true;
    demo.settle(&ctx);
    let mut step = |forward: bool, to: &str| {
        demo.state.request_step(forward);
        demo.settle(&ctx);
        assert!(on_tile(&ctx, to), "{to}: {:?}", focused(&ctx));
    };
    for to in [stream_menu::PICTURE, "quit_game", "quit_game"] {
        step(true, to);
    }
    for to in [stream_menu::PICTURE, "close", "pc_keyboard", "pc_keyboard"] {
        step(false, to);
    }
    // From between two of them, on to the next one.
    demo.press(&ctx, Key::ArrowRight);
    demo.state.request_step(true);
    demo.settle(&ctx);
    assert!(on_tile(&ctx, "close"));
}

#[test]
fn a_press_does_what_the_tile_says() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.settle(&ctx);
    let mute = item_id(stream_menu::MUTE_AUDIO);
    demo.click(&ctx, rect_of(&ctx, mute).center());
    assert!(demo.muted);
    assert_eq!(focused(&ctx), Some(mute), "and keeps the focus");
    let shown = texts(&demo.settle(&ctx));
    assert!(shown.iter().any(|(text, _)| text == "Muted"));
    demo.press(&ctx, Key::Enter);
    assert!(!demo.muted);
    assert_eq!(demo.pressed, [stream_menu::MUTE_AUDIO; 2]);
    // Picture and More lead on, and Back returns to them.
    for (id, view) in [
        (stream_menu::PICTURE, View::Tune),
        (stream_menu::MORE, View::More),
    ] {
        demo.click(&ctx, rect_of(&ctx, item_id(id)).center());
        assert_eq!(demo.state.view(), view);
        demo.go_back(&ctx);
        assert_eq!(demo.state.view(), View::Row);
        assert_eq!(focused(&ctx), Some(item_id(id)));
    }
    assert!(!demo.resumed);
    demo.go_back(&ctx);
    assert!(demo.resumed, "Back on the row returns to the stream");
}

/// A button pressed twice by accident never ends the game: the question starts on Return to stream.
#[test]
fn the_question_starts_on_return_to_stream_and_ends_the_game_only_on_yes() {
    for mut demo in [Demo::new(), Demo::tv()] {
        let ctx = context();
        demo.settle(&ctx);
        let quit = item_id("quit_game");
        let ask = |demo: &mut Demo| {
            demo.resumed = false;
            demo.answer = None;
            ctx.memory_mut(|m| m.request_focus(quit));
            demo.settle(&ctx);
            demo.press(&ctx, Key::Enter);
            assert_eq!(demo.asked, Some(Page::Confirm(HostExit::QuitApp)));
            assert!(on_tile(&ctx, "close"), "{:?}", focused(&ctx));
        };
        ask(&mut demo);
        demo.press(&ctx, Key::Enter);
        assert_eq!((demo.answer, demo.resumed), (Some(Answer::Resume), true));

        ask(&mut demo);
        demo.press(&ctx, Key::ArrowLeft);
        assert!(on_tile(&ctx, "cancel"));
        demo.press(&ctx, Key::Enter);
        assert_eq!((demo.answer, demo.resumed), (Some(Answer::No), false));
        assert_eq!(focused(&ctx), Some(quit), "back where it was asked");

        ask(&mut demo);
        demo.go_back(&ctx);
        assert_eq!((demo.answer, demo.resumed), (None, false));
        assert_eq!(focused(&ctx), Some(quit));

        ask(&mut demo);
        demo.press(&ctx, Key::ArrowRight);
        assert!(on_tile(&ctx, "confirm"));
        demo.press(&ctx, Key::Enter);
        assert_eq!(demo.answer, Some(Answer::Yes));
    }
}

#[test]
fn a_click_on_the_game_returns_to_the_stream_and_one_on_a_surface_does_not() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.settle(&ctx);
    let mut clicked = |at: egui::Pos2| {
        let mut any = false;
        for events in click(at) {
            demo.frame(&ctx, events);
            any |= demo.shown.scrim_clicked;
        }
        any
    };
    assert!(clicked(pos2(200.0, 400.0)));
    let bar = surfaces(&ctx)[0];
    let edge = bar.left_center() + vec2(5.0, 0.0);
    assert!(!clicked(edge), "an empty spot of the row is not the game");
    assert!(covers(&ctx, edge) && !covers(&ctx, pos2(200.0, 400.0)));
}

/// The switch between split screen's sides, over the row.
#[test]
fn the_switch_asks_for_the_other_side_by_click_f6_and_left_stick() {
    let ctx = context();
    let mut demo = split(Side::First);
    demo.settle(&ctx);
    assert_eq!(demo.shown.side, None);
    let other = rect_of(&ctx, side_id(Side::Second));
    let mut asked = None;
    for events in click(other.center()) {
        demo.frame(&ctx, events);
        asked = demo.shown.side.or(asked);
    }
    assert_eq!(asked, Some(Side::Second), "a click on its half");
    show_side(&mut demo, Side::Second);
    demo.settle(&ctx);
    assert_eq!(demo.shown.side, None, "asked once");
    demo.frame(&ctx, key(Key::F6, Modifiers::NONE));
    assert_eq!(demo.shown.side, Some(Side::First), "F6");
    demo.state.request_other_side();
    demo.frame(&ctx, Vec::new());
    assert_eq!(demo.shown.side, Some(Side::First), "the left stick's click");
    // A page a card opened, and a question, are this side's own.
    demo.sub_page = Some("Shortcuts");
    demo.state.request_other_side();
    demo.frame(&ctx, key(Key::F6, Modifiers::NONE));
    assert_eq!(demo.shown.side, None);
    demo.sub_page = None;
    demo.asked = Some(Page::ConfirmDisconnect);
    demo.state.request_other_side();
    demo.frame(&ctx, key(Key::F6, Modifiers::NONE));
    assert_eq!(demo.shown.side, None);
}

#[test]
fn the_switch_is_reached_by_up_and_moves_by_left_and_right() {
    for mut demo in [split(Side::First), {
        let mut tv = Demo::tv();
        tv.available.split_screen = true;
        show_side(&mut tv, Side::First);
        tv
    }] {
        let ctx = context();
        demo.settle(&ctx);
        ctx.memory_mut(|m| m.request_focus(item_id("quit_game")));
        demo.settle(&ctx);
        demo.press(&ctx, Key::ArrowUp);
        let on = focused(&ctx).expect("a selection");
        let sides = Side::BOTH.map(side_id);
        assert!(sides.contains(&on), "Up from the row's end reaches it");
        let (way, other) = if on == sides[0] {
            (Key::ArrowRight, sides[1])
        } else {
            (Key::ArrowLeft, sides[0])
        };
        demo.press(&ctx, way);
        assert_eq!(focused(&ctx), Some(other));
        demo.press(&ctx, Key::ArrowDown);
        assert!(!sides.contains(&focused(&ctx).unwrap()));
    }
}

/// Closed, nothing of it is drawn, kept awake or asked: the stream pays nothing for a menu it does not show.
#[test]
fn closed_it_costs_the_stream_nothing() {
    let (ctx, mut demo) = (context(), Demo::new());
    demo.settle(&ctx);
    demo.state.closed();
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, demo.size)),
        ..Default::default()
    };
    for _ in 0..3 {
        ctx.run_ui(input(), |_| {}).textures_delta.clear();
    }
    let mut output = ctx.run_ui(input(), |_| {});
    output.textures_delta.clear();
    assert!(output.shapes.is_empty());
    let root = &output.viewport_output[&egui::ViewportId::ROOT];
    assert_eq!(root.repaint_delay, std::time::Duration::MAX);
    assert!(!demo.state.is_open());
}

/// At rest an open one asks for no frames of its own.
#[test]
fn an_open_row_at_rest_asks_for_no_frames() {
    for view in [View::Row, View::Tune, View::More, View::Module] {
        let (ctx, mut demo) = (context(), Demo::new());
        demo.state.go(&ctx, view);
        demo.settle(&ctx);
        demo.later = 1.0;
        demo.settle(&ctx);
        assert!(!ctx.has_requested_repaint(), "{view:?}");
    }
}
