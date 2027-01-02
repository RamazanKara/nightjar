use super::*;

#[test]
fn font_atlas_fits_the_current_renderer_after_a_switch() {
    let mut gui = Gui::new();
    for (limit, expected) in [(0, 8192), (4096, 4096), (2048, 2048), (16384, 8192)] {
        gui.renderer_changed();
        let side = *gui
            .max_texture_side
            .get_or_insert_with(|| font_atlas_side(limit));
        let input = egui::RawInput {
            max_texture_side: Some(side),
            ..Default::default()
        };
        let mut delta = gui
            .ctx
            .run_ui(input, |ui| {
                ui.label("Nightjar");
            })
            .textures_delta;
        let atlas = &delta.set[&TextureId::default()][0];
        assert_eq!(atlas.pos, None);
        assert_eq!(atlas.image.size()[0], expected);
        delta.clear();
    }
    assert_eq!(font_atlas_side(512), 1024);
}

/// A renderer made again (Linux's switch to the GPU renderer) gets the font atlas whole: no
/// copy of it is kept, egui sends it again.
#[test]
fn a_new_renderer_gets_the_font_atlas_whole() {
    let ctx = egui::Context::default();
    let frame = |ctx: &egui::Context| {
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("Nightjar");
        })
        .textures_delta
    };
    let font = |mut delta: egui::TexturesDelta| {
        let pos = delta
            .set
            .get(&TextureId::default())
            .and_then(|d| d.first())
            .map(|d| d.pos);
        delta.clear();
        pos
    };
    assert_eq!(
        font(frame(&ctx)),
        Some(None),
        "the first frame sends it whole"
    );
    assert_eq!(font(frame(&ctx)), None, "then only what changes");
    resend_fonts(&ctx);
    assert_eq!(
        font(frame(&ctx)),
        Some(None),
        "and whole again after a renderer change"
    );
}

#[test]
fn the_keys_the_launcher_listens_for_reach_egui() {
    assert_eq!(key_of(SDLK_F2), Some(Key::F2));
    assert_eq!(
        key_of(SDLK_F10),
        Some(Key::F10),
        "Shift+F10 opens a PC's options"
    );
    assert_eq!(key_of(SDLK_F11), Some(Key::F11));
    assert_eq!(key_of(SDLK_N), Some(Key::N), "Ctrl+N adds a PC");
    assert_eq!(key_of(SDLK_F1), Some(Key::F1), "F1 opens Help");
    assert_eq!(
        key_of(SDLK_QUESTION),
        Some(Key::Questionmark),
        "? opens Help outside a text field"
    );
}

fn zoom_after_ctrl(ctx: &egui::Context, key: Key) -> f32 {
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
        events: vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: ctrl,
        }],
        ..Default::default()
    };
    ctx.run_ui(input, |_| {}).textures_delta.clear();
    // A new zoom takes effect at the start of the next pass.
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    ctx.zoom_factor()
}

/// How far a tall page scrolls after `gui`'s events (nightjar#94).
fn page_offset(gui: &mut Gui) -> f32 {
    let mut offset = 0.0;
    for n in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            time: Some(f64::from(n)),
            events: std::mem::take(&mut gui.events),
            ..Default::default()
        };
        gui.ctx
            .run_ui(input, |ui| {
                offset = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| ui.allocate_space(Vec2::new(300.0, 3000.0)))
                    .state
                    .clamped_offset()
                    .y;
            })
            .textures_delta
            .clear();
    }
    offset
}

/// A wheel turn scrolls the page under it with no pointer motion before it: the window just
/// opened, or a touchpad's two fingers moved no pointer.
#[test]
fn a_wheel_turn_scrolls_without_a_motion_first() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = SDL_EVENT_MOUSE_WHEEL.0;
    event.wheel.y = -3.0;
    event.wheel.mouse_x = 200.0;
    event.wheel.mouse_y = 150.0;
    // egui alone ignores the turn: it knows no pointer position.
    let mut bare = Gui::new();
    bare.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0.0, -3.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    assert_eq!(page_offset(&mut bare), 0.0);
    let mut gui = Gui::new();
    gui.handle(&event, scale);
    assert!(
        page_offset(&mut gui) > 0.0,
        "the turn scrolls the page under the pointer"
    );
}

/// SDL_MOUSEWHEEL_FLIPPED reports natural scrolling, it is no turn to undo: SDL 3.4 already applied
/// the system's direction to the values on macOS and Wayland, so the launcher scrolls the way the
/// system setting says there too.
#[test]
fn a_natural_scrolling_turn_scrolls_like_the_system_says() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = SDL_EVENT_MOUSE_WHEEL.0;
    event.wheel.y = -3.0;
    event.wheel.direction = SDL_MOUSEWHEEL_FLIPPED;
    event.wheel.mouse_x = 200.0;
    event.wheel.mouse_y = 150.0;
    let mut gui = Gui::new();
    gui.handle(&event, scale);
    assert!(
        page_offset(&mut gui) > 0.0,
        "a turn toward the user moves down the page, flipped or not"
    );
}

/// An SDL finger event, as a touch screen sends it (the position is normalized to 0...1).
fn finger_event(kind: SDL_EventType, id: u64, x: f32, y: f32) -> SDL_Event {
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = kind.0;
    event.tfinger.touchID = SDL_TouchID(1);
    event.tfinger.fingerID = SDL_FingerID(id);
    event.tfinger.x = x;
    event.tfinger.y = y;
    event.tfinger.pressure = 0.5;
    event
}

/// The virtual mouse SDL makes from a finger: the motion and button events egui's pointer gets.
fn touch_mouse(kind: SDL_EventType, x: f32, y: f32, down: bool) -> SDL_Event {
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = kind.0;
    match kind {
        SDL_EVENT_MOUSE_MOTION => {
            event.motion.which = SDL_TOUCH_MOUSEID;
            event.motion.x = x;
            event.motion.y = y;
        }
        _ => {
            event.button.which = SDL_TOUCH_MOUSEID;
            event.button.button = SDL_BUTTON_LEFT as u8;
            event.button.down = down;
            event.button.x = x;
            event.button.y = y;
        }
    }
    event
}

/// One pass of a page whose button sits at the top of a tall scroll area, with what
/// [`Gui::handle`] queued: how far the page scrolled and whether the button clicked.
fn scroll_page_raw(gui: &mut Gui, time: f64) -> (f32, f32, bool) {
    let mut clamped = 0.0;
    let mut raw = 0.0;
    let mut clicked = false;
    let events = gui.take_events();
    gui.ctx
        .run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let page = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        clicked = ui
                            .add_sized(Vec2::new(300.0, 80.0), egui::Button::new("Game"))
                            .clicked();
                        ui.allocate_space(Vec2::new(300.0, 3000.0));
                    });
                clamped = page.state.clamped_offset().y;
                raw = page.state.unclamped_offset().y;
            },
        )
        .textures_delta
        .clear();
    gui.promote_deferred_events();
    (clamped, raw, clicked)
}

fn scroll_page(gui: &mut Gui, time: f64) -> (f32, bool) {
    let (clamped, _, clicked) = scroll_page_raw(gui, time);
    (clamped, clicked)
}

#[test]
fn a_finger_is_a_touch_at_the_point_it_touches_and_no_second_pointer() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    let mut down = finger_event(SDL_EVENT_FINGER_DOWN, 12, 0.25, 0.4);
    down.tfinger.pressure = 0.25;
    gui.handle(&down, scale);
    assert_eq!(
        gui.events,
        vec![Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(12),
            phase: egui::TouchPhase::Start,
            pos: Pos2::new(100.0, 120.0),
            force: Some(0.25),
        }],
        "only the touch: SDL's virtual mouse is the pointer egui already sees"
    );
}

#[test]
fn a_finger_tap_clicks_once_through_sdls_virtual_mouse() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    scroll_page(&mut gui, 0.0);
    gui.handle(&finger_event(SDL_EVENT_FINGER_DOWN, 3, 0.25, 0.2), scale);
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, 60.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 100.0, 60.0, true),
        scale,
    );
    let (offset, clicked) = scroll_page(&mut gui, 0.05);
    assert_eq!(
        (offset, clicked),
        (0.0, false),
        "the touch does not click before the finger lifts"
    );
    gui.handle(&finger_event(SDL_EVENT_FINGER_UP, 3, 0.25, 0.2), scale);
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 100.0, 60.0, false),
        scale,
    );
    let (offset, clicked) = scroll_page(&mut gui, 0.1);
    assert_eq!(offset, 0.0);
    assert!(clicked, "a tap on a row clicks it once");
}

#[test]
fn a_finger_drag_scrolls_the_page_and_does_not_click_at_its_end() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    // The page lays out once, then registers its drag area, which the next pass's press finds.
    scroll_page(&mut gui, 0.0);
    scroll_page(&mut gui, 0.05);
    // The finger presses the button and moves up the pane, over it all the way.
    let at = |y: f32| y / 300.0;
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_DOWN, 7, 0.25, at(70.0)),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, 70.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 100.0, 70.0, true),
        scale,
    );
    scroll_page(&mut gui, 0.1);
    for (n, y) in [50.0, 30.0, 10.0].into_iter().enumerate() {
        gui.handle(
            &finger_event(SDL_EVENT_FINGER_MOTION, 7, 0.25, at(y)),
            scale,
        );
        gui.handle(&touch_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, y, false), scale);
        let _ = scroll_page(&mut gui, 0.15 + n as f64 * 0.05);
    }
    gui.handle(&finger_event(SDL_EVENT_FINGER_UP, 7, 0.25, at(10.0)), scale);
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 100.0, 10.0, false),
        scale,
    );
    let (offset, clicked) = scroll_page(&mut gui, 0.35);
    assert!(
        offset > 40.0,
        "the drag moved the page with the finger: {offset}"
    );
    assert!(!clicked, "and its end over the button is no click");
}

/// Regression test for nightjar#333 (Windows handheld touchscreens): lifting a finger at the top
/// of the pane and placing it back near the bottom for a second swipe must NOT teleport the scroll
/// offset backwards or rubber-band past y = 0.
#[test]
fn consecutive_touch_swipes_do_not_jump_or_overscroll_on_touch_down() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);

    let at = |y: f32| y / 300.0;
    // Swipe #1: drag up from y = 240 to y = 60, then lift.
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_DOWN, 1, 0.5, at(240.0)),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 240.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 240.0, true),
        scale,
    );
    scroll_page_raw(&mut gui, 0.10);
    for (i, y) in [180.0, 120.0, 60.0].into_iter().enumerate() {
        gui.handle(&finger_event(SDL_EVENT_FINGER_MOTION, 1, 0.5, at(y)), scale);
        gui.handle(&touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, y, false), scale);
        scroll_page_raw(&mut gui, 0.15 + i as f64 * 0.05);
    }
    gui.handle(&finger_event(SDL_EVENT_FINGER_UP, 1, 0.5, at(60.0)), scale);
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 60.0, false),
        scale,
    );
    let (after_first, _, _) = scroll_page_raw(&mut gui, 0.35);
    assert!(
        after_first > 100.0,
        "first swipe scrolled down: {after_first}"
    );
    assert_eq!(
        gui.ctx.input(|i| i.pointer.latest_pos()),
        None,
        "touch release must clear pointer latest_pos so the next touch starts with zero delta"
    );

    // Let kinetic coasting settle for a second, then place finger #2 back at y = 240.
    let (settled, _, _) = scroll_page_raw(&mut gui, 2.0);
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_DOWN, 2, 0.5, at(240.0)),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 240.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 240.0, true),
        scale,
    );
    let (on_second_down, raw_second_down, _) = scroll_page_raw(&mut gui, 2.05);
    assert!(
        (on_second_down - settled).abs() < 1.0 && raw_second_down >= 0.0,
        "touching down at y=240 after lifting at y=60 must not snap backwards: settled={settled}, now={on_second_down}, raw={raw_second_down}"
    );
}

/// Regression test for nightjar#333: touching down near the bottom of a page at offset 0 after
/// tapping near the top (or after moving a real mouse near the top) must never pull the page into
/// a negative rubber-band overscroll gap.
#[test]
fn touch_down_after_top_tap_or_mouse_hover_never_rubber_bands_past_top() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);

    // Real mouse hovers near the top of the window (y = 20).
    // SAFETY: zeroed SDL_Event union.
    let mut mouse_move: SDL_Event = unsafe { std::mem::zeroed() };
    mouse_move.r#type = SDL_EVENT_MOUSE_MOTION.0;
    mouse_move.motion.which = SDL_MouseID(1);
    mouse_move.motion.x = 200.0;
    mouse_move.motion.y = 20.0;
    gui.handle(&mouse_move, scale);
    scroll_page_raw(&mut gui, 0.10);
    assert_eq!(
        gui.ctx.input(|i| i.pointer.latest_pos()),
        Some(Pos2::new(200.0, 20.0))
    );

    // User immediately touches near the bottom (y = 260) to swipe.
    let at = |y: f32| y / 300.0;
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_DOWN, 9, 0.5, at(260.0)),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 260.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 260.0, true),
        scale,
    );
    // Pass 1 clears stale mouse pointer; pass 2 delivers the touch press with zero delta.
    let (_, raw1, _) = scroll_page_raw(&mut gui, 0.12);
    let (_, raw2, _) = scroll_page_raw(&mut gui, 0.13);
    assert!(
        raw1 >= -0.5,
        "clear pass must not rubber-band past top: raw1={raw1}"
    );
    assert!(
        raw2 >= -0.5,
        "touch-down pass must not rubber-band past top: raw2={raw2}"
    );

    // Now dragging upward scrolls cleanly down without any stray mouse jitter fighting the finger.
    mouse_move.motion.y = 20.0;
    gui.handle(&mouse_move, scale); // ignored while finger 9 is active
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_MOTION, 9, 0.5, at(160.0)),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 160.0, false),
        scale,
    );
    let (scrolled, _, _) = scroll_page_raw(&mut gui, 0.18);
    assert!(
        scrolled > 80.0,
        "drag scrolled down cleanly despite stray mouse move: {scrolled}"
    );
}

#[test]
fn egui_does_not_zoom_on_its_own_ctrl_keys() {
    // The default context would, which is why `Gui::new` turns it off.
    assert!(zoom_after_ctrl(&egui::Context::default(), Key::Equals) > 1.0);
    let gui = Gui::new();
    for key in [Key::Equals, Key::Plus, Key::Minus, Key::Num0] {
        assert_eq!(zoom_after_ctrl(&gui.ctx, key), 1.0, "{key:?}");
    }
}

#[test]
fn a_pass_asking_for_a_repaint_wakes_the_loop_once_per_refresh_and_a_settled_one_does_not() {
    let mut gui = Gui::new();
    let pass = |gui: &mut Gui, n: u32, repaint: bool| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 200.0))),
            time: Some(1.0 + f64::from(n) * 0.1),
            ..Default::default()
        };
        gui.ran = Instant::now();
        let mut output = gui.ctx.run_ui(input, |ui| {
            ui.label("Settings");
            if repaint {
                ui.ctx().request_repaint();
            }
        });
        output.textures_delta.clear();
        gui.note_repaint(&output);
    };
    // The first passes ask for repaints of their own (fonts, layout); look at a settled one.
    for n in 0..6 {
        pass(&mut gui, n, false);
    }
    assert_eq!(
        gui.repaint_in(Duration::ZERO),
        None,
        "nothing animates, nothing wakes the loop"
    );
    pass(&mut gui, 6, true);
    assert_eq!(
        gui.repaint_in(Duration::ZERO),
        Some(Duration::ZERO),
        "an animation's next frame is due now"
    );
    let wait = gui
        .repaint_in(Duration::from_millis(500))
        .expect("still asked for");
    assert!(
        wait > Duration::from_millis(400),
        "but no sooner than a refresh after the last pass: {wait:?}"
    );
}

/// A settled pass over chrome through the same steps as `run`, without a window.
fn glass_pass(gui: &mut Gui, n: u32) -> Vec<egui::epaint::ClippedPrimitive> {
    gui.prepare_glass();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
        time: Some(1.0 + f64::from(n) * 0.1),
        ..Default::default()
    };
    gui.ran = Instant::now();
    let mut output = gui.ctx.run_ui(input, |ui| {
        let bar = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(300.0, 48.0));
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, egui::Color32::RED);
        crate::ui::glass::boundary(ui.painter(), vec![bar]);
        let mut shapes = Vec::new();
        crate::ui::glass::surface(
            &mut shapes,
            ui.ctx(),
            bar,
            24.0,
            crate::ui::glass::Material::Chrome,
        );
        ui.painter().extend(shapes);
    });
    output.textures_delta.clear();
    gui.note_repaint(&output);
    gui.ctx
        .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point)
}

fn has_boundary(primitives: &[egui::epaint::ClippedPrimitive]) -> bool {
    live_glass::find_boundary(primitives).is_some()
}

/// Records whether a frame ran the chain.
#[derive(Default)]
struct Counted {
    chains: u32,
    meshes: u32,
}

impl Stage for Counted {
    fn size(&self) -> (i32, i32) {
        (400, 300)
    }
    fn mesh(&mut self, _: Rect, _: &egui::epaint::Mesh) {
        self.meshes += 1;
    }
    fn targets_work(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn begin_scene(&mut self) -> Result<(), String> {
        self.chains += 1;
        Ok(())
    }
    fn end_scene(&mut self, _: bool) -> Result<Option<f32>, String> {
        Ok(None)
    }
    fn release(&mut self) {}
}

#[test]
fn live_glass_leaves_an_idle_launcher_idle() {
    crate::theme::own_palette();
    let mut gui = Gui::new();
    gui.glass = Glass::new(None);
    let mut stage = Counted::default();
    gui.glass.settle(&mut stage);
    assert!(
        gui.glass.take_changed(),
        "the targets work: live from the next pass"
    );
    for n in 0..6 {
        glass_pass(&mut gui, n);
    }
    assert_eq!(live_glass::tier(&gui.ctx), Tier::Live, "the live chain");
    assert_eq!(
        gui.repaint_in(Duration::ZERO),
        None,
        "the boundary and the glass ask for no frames"
    );
    let frame = glass_pass(&mut gui, 6);
    assert!(has_boundary(&frame));
    gui.glass.paint(&mut stage, &frame, false);
    gui.glass.settle(&mut stage);
    assert_eq!(stage.chains, 1);
    assert!(
        !gui.glass.take_changed(),
        "a chain that ran asks for no frame either"
    );
    let frame = glass_pass(&mut gui, 7);
    gui.glass.paint(&mut stage, &frame, false);
    assert_eq!(stage.chains, 1, "nothing changed, no chain");
    assert_eq!(gui.repaint_in(Duration::ZERO), None);
}

#[test]
fn a_streams_frames_lay_out_no_boundary_and_run_no_chain() {
    crate::theme::own_palette();
    let mut gui = Gui::new();
    gui.glass = Glass::new(None);
    let mut stage = Counted::default();
    gui.glass.settle(&mut stage);
    assert!(has_boundary(&glass_pass(&mut gui, 0)), "the launcher, live");
    gui.set_over_video(true);
    let frame = glass_pass(&mut gui, 1);
    assert_eq!(live_glass::tier(&gui.ctx), Tier::Baked);
    assert!(!has_boundary(&frame));
    let live_mesh = |p: &egui::epaint::ClippedPrimitive| matches!(&p.primitive, egui::epaint::Primitive::Mesh(m) if m.texture_id == LIVE_BACKDROP);
    assert!(!frame.iter().any(live_mesh), "nothing samples the chain");
    gui.glass.paint(&mut stage, &frame, true);
    assert_eq!(stage.chains, 0);
    assert_eq!(stage.meshes as usize, frame.len());
    gui.set_over_video(false);
    assert!(
        has_boundary(&glass_pass(&mut gui, 2)),
        "back on the launcher"
    );
}

/// `draw_overlay` returns early while nothing shows, so this has to come before its first return.
#[test]
fn a_streams_every_frame_says_it_is_over_video_before_anything_else() {
    let overlay = include_str!("../app/overlay.rs");
    let overlay = &overlay[overlay.find("fn draw_overlay(").expect("draw_overlay")..];
    let said = overlay
        .find("gui.set_over_video(true)")
        .expect("the stream's frames say so");
    assert!(said < overlay.find("return false").expect("the early return"));
    let launcher = include_str!("../app/launcher.rs");
    let launcher = &launcher[launcher
        .find("self.gui.set_readable(true)")
        .expect("the launcher's frame")..];
    assert!(
        launcher
            .find("self.gui.set_over_video(false)")
            .expect("the launcher's frames say so")
            < launcher.find("self.gui.run(").expect("its pass")
    );
}

/// The software decoding badge goes after a few seconds (`stream/software_badge.rs`), and with it
/// the overlay that was drawn for its sake. So `draw_overlay` and its digest go by the badge on
/// show, never by the notice, which stays for the statistics.
#[test]
fn a_badge_that_is_gone_no_longer_keeps_the_overlay_drawn() {
    let overlay = include_str!("../app/overlay.rs");
    assert!(!overlay.contains("decoder_fallback_notice"));
    let draw = &overlay[overlay.find("fn draw_overlay(").expect("draw_overlay")..];
    let skips = &draw[..draw.find("return false").expect("the early return")];
    assert!(skips.contains("let software_badge = s.software_badge().is_some();"));
    assert!(skips.contains("&& !software_badge"));
    let digest = &overlay[overlay.find("fn overlay_digest(").expect("the digest")..];
    assert!(digest.contains("s.software_badge().hash("));
    // The stream's loop takes it down, by what can be seen of the window.
    let session = include_str!("../app/session.rs");
    let call = "streaming.follow_software_badge(launcher::picture_seen(win_flags));";
    assert_eq!(session.matches(call).count(), 1);
    assert_eq!(session.matches("follow_software_badge(").count(), 1);
}

/// The closed Control Center's fade asks for frames at the open one's pace, not for the next as soon as one
/// is out: that was a hundred of them in an eighth of a second. No picture of the screen has any of it.
#[test]
fn the_closing_control_center_keeps_the_menus_pace_and_out_of_screenshots() {
    let session = include_str!("../app/session.rs");
    assert_eq!(session.matches("|| streaming.menu_turn.going()").count(), 2);
    assert_eq!(session.matches("menu_turn.overdue(").count(), 1);
    let capture = &session[session
        .find("if screenshot || agent_capture {")
        .expect("the capture")..];
    assert!(capture[..250].contains("streaming.menu_turn.is_gone();"));
    let overlay = include_str!("../app/overlay.rs");
    let draw = &overlay[overlay.find("fn draw_overlay(").expect("draw_overlay")..];
    assert!(!draw.contains("needs_redraw |= leaving"));
    // Asked in every frame: a picture or a pause may end the fade between two, and what it kept
    // would show up later.
    assert!(draw.contains("let leaving = ui::transition::leaving(&gui.ctx, s.menu_leaves());"));
    let tile = include_str!("../app/control_center/pages.rs");
    let tile = &tile[tile.find("SCREENSHOT => {").expect("the tile")..];
    let gone = tile.find("s.menu_turn.is_gone();").expect("clean");
    assert!(
        gone < tile
            .find("screenshot_after_menu = true")
            .expect("the picture")
    );
}

#[test]
fn follow_focus_scrolls_to_the_row_that_arrow_keys_reach() {
    let ctx = egui::Context::default();
    let mut last: Option<egui::Id> = None;
    let mut frame = |events: Vec<Event>| -> f32 {
        let mut offset = 0.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let out = egui::ScrollArea::vertical()
                .max_height(100.0)
                .show(ui, |ui| {
                    follow_focus(ui, &mut last);
                    for i in 0..30 {
                        let row = ui.button(format!("Row {i}"));
                        if i == 0 && !ui.ctx().memory(|m| m.focused().is_some()) {
                            row.request_focus();
                        }
                    }
                });
            offset = out.state.clamped_offset().y;
        });
        // Nothing paints here; epaint asserts (debug builds) that texture uploads are not dropped.
        output.textures_delta.clear();
        offset
    };
    frame(vec![]);
    let offset = frame(vec![]);
    assert_eq!(offset, 0.0, "the first row starts in view");
    let mut offset = offset;
    for _ in 0..25 {
        for pressed in [true, false] {
            frame(vec![Event::Key {
                key: Key::ArrowDown,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        frame(vec![]);
        offset = frame(vec![]);
    }
    assert!(
        offset > 100.0,
        "the scroll area followed focus down to row 25, offset {offset}"
    );
}

/// A header above a scrolled area (Settings' search field) taking focus leaves the rows where
/// they are: it lies inside the content's geometry once scrolled, but shows outside the area.
#[test]
fn focus_on_a_header_above_a_scrolled_area_does_not_scroll_it() {
    let ctx = egui::Context::default();
    let mut last: Option<egui::Id> = None;
    let mut frame = |n: usize, focus_header: bool| -> f32 {
        let mut offset = 0.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let header = ui.button("Search");
            if focus_header {
                header.request_focus();
            }
            let mut area = egui::ScrollArea::vertical().max_height(100.0);
            if n == 0 {
                area = area.vertical_scroll_offset(300.0);
            }
            let out = area.show(ui, |ui| {
                follow_focus(ui, &mut last);
                for i in 0..30 {
                    let _ = ui.button(format!("Row {i}"));
                }
            });
            offset = out.state.clamped_offset().y;
        });
        output.textures_delta.clear();
        offset
    };
    for n in 0..3 {
        frame(n, false);
    }
    frame(3, true);
    let mut offset = 0.0;
    for n in 4..8 {
        offset = frame(n, false);
    }
    assert_eq!(offset, 300.0, "the rows stay scrolled");
}

#[test]
fn gui_event_updates_egui_modifiers_and_clipboard_shortcuts() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(800.0, 600.0),
    };
    let mut gui = Gui::new();
    let cmd_mod = if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )) {
        SDL_KMOD_GUI
    } else {
        SDL_KMOD_CTRL
    };

    let key_event =
        |kind: SDL_EventType, key: SDL_Keycode, mods: SDL_Keymod, down: bool| -> SDL_Event {
            // SAFETY: an all-zero SDL_Event is a valid value of the C union.
            let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
            ev.r#type = kind.0;
            ev.key.key = key;
            ev.key.r#mod = mods;
            ev.key.down = down;
            ev
        };

    // Pure modifier press alone notifies egui so Shift+click and chords observe it in i.modifiers.
    gui.handle(
        &key_event(SDL_EVENT_KEY_DOWN, SDLK_LSHIFT, SDL_KMOD_SHIFT, true),
        scale,
    );
    assert!(
        gui.events
            .iter()
            .any(|e| matches!(e, Event::ModifiersChanged(m) if m.shift))
    );

    let run = |gui: &mut Gui| {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 600.0))),
            events: std::mem::take(&mut gui.events),
            ..Default::default()
        };
        let mut saw_shift = false;
        let mut saw_cmd = false;
        let mut out = gui.ctx.run_ui(input, |ui| {
            saw_shift = ui.input(|i| i.modifiers.shift);
            saw_cmd = ui.input(|i| i.modifiers.command);
        });
        out.textures_delta.clear();
        (saw_shift, saw_cmd)
    };

    assert_eq!(run(&mut gui), (true, false));

    // Ctrl+F / Ctrl+Plus / Ctrl+0 chords see command modifier active in egui input state.
    gui.handle(&key_event(SDL_EVENT_KEY_DOWN, SDLK_F, cmd_mod, true), scale);
    assert!(
        gui.events
            .iter()
            .any(|e| matches!(e, Event::ModifiersChanged(m) if m.command))
    );
    assert_eq!(run(&mut gui), (false, true));

    // Clipboard Cut/Copy variants (Cmd+X, Shift+Delete, Ctrl+Insert) reach events directly.
    gui.handle(&key_event(SDL_EVENT_KEY_DOWN, SDLK_X, cmd_mod, true), scale);
    assert!(gui.events.iter().any(|e| matches!(e, Event::Cut)));
    gui.events.clear();

    gui.handle(
        &key_event(SDL_EVENT_KEY_DOWN, SDLK_DELETE, SDL_KMOD_SHIFT, true),
        scale,
    );
    assert!(gui.events.iter().any(|e| matches!(e, Event::Cut)));
    gui.events.clear();

    gui.handle(
        &key_event(SDL_EVENT_KEY_DOWN, SDLK_INSERT, SDL_KMOD_CTRL, true),
        scale,
    );
    assert!(gui.events.iter().any(|e| matches!(e, Event::Copy)));
    gui.events.clear();

    // Window focus loss resets stale modifiers.
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut lost: SDL_Event = unsafe { std::mem::zeroed() };
    lost.r#type = SDL_EVENT_WINDOW_FOCUS_LOST.0;
    gui.handle(&lost, scale);
    assert!(
        gui.events
            .iter()
            .any(|e| matches!(e, Event::ModifiersChanged(m) if *m == Modifiers::NONE))
    );
    assert_eq!(run(&mut gui), (false, false));
}

#[test]
fn ime_preedit_and_commit_flow_through_gui_events() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    let preedit = CString::new("nihao").unwrap();
    // SAFETY: zeroed union populated with valid SDL_EVENT_TEXT_EDITING fields.
    let mut edit: SDL_Event = unsafe { std::mem::zeroed() };
    edit.r#type = SDL_EVENT_TEXT_EDITING.0;
    edit.edit.text = preedit.as_ptr();
    edit.edit.start = 0;
    edit.edit.length = 2;
    assert!(gui.handle(&edit, scale));
    assert_eq!(
        gui.events,
        vec![Event::Ime(egui::ImeEvent::Preedit {
            text: "nihao".into(),
            active_range_chars: Some(0..2),
        })]
    );
    gui.events.clear();

    let committed = CString::new("你好").unwrap();
    // SAFETY: zeroed union populated with valid SDL_EVENT_TEXT_INPUT fields.
    let mut text_ev: SDL_Event = unsafe { std::mem::zeroed() };
    text_ev.r#type = SDL_EVENT_TEXT_INPUT.0;
    text_ev.text.text = committed.as_ptr();
    assert!(gui.handle(&text_ev, scale));
    assert_eq!(
        gui.events,
        vec![Event::Ime(egui::ImeEvent::Commit("你好".into()))]
    );
    gui.events.clear();

    let plain = CString::new("a").unwrap();
    text_ev.text.text = plain.as_ptr();
    assert!(gui.handle(&text_ev, scale));
    assert_eq!(gui.events, vec![Event::Text("a".into())]);
}

#[test]
fn numpad_digits_map_to_egui_digit_keys() {
    let pairs = [
        (SDLK_KP_0, Key::Num0),
        (SDLK_KP_1, Key::Num1),
        (SDLK_KP_2, Key::Num2),
        (SDLK_KP_3, Key::Num3),
        (SDLK_KP_4, Key::Num4),
        (SDLK_KP_5, Key::Num5),
        (SDLK_KP_6, Key::Num6),
        (SDLK_KP_7, Key::Num7),
        (SDLK_KP_8, Key::Num8),
        (SDLK_KP_9, Key::Num9),
    ];
    for (sdl_key, egui_key) in pairs {
        assert_eq!(key_of(sdl_key), Some(egui_key), "keypad {}", sdl_key.0);
    }
}

#[test]
fn real_sdl3_touch_event_order_scrolls_smoothly_without_jumping_or_duplicate_pointer_gone() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    scroll_page(&mut gui, 0.0);

    // Simulate a real mouse hover near the top first.
    // SAFETY: zeroed SDL_Event populated for non-touch mouse motion.
    let mut mouse: SDL_Event = unsafe { std::mem::zeroed() };
    mouse.r#type = SDL_EVENT_MOUSE_MOTION.0;
    mouse.motion.which = SDL_MouseID(1);
    mouse.motion.x = 200.0;
    mouse.motion.y = 20.0;
    gui.handle(&mouse, scale);
    scroll_page(&mut gui, 0.05);

    // Real SDL3 touch-down order (`SDL_touch.c`): MOUSE_MOTION(TOUCH) -> MOUSE_BUTTON_DOWN(TOUCH) -> FINGER_DOWN.
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 260.0, false),
        scale,
    );
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 260.0, true),
        scale,
    );
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_DOWN, 1, 0.5, 260.0 / 300.0),
        scale,
    );
    let (clamped_clear, raw_clear, _) = scroll_page_raw(&mut gui, 0.10);
    assert_eq!(clamped_clear, 0.0);
    assert!(
        raw_clear >= -1.0,
        "clear pass must not rubber-band past top (raw={raw_clear})"
    );
    let (clamped_press, raw_press, _) = scroll_page_raw(&mut gui, 0.11);
    assert_eq!(clamped_press, 0.0);
    assert!(
        raw_press >= -1.0,
        "touch-down pass must not rubber-band past top (raw={raw_press})"
    );

    // Drag upward by 140px in real SDL3 order: MOUSE_MOTION(TOUCH) -> FINGER_MOTION.
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 120.0, false),
        scale,
    );
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_MOTION, 1, 0.5, 120.0 / 300.0),
        scale,
    );
    let (after_drag, _) = scroll_page(&mut gui, 0.16);
    assert!(
        after_drag > 100.0,
        "real SDL3 drag should scroll down cleanly (offset={after_drag})"
    );

    // Real SDL3 touch-up order: MOUSE_BUTTON_UP(TOUCH) -> FINGER_UP.
    gui.handle(
        &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 120.0, false),
        scale,
    );
    gui.handle(
        &finger_event(SDL_EVENT_FINGER_UP, 1, 0.5, 120.0 / 300.0),
        scale,
    );
    let release_events = gui.take_events();
    let gone_count = release_events
        .iter()
        .filter(|e| matches!(e, Event::PointerGone))
        .count();
    assert_eq!(
        gone_count, 1,
        "must emit exactly one PointerGone in real SDL3 release order: {release_events:?}"
    );
}

#[test]
fn real_mouse_still_works_after_stranded_finger_down() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    // Simulate a finger press whose release was routed away by a mode switch.
    gui.handle(&finger_event(SDL_EVENT_FINGER_DOWN, 9, 0.5, 0.5), scale);
    let _ = gui.take_events();

    // Real hardware mouse motion must never stay blocked.
    // SAFETY: zeroed SDL_Event populated for non-touch mouse motion.
    let mut mouse: SDL_Event = unsafe { std::mem::zeroed() };
    mouse.r#type = SDL_EVENT_MOUSE_MOTION.0;
    mouse.motion.which = SDL_MouseID(1);
    mouse.motion.x = 123.0;
    mouse.motion.y = 45.0;
    assert!(gui.handle(&mouse, scale));
    let events = gui.take_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::PointerMoved(p) if *p == Pos2::new(123.0, 45.0))),
        "real mouse motion must recover after stranded finger: {events:?}"
    );
}

/// iPhone Duo: a fold can lose a finger's release, and SDL then makes no mouse of any later finger.
#[test]
fn a_finger_taps_after_a_fold_lost_the_release_of_another_on_a_duo() {
    use nightjar_desktop_ui::ui::safe_area::{Duo, MobileContext, set_mobile_context};
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    for duo in [true, false] {
        let mut gui = Gui::new();
        set_mobile_context(
            &gui.ctx,
            MobileContext {
                touch_device: true,
                duo: duo.then(Duo::default),
                ..MobileContext::default()
            },
        );
        gui.prime_touch(true);
        scroll_page(&mut gui, 0.0);
        scroll_page(&mut gui, 0.05);
        for tap in 0..2 {
            let start = 1.0 + tap as f64;
            let mut clicks = 0;
            gui.handle(
                &finger_event(SDL_EVENT_FINGER_DOWN, 2 + tap as u64, 0.25, 0.15),
                scale,
            );
            for n in 0..3 {
                clicks += u32::from(scroll_page(&mut gui, start + 0.02 * n as f64).1);
            }
            gui.handle(
                &finger_event(SDL_EVENT_FINGER_UP, 2 + tap as u64, 0.25, 0.15),
                scale,
            );
            for n in 3..6 {
                clicks += u32::from(scroll_page(&mut gui, start + 0.02 * n as f64).1);
            }
            assert_eq!(clicks, u32::from(duo), "tap {tap}, on a Duo: {duo}");
        }
    }
}

/// iPhone Duo: a finger that only holds the phone, as while folding it, does not stop another's taps.
#[test]
fn a_finger_taps_beside_one_that_rests_on_a_duo() {
    use nightjar_desktop_ui::ui::safe_area::{Duo, MobileContext, set_mobile_context};
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    for (duo, rested, taps) in [
        (true, true, true),
        (true, false, false),
        (false, true, false),
    ] {
        let mut gui = Gui::new();
        set_mobile_context(
            &gui.ctx,
            MobileContext {
                touch_device: true,
                duo: duo.then(Duo::default),
                ..MobileContext::default()
            },
        );
        gui.prime_touch(true);
        scroll_page(&mut gui, 0.0);
        scroll_page(&mut gui, 0.05);
        // The first finger, low on the page, and the mouse SDL makes of it.
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 250.0, false),
            scale,
        );
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 250.0, true),
            scale,
        );
        gui.handle(
            &finger_event(SDL_EVENT_FINGER_DOWN, 1, 0.5, 250.0 / 300.0),
            scale,
        );
        scroll_page(&mut gui, 0.1);
        scroll_page(&mut gui, 0.15);
        if rested {
            let (at, since) = gui.resting.expect("the first finger");
            gui.resting = Some((at, since - Duration::from_secs(1)));
        }
        // Two taps of another finger on the button: SDL makes no mouse of them.
        for tap in 0..2 {
            let start = 2.0 + f64::from(tap);
            gui.handle(&finger_event(SDL_EVENT_FINGER_DOWN, 2, 0.25, 0.15), scale);
            let mut clicks = 0;
            for n in 0..3 {
                clicks += u32::from(scroll_page(&mut gui, start + 0.02 * f64::from(n)).1);
            }
            assert_eq!(clicks, 0, "no click before the finger lifts");
            gui.handle(&finger_event(SDL_EVENT_FINGER_UP, 2, 0.25, 0.15), scale);
            for n in 3..6 {
                let (offset, clicked) = scroll_page(&mut gui, start + 0.02 * f64::from(n));
                assert_eq!(offset, 0.0, "the page stays");
                clicks += u32::from(clicked);
            }
            assert_eq!(
                clicks,
                u32::from(taps),
                "tap {tap}, on a Duo: {duo}, rested: {rested}"
            );
        }
        // The first finger lifts: nothing clicks, and the next single finger taps as ever.
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 250.0, false),
            scale,
        );
        gui.handle(
            &finger_event(SDL_EVENT_FINGER_UP, 1, 0.5, 250.0 / 300.0),
            scale,
        );
        assert!(!scroll_page(&mut gui, 5.0).1);
        scroll_page(&mut gui, 5.05);
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, 45.0, false),
            scale,
        );
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 100.0, 45.0, true),
            scale,
        );
        gui.handle(&finger_event(SDL_EVENT_FINGER_DOWN, 3, 0.25, 0.15), scale);
        scroll_page(&mut gui, 5.1);
        scroll_page(&mut gui, 5.15);
        gui.handle(
            &touch_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 100.0, 45.0, false),
            scale,
        );
        gui.handle(&finger_event(SDL_EVENT_FINGER_UP, 3, 0.25, 0.15), scale);
        assert!(scroll_page(&mut gui, 5.2).1, "one finger alone");
    }
}

/// The launcher offers the Interface sizes over 250 % by the window's size, which `run` passes on, and
/// the stream's overlay measures the same window (nightjar#442). SDL's dummy driver needs no display.
#[cfg(not(target_vendor = "apple"))] // There SDL starts its video on the process's main thread only.
#[test]
fn the_windows_real_size_decides_on_the_large_interface_sizes() {
    use crate::sdl;
    use nightjar_desktop_ui::ui::viewport_scale::offers;
    let _guard = sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: this test owns SDL's video and everything it makes, on one thread.
    unsafe {
        // Over whatever SDL_VIDEO_DRIVER says where the tests run.
        assert!(SDL_SetHintWithPriority(
            SDL_HINT_VIDEO_DRIVER,
            c"dummy".as_ptr(),
            SDL_HINT_OVERRIDE
        ));
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", sdl::error());
        for (w, h, largest) in [(3840, 2160, 400), (2560, 1440, 300), (1280, 800, 250)] {
            let window = SDL_CreateWindow(c"Size test".as_ptr(), w, h, SDL_WINDOW_HIDDEN);
            assert!(!window.is_null(), "{}", sdl::error());
            let renderer = SDL_CreateRenderer(window, c"software".as_ptr());
            assert!(!renderer.is_null(), "{}", sdl::error());
            let mut gui = Gui::new();
            // Again at the large size: what the window has room for doesn't depend on the size shown.
            for _ in 0..3 {
                let mut size = None;
                gui.run(window, renderer, |ui| {
                    size = ui.input(|i| i.viewport().inner_rect.map(|rect| rect.size()));
                })
                .textures_delta
                .clear();
                assert_eq!(size, Some(Vec2::new(w as f32, h as f32)));
                for step in [300, 400] {
                    assert_eq!(offers(step, size), step <= largest, "{step} % in {w}x{h}");
                }
                assert_eq!(
                    gui.follow_overlay_zoom(window, 400, None),
                    largest as f32 / 100.0,
                    "the overlay in {w}x{h}"
                );
            }
            SDL_DestroyRenderer(renderer);
            SDL_DestroyWindow(window);
        }
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

/// A swipe on the Siri Remote pressed keys of the open PC keyboard, or closed it.
#[test]
fn a_finger_on_a_trackpad_or_the_remote_is_none_on_the_screen() {
    for os in ["macos", "tvos"] {
        assert!(is_pad(os, SDL_TOUCH_DEVICE_INDIRECT_ABSOLUTE), "{os}");
        assert!(is_pad(os, SDL_TOUCH_DEVICE_INDIRECT_RELATIVE), "{os}");
        assert!(!is_pad(os, SDL_TOUCH_DEVICE_DIRECT), "{os}");
    }
    for os in ["ios", "windows", "linux"] {
        assert!(!is_pad(os, SDL_TOUCH_DEVICE_INDIRECT_RELATIVE), "{os}");
    }
}

/// Ordinary mouse event as Gamescope's default `TouchClickMode::Left` (and a trackpad or real
/// mouse) sends it (`which != SDL_TOUCH_MOUSEID`, no `SDL_EVENT_FINGER_*`).
fn plain_mouse(kind: SDL_EventType, x: f32, y: f32, down: bool) -> SDL_Event {
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = kind.0;
    match kind {
        SDL_EVENT_MOUSE_MOTION => {
            event.motion.which = SDL_MouseID(0);
            event.motion.x = x;
            event.motion.y = y;
            event.motion.state = SDL_MouseButtonFlags(if down { 1 } else { 0 });
        }
        _ => {
            event.button.which = SDL_MouseID(0);
            event.button.button = SDL_BUTTON_LEFT as u8;
            event.button.down = down;
            event.button.x = x;
            event.button.y = y;
        }
    }
    event
}

/// Regression test for nightjar#553 (Steam Deck Gaming Mode, default Gamescope
/// `TouchClickMode::Left`): touches arrive as ordinary mouse warp + left button events with zero
/// `SDL_EVENT_FINGER_*` events. Pages and lists must scroll smoothly on drag, never snap/jump on
/// consecutive swipes or after a mouse/trackpad hover, tap to click, and never click at drag end.
#[test]
fn gamescope_mouse_emulated_touch_scrolls_taps_and_never_jumps() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    gui.set_gamescope_touch_mouse(true);
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);

    // 1. Trackpad/mouse hovers near the top of the window (y = 20).
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 20.0, false),
        scale,
    );
    scroll_page_raw(&mut gui, 0.10);
    assert_eq!(
        gui.ctx.input(|i| i.pointer.latest_pos()),
        Some(Pos2::new(200.0, 20.0))
    );

    // 2. Finger touches near the bottom (y = 260) in Gamescope TouchClickMode::Left:
    //    wlserver_mousewarp + wlserver_mousebutton(BTN_LEFT, true) in the same batch.
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 260.0, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 260.0, true),
        scale,
    );
    // Clear pass + deferred press pass must not rubber-band past top.
    let (_, raw1, _) = scroll_page_raw(&mut gui, 0.12);
    let (_, raw2, _) = scroll_page_raw(&mut gui, 0.13);
    assert!(raw1 >= -0.5, "clear pass must not rubber-band: raw1={raw1}");
    assert!(raw2 >= -0.5, "press pass must not rubber-band: raw2={raw2}");

    // 3. Finger drags upward from y = 260 to y = 60 and lifts over the button area.
    for (i, y) in [180.0, 120.0, 60.0].into_iter().enumerate() {
        gui.handle(&plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, y, true), scale);
        scroll_page_raw(&mut gui, 0.18 + i as f64 * 0.05);
    }
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 60.0, false),
        scale,
    );
    let (after_first, _, clicked) = scroll_page_raw(&mut gui, 0.35);
    assert!(
        after_first > 100.0,
        "Gamescope touch drag must scroll down: {after_first}"
    );
    assert!(!clicked, "drag ending over the page must not click");
    assert_eq!(
        gui.ctx.input(|i| i.pointer.latest_pos()),
        None,
        "Gamescope touch release must clear latest_pos"
    );

    // 4. Consecutive swipe: settle coasting, touch down at y = 260 again -> zero backwards jump.
    let (settled, _, _) = scroll_page_raw(&mut gui, 2.0);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 260.0, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 260.0, true),
        scale,
    );
    let (on_second_down, raw_second, _) = scroll_page_raw(&mut gui, 2.05);
    assert!(
        (on_second_down - settled).abs() < 1.0 && raw_second >= 0.0,
        "second swipe must not jump backwards: settled={settled}, now={on_second_down}, raw={raw_second}"
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 260.0, false),
        scale,
    );
    scroll_page_raw(&mut gui, 2.10);

    // 5. Scroll back to top and tap the button: a short tap clicks once.
    let mut gui = Gui::new();
    gui.prime_touch(true);
    gui.set_gamescope_touch_mouse(true);
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, 40.0, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 100.0, 40.0, true),
        scale,
    );
    let (_, _, clicked_down) = scroll_page_raw(&mut gui, 0.10);
    assert!(!clicked_down);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 100.0, 40.0, false),
        scale,
    );
    let (_, _, clicked_up) = scroll_page_raw(&mut gui, 0.15);
    assert!(clicked_up, "a finger tap on a row clicks it");
    assert_eq!(gui.ctx.input(|i| i.pointer.latest_pos()), None);

    // 6. Drag starting and ending over the same tall button scrolls and does NOT click it.
    let mut gui = Gui::new();
    gui.prime_touch(true);
    gui.set_gamescope_touch_mouse(true);
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, 70.0, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 100.0, 70.0, true),
        scale,
    );
    scroll_page_raw(&mut gui, 0.10);
    for (i, y) in [50.0, 30.0, 10.0].into_iter().enumerate() {
        gui.handle(&plain_mouse(SDL_EVENT_MOUSE_MOTION, 100.0, y, true), scale);
        scroll_page_raw(&mut gui, 0.15 + i as f64 * 0.05);
    }
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 100.0, 10.0, false),
        scale,
    );
    let (offset, _, clicked) = scroll_page_raw(&mut gui, 0.35);
    assert!(offset > 40.0, "drag over button scrolled: {offset}");
    assert!(!clicked, "drag ending over button must not click it");
}

/// In Gamescope, drop-down menus (`ComboBox`) scroll on finger drag without selecting an item,
/// and a tap selects the tapped item. Real mouse / trackpad hover + click and slider drags keep
/// working without losing hover.
#[test]
fn gamescope_dropdown_scrolls_and_trackpad_hover_and_slider_stay_intact() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    gui.prime_touch(true);
    gui.set_gamescope_touch_mouse(true);

    let mut chosen = 0usize;
    let mut slider_val = 50.0f32;
    let mut combo_rect = Rect::NOTHING;
    let mut slider_rect = Rect::NOTHING;
    let mut popup_open = false;

    let run = |gui: &mut Gui,
               time: f64,
               chosen: &mut usize,
               slider_val: &mut f32,
               combo_rect: &mut Rect,
               slider_rect: &mut Rect,
               popup_open: &mut bool| {
        let events = gui.take_events();
        gui.ctx
            .run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let combo = egui::ComboBox::from_id_salt("deck-combo")
                        .height(140.0)
                        .selected_text(format!("Option {}", *chosen))
                        .show_ui(ui, |ui| {
                            for i in 0..25 {
                                ui.selectable_value(chosen, i, format!("Option {i}"));
                            }
                        });
                    *combo_rect = combo.response.rect;
                    *popup_open = combo.inner.is_some();
                    *slider_rect = ui.add(egui::Slider::new(slider_val, 0.0..=100.0)).rect;
                },
            )
            .textures_delta
            .clear();
        gui.promote_deferred_events();
    };

    run(
        &mut gui,
        0.0,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    run(
        &mut gui,
        0.05,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );

    // Tap the combo box to open its drop-down menu.
    let c = combo_rect.center();
    gui.handle(&plain_mouse(SDL_EVENT_MOUSE_MOTION, c.x, c.y, false), scale);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, c.x, c.y, true),
        scale,
    );
    run(
        &mut gui,
        0.10,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, c.x, c.y, false),
        scale,
    );
    run(
        &mut gui,
        0.15,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    run(
        &mut gui,
        0.20,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    assert!(popup_open, "tapping combo box opens drop-down menu");

    // Drag inside the drop-down menu: scrolls the list without picking an option or closing it.
    let list_x = combo_rect.center().x;
    let start_y = combo_rect.bottom() + 100.0;
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, list_x, start_y, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, list_x, start_y, true),
        scale,
    );
    run(
        &mut gui,
        0.25,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    for (i, dy) in [25.0, 50.0, 75.0].into_iter().enumerate() {
        gui.handle(
            &plain_mouse(SDL_EVENT_MOUSE_MOTION, list_x, start_y - dy, true),
            scale,
        );
        run(
            &mut gui,
            0.30 + i as f64 * 0.04,
            &mut chosen,
            &mut slider_val,
            &mut combo_rect,
            &mut slider_rect,
            &mut popup_open,
        );
    }
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, list_x, start_y - 75.0, false),
        scale,
    );
    run(
        &mut gui,
        0.45,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    assert!(popup_open, "dragging drop-down list must keep it open");
    assert_eq!(
        chosen, 0,
        "dragging drop-down list must not select an option"
    );

    // Tap an item in the scrolled drop-down list: picks a non-zero option and closes it.
    let tap_y = combo_rect.bottom() + 50.0;
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, list_x, tap_y, false),
        scale,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, list_x, tap_y, true),
        scale,
    );
    run(
        &mut gui,
        0.55,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, list_x, tap_y, false),
        scale,
    );
    run(
        &mut gui,
        0.60,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    run(
        &mut gui,
        0.65,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    assert!(!popup_open, "tapping an item closes the drop-down");
    assert!(
        chosen > 0,
        "tapping after scrolling picked a scrolled item: {chosen}"
    );

    // Trackpad / real mouse: smooth hover to slider, drag slider, release keeps hover intact.
    let s = slider_rect.center();
    gui.handle(&plain_mouse(SDL_EVENT_MOUSE_MOTION, s.x, s.y, false), scale);
    run(
        &mut gui,
        0.80,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, s.x, s.y, true),
        scale,
    );
    run(
        &mut gui,
        0.85,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, s.x + 30.0, s.y, true),
        scale,
    );
    run(
        &mut gui,
        0.90,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, s.x + 30.0, s.y, false),
        scale,
    );
    run(
        &mut gui,
        0.95,
        &mut chosen,
        &mut slider_val,
        &mut combo_rect,
        &mut slider_rect,
        &mut popup_open,
    );
    assert!(slider_val > 55.0, "slider dragged smoothly: {slider_val}");
    assert_eq!(
        gui.ctx.input(|i| i.pointer.latest_pos()),
        Some(Pos2::new(s.x + 30.0, s.y)),
        "trackpad / real mouse release keeps hover position intact"
    );
}

/// Without Gamescope or a touchscreen, a real mouse keeps ordinary desktop behavior (no
/// drag-to-scroll on plain mouse drags).
#[test]
fn desktop_mouse_without_gamescope_does_not_drag_scroll() {
    let scale = Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: Vec2::new(400.0, 300.0),
    };
    let mut gui = Gui::new();
    scroll_page_raw(&mut gui, 0.0);
    scroll_page_raw(&mut gui, 0.05);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 200.0, false),
        scale,
    );
    scroll_page_raw(&mut gui, 0.10);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, 200.0, 200.0, true),
        scale,
    );
    scroll_page_raw(&mut gui, 0.15);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_MOTION, 200.0, 80.0, true),
        scale,
    );
    scroll_page_raw(&mut gui, 0.20);
    gui.handle(
        &plain_mouse(SDL_EVENT_MOUSE_BUTTON_UP, 200.0, 80.0, false),
        scale,
    );
    let (offset, _, _) = scroll_page_raw(&mut gui, 0.25);
    assert_eq!(offset, 0.0, "plain desktop mouse must not drag-scroll");
}
