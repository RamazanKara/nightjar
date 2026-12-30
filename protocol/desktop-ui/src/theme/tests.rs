use super::*;
use crate::theme::obsidian_ruby as ob;

/// The moon fill and thumb stand where egui's own hit area does: equal ratios for bitrate.
#[test]
fn a_rail_places_its_thumb_by_the_scale_it_runs_in() {
    assert_eq!(rail_position(150.0, 100.0, 200.0, false), 0.5);
    assert!((rail_position(1000.0, 100.0, 10_000.0, true) - 0.5).abs() < 1e-5);
    assert_eq!(rail_position(50.0, 100.0, 200.0, true), 0.0);
    assert_eq!(rail_position(900.0, 100.0, 200.0, false), 1.0);
    // A range from zero cannot run in ratios, and an empty one has nowhere to go.
    assert_eq!(rail_position(5.0, 0.0, 10.0, true), 0.5);
    assert_eq!(rail_position(5.0, 5.0, 5.0, false), 0.0);
}

/// The rail's ruby starts with the first step: at the lowest value none stands beside the thumb.
#[test]
fn a_rail_at_its_lowest_value_has_no_fill() {
    let bar = egui::Rect::from_min_max(egui::pos2(10.0, 0.0), egui::pos2(210.0, 8.0));
    assert_eq!(filled_rail(bar, 29.0, 0.0), None);
    let some = filled_rail(bar, 110.0, 0.5).expect("a fill up to the thumb");
    assert_eq!((some.left(), some.right()), (10.0, 110.0));
}

/// nightjar#61: the value floats over the thumb while it moves, then goes.
#[test]
fn a_slider_shows_its_value_while_it_moves() {
    assert!(value_floats(true, false, None), "a drag shows it");
    assert!(value_floats(false, true, Some(0.0)), "a key step shows it");
    assert!(value_floats(false, true, Some(VALUE_AFTER_KEY - 0.1)));
    assert!(
        !value_floats(false, true, Some(VALUE_AFTER_KEY)),
        "and it goes after a while"
    );
    assert!(
        !value_floats(false, false, Some(0.1)),
        "or once the focus leaves"
    );
    assert!(
        !value_floats(false, true, None),
        "focus alone does not show it"
    );
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
    let rect = value_rect(egui::pos2(200.0, 100.0), egui::vec2(60.0, 14.0), screen);
    assert!(
        rect.bottom() < 100.0 - t::SIZE_SLIDER_THUMB / 2.0,
        "above the thumb, clear of the finger on it"
    );
    assert_eq!(rect.center().x, 200.0);
    let edge = value_rect(egui::pos2(395.0, 100.0), egui::vec2(60.0, 14.0), screen);
    assert!(
        screen.contains_rect(edge),
        "a thumb at the edge keeps its value on screen"
    );
    assert_eq!(percent(55.0), "55%");
    assert_eq!(mbps_text(20.0), "20.0 Mbps");
    assert_eq!(mbps_text(2.5), "2.5 Mbps");
}

/// The text a headless frame with one slider at `value` draws, after `events`.
fn slider_frame(
    ctx: &egui::Context,
    value: &mut f64,
    time: f64,
    events: Vec<egui::Event>,
) -> (Vec<String>, egui::Rect) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 200.0),
        )),
        time: Some(time),
        events,
        ..Default::default()
    };
    let mut rail = egui::Rect::NOTHING;
    let mut output = ctx.run_ui(input, |ui| {
        ui.add_space(60.0);
        rail = slider(
            ui,
            value,
            0.0..=100.0,
            1.0,
            |v| format!("{v:.0} units"),
            |rail| rail,
            |field| field,
        )
        .rect;
    });
    output.textures_delta.clear();
    let mut drawn = Vec::new();
    for clipped in &output.shapes {
        if let egui::Shape::Text(text) = &clipped.shape {
            drawn.push(text.galley.text().to_owned());
        }
    }
    (drawn, rail)
}

#[test]
fn a_slider_in_a_narrow_row_keeps_its_field_inside_the_row() {
    // The Control Center's slider card leaves a rail far less than 150: the field still ends in the row.
    let ctx = egui::Context::default();
    let mut value = 20.0;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(180.0, 120.0),
        )),
        ..Default::default()
    };
    let (mut drawn, mut row) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
    let mut output = ctx.run_ui(input, |ui| {
        row = ui.max_rect();
        drawn = slider(
            ui,
            &mut value,
            0.0..=100.0,
            1.0,
            |v| format!("{v:.0} units"),
            |rail| rail,
            |field| field,
        )
        .rect;
    });
    output.textures_delta.clear();
    assert!(
        drawn.right() <= row.right(),
        "the slider and its field reach {} in a row ending at {}",
        drawn.right(),
        row.right()
    );
}

#[test]
fn dragging_a_slider_floats_its_value_and_letting_go_hides_it() {
    let ctx = egui::Context::default();
    let mut value = 20.0;
    let _ = slider_frame(&ctx, &mut value, 1.0, Vec::new());
    let (drawn, rail) = slider_frame(&ctx, &mut value, 1.1, Vec::new());
    assert!(
        !drawn.iter().any(|t| t.ends_with("units")),
        "at rest only the field shows it: {drawn:?}"
    );
    let start = egui::pos2(rail.left() + 30.0, rail.center().y);
    let held = egui::pos2(rail.left() + 90.0, rail.center().y);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    slider_frame(
        &ctx,
        &mut value,
        1.2,
        vec![egui::Event::PointerMoved(start), button(start, true)],
    );
    let (drawn, _) = slider_frame(&ctx, &mut value, 1.3, vec![egui::Event::PointerMoved(held)]);
    let shown = format!("{value:.0} units");
    assert!(
        drawn.contains(&shown),
        "the value floats while dragged: {shown} in {drawn:?}"
    );
    slider_frame(&ctx, &mut value, 1.4, vec![button(held, false)]);
    let (drawn, _) = slider_frame(&ctx, &mut value, 1.5, Vec::new());
    assert!(!drawn.contains(&shown), "and goes when let go: {drawn:?}");
}

/// A button, a stepped number field and a button in one column, in a headless egui context.
struct Column {
    ctx: egui::Context,
    value: u32,
    time: f64,
    ids: [egui::Id; 3],
    /// Whether the field reported a change in the frame that carried the last key.
    changed: bool,
}

impl Column {
    fn new(value: u32) -> Self {
        let mut column = Self {
            ctx: egui::Context::default(),
            value,
            time: 1.0,
            ids: [egui::Id::NULL; 3],
            changed: false,
        };
        column.frame(Vec::new());
        column.frame(Vec::new());
        column
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> bool {
        self.time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300.0, 300.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (value, ids) = (&mut self.value, &mut self.ids);
        let mut changed = false;
        let mut output = self.ctx.run_ui(input, |ui| {
            ids[0] = ui.button("above").id;
            let field = step_value(ui, value, 1000..=5000, 500.0, |d| d.suffix(" kbps"));
            (ids[1], changed) = (field.id, field.changed());
            ids[2] = ui.button("below").id;
        });
        output.textures_delta.clear();
        changed
    }

    fn press(&mut self, key: egui::Key) {
        self.changed = self.frame(crate::gui::tap(key).to_vec());
        self.frame(Vec::new());
    }

    fn focus_field(&mut self) {
        let field = self.ids[1];
        self.ctx.memory_mut(|m| m.request_focus(field));
        self.frame(Vec::new());
        self.frame(Vec::new());
        assert_eq!(self.ctx.memory(|m| m.focused()), Some(field));
    }

    fn focused(&self) -> Option<egui::Id> {
        self.ctx.memory(|m| m.focused())
    }
}

#[test]
fn up_and_down_leave_a_number_field_without_changing_it() {
    let mut column = Column::new(3000);
    column.focus_field();
    column.press(egui::Key::ArrowDown);
    assert_eq!(
        column.focused(),
        Some(column.ids[2]),
        "Down moves to the row below"
    );
    assert_eq!(column.value, 3000, "Down does not step the field");
    column.focus_field();
    column.press(egui::Key::ArrowUp);
    assert_eq!(
        column.focused(),
        Some(column.ids[0]),
        "Up moves to the row above"
    );
    assert_eq!(column.value, 3000, "Up does not step the field");
}

#[test]
fn left_and_right_step_a_number_field_inside_its_range() {
    let mut column = Column::new(4500);
    column.focus_field();
    column.press(egui::Key::ArrowRight);
    assert_eq!(column.value, 5000);
    assert!(
        column.changed,
        "a step is reported as a change, so callers write it back"
    );
    column.press(egui::Key::ArrowRight);
    assert_eq!(column.value, 5000, "the top of the range holds");
    assert!(
        !column.changed,
        "holding at the top of the range is no change"
    );
    assert_eq!(
        column.focused(),
        Some(column.ids[1]),
        "Right keeps the field focused"
    );
    column.press(egui::Key::ArrowLeft);
    column.press(egui::Key::ArrowLeft);
    assert_eq!(column.value, 4000);
    assert_eq!(
        column.focused(),
        Some(column.ids[1]),
        "Left keeps the field focused"
    );
    for _ in 0..10 {
        column.press(egui::Key::ArrowLeft);
    }
    assert_eq!(column.value, 1000, "the bottom of the range holds");
}

/// Typing into the field gives Left and Right back to the caret, so they neither step the value
/// nor clobber the typed text; once focus leaves and comes back they step again.
#[test]
fn left_and_right_move_the_caret_once_the_user_types() {
    let mut column = Column::new(2000);
    column.focus_field();
    column.frame(vec![egui::Event::Text("5".into())]);
    column.frame(Vec::new());
    let typed = column.value;
    assert!(typed >= 2000, "room for Left to step: {typed}");
    column.press(egui::Key::ArrowLeft);
    column.press(egui::Key::ArrowLeft);
    assert_eq!(column.value, typed, "Left does not step while typing");
    assert_eq!(column.focused(), Some(column.ids[1]));
    column.press(egui::Key::ArrowDown);
    assert_eq!(
        column.focused(),
        Some(column.ids[2]),
        "Down still leaves the field"
    );
    column.focus_field();
    let before = column.value;
    column.press(egui::Key::ArrowLeft);
    assert_eq!(
        column.value,
        (before - 500).max(1000),
        "back on the field, Left steps again"
    );
}

fn luminance(c: Color32) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio of two colours, 1 to 21.
fn contrast(a: Color32, b: Color32) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn color(look: Look, role: Role) -> Color32 {
    palette(look)[usize::from(role.0)]
}

const GROUNDS: [Role; 4] = [NIGHT, SURFACE, SURFACE_HIGH, SURFACE_HIGHEST];

/// Every look and the contrast its text needs: WCAG AA, 7:1 in high contrast.
const LOOKS: [(Look, f64); 4] = [
    (Look::Night, 4.5),
    (Look::Day, 4.5),
    (Look::Oled, 4.5),
    (Look::HighContrast, 7.0),
];

#[test]
fn text_meets_wcag_aa_in_every_look_and_seven_to_one_in_high_contrast() {
    for (look, floor) in LOOKS {
        for text in [
            ON_SURFACE,
            ON_SURFACE_VARIANT,
            OUTLINE,
            ACCENT_TEXT,
            ERROR,
            OK,
            WARN,
        ] {
            for ground in GROUNDS {
                let ratio = contrast(color(look, text), color(look, ground));
                assert!(
                    ratio >= floor,
                    "{look:?}: text {text:?} on {ground:?} is {ratio:.2}:1, wants {floor}"
                );
            }
        }
        let on_moon = contrast(color(look, ON_MOON), color(look, MOON));
        assert!(
            on_moon >= floor,
            "{look:?}: button text on ruby is {on_moon:.2}:1"
        );
        let on_container = contrast(color(look, ON_MOON_CONTAINER), color(look, MOON_CONTAINER));
        assert!(
            on_container >= floor,
            "{look:?}: text on a selection is {on_container:.2}:1"
        );
        let on_error = contrast(
            color(look, ON_ERROR_CONTAINER),
            color(look, ERROR_CONTAINER),
        );
        assert!(
            on_error >= floor,
            "{look:?}: text on a failure is {on_error:.2}:1"
        );
    }
}

#[test]
fn the_theme_picks_the_look_and_high_contrast_wins() {
    use crate::config::Theme;
    for system_light in [false, true] {
        assert_eq!(
            Look::of(Theme::Dark, system_light, false),
            Look::Night,
            "Dark whatever the system says"
        );
        assert_eq!(
            Look::of(Theme::Oled, system_light, false),
            Look::Oled,
            "OLED black whatever the system says"
        );
        for theme in Theme::ALL {
            assert_eq!(
                Look::of(theme, system_light, true),
                Look::HighContrast,
                "{theme:?}: high contrast wins"
            );
        }
    }
    assert_eq!(
        Look::of(Theme::System, false, false),
        Look::Night,
        "System on a dark system"
    );
    assert_eq!(
        Look::of(Theme::System, true, false),
        Look::Day,
        "System on a light system"
    );
    assert_eq!(
        Look::of(Theme::Light, false, false),
        Look::Day,
        "Light even on a dark system"
    );
    assert_eq!(
        Look::of(Theme::Light, true, false),
        Look::Day,
        "Light on a light system"
    );
    assert_eq!(
        Look::of(Theme::default(), false, false),
        Look::Night,
        "Dark is the default"
    );
}

#[test]
fn the_theme_look_sets_the_roles_and_egui_light_or_dark() {
    let ctx = egui::Context::default();
    own_palette();
    for look in [Look::Day, Look::Oled, Look::HighContrast, Look::Night] {
        set_theme_look(&ctx, look, false);
        assert_eq!(self::look(), look);
        assert_eq!(*ON_SURFACE, color(look, ON_SURFACE), "{look:?}");
        let v = ctx.global_style().visuals.clone();
        assert_eq!(
            v.dark_mode,
            look != Look::Day,
            "{look:?}: egui's own widgets match the page"
        );
        assert_eq!(v.panel_fill, color(look, NIGHT), "{look:?}");
    }
    // High contrast keeps the theme's look under it, and turning it off brings that back.
    set_theme_look(&ctx, Look::Day, false);
    set_look(&ctx, true, false);
    assert_eq!(look(), Look::HighContrast);
    set_look(&ctx, false, false);
    assert_eq!(look(), Look::Day);
    assert!(!ctx.global_style().visuals.dark_mode);
}

#[test]
fn over_video_draws_the_night_look_and_keeps_high_contrast() {
    let ctx = egui::Context::default();
    own_palette();
    for base in [Look::Day, Look::Oled] {
        set_theme_look(&ctx, base, false);
        set_over_video(&ctx, true);
        assert_eq!(
            look(),
            Look::Night,
            "{base:?}: the stream menu and overlay keep the night look"
        );
        assert_eq!(*SURFACE, color(Look::Night, SURFACE));
        assert!(
            ctx.global_style().visuals.dark_mode,
            "{base:?}: egui's style follows"
        );
        set_over_video(&ctx, false);
        assert_eq!(
            look(),
            base,
            "the launcher's look comes back with its frames"
        );
        assert_eq!(ctx.global_style().visuals.panel_fill, color(base, NIGHT));
    }
    set_theme_look(&ctx, Look::HighContrast, false);
    set_over_video(&ctx, true);
    assert_eq!(look(), Look::HighContrast, "high contrast over video too");
    set_over_video(&ctx, false);
}

#[test]
fn oled_is_the_night_palette_on_black() {
    let surfaces = [
        NIGHT,
        SURFACE_LOWEST,
        SURFACE_LOW,
        SURFACE,
        SURFACE_HIGH,
        SURFACE_HIGHEST,
        SURFACE_BRIGHT,
    ]
    .map(|role| usize::from(role.0));
    for i in (0..COUNT).filter(|i| !surfaces.contains(i)) {
        assert_eq!(
            OLED[i], NORMAL[i],
            "role {i} is the night one on OLED black"
        );
    }
    for role in [NIGHT, SURFACE_LOWEST, SURFACE_LOW, SURFACE] {
        assert_eq!(color(Look::Oled, role), Color32::BLACK, "{role:?}");
    }
    // The steps a hover and a press climb to stay apart from black and from each other.
    assert_ne!(color(Look::Oled, SURFACE_HIGH), Color32::BLACK);
    assert_ne!(
        color(Look::Oled, SURFACE_HIGH),
        color(Look::Oled, SURFACE_HIGHEST)
    );
    // A group of rows stands out from the page as at night: black on black showed only its hairline.
    let group = shade::TINT_GROUP_FILL;
    assert_eq!(group.of(Look::Oled), group.of(Look::Night));
}

#[test]
fn by_day_every_role_has_its_own_colour_and_text_is_dark_on_light() {
    // The ruby action and its white ink are the brand's, the same by day.
    let brand = [MOON, ON_MOON].map(|role| usize::from(role.0));
    assert_ne!(
        color(Look::Day, ERROR_CONTAINER),
        color(Look::Night, ERROR_CONTAINER)
    );
    for i in (0..COUNT).filter(|i| !brand.contains(i)) {
        assert_ne!(DAY[i], NORMAL[i], "role {i} has a day colour of its own");
    }
    for ground in [NIGHT, SURFACE_LOWEST, SURFACE, SURFACE_HIGHEST] {
        for text in [ON_SURFACE, ON_SURFACE_VARIANT, MOON, ACCENT_TEXT] {
            assert!(
                luminance(color(Look::Day, text)) < luminance(color(Look::Day, ground)),
                "{text:?} on {ground:?}"
            );
        }
    }
}

#[test]
fn a_shade_gives_the_value_of_the_look() {
    let (night, day, oled) = (Color32::RED, Color32::GREEN, Color32::BLUE);
    let three = Shade::with_oled(night, day, oled);
    assert_eq!(
        [Look::Night, Look::Day, Look::Oled, Look::HighContrast].map(|look| three.of(look)),
        [night, day, oled, night]
    );
    assert_eq!(
        Shade::new(night, day).of(Look::Oled),
        night,
        "OLED takes the night value unless it has one"
    );
    own_look(Look::Day);
    assert_eq!(three.get(), day);
    assert_eq!(
        knob(),
        Color32::WHITE,
        "a switch's thumb stays white by day"
    );
    own_look(Look::Oled);
    assert_eq!(three.get(), oled);
    assert_eq!(shade::COLOR_CANVAS.get(), Color32::BLACK);
    own_look(Look::HighContrast);
    assert_eq!(
        three.get(),
        night,
        "high contrast draws the night value where it has no look of its own"
    );
    own_palette();
    assert_eq!(knob(), color(Look::Night, PAPER));
}

#[test]
fn status_on_the_scrim_reads_over_a_white_frame() {
    // Text over game art sits on the scrim; the worst frame behind it is white.
    let ground = over(SCRIM, Color32::WHITE);
    let white = contrast(Color32::WHITE, ground);
    assert!(white >= 7.0, "white on the scrim is {white:.2}:1");
    // By day the dot over art keeps the night green (`cards::running_dot`); the day one is for
    // light pages.
    for look in [Look::Night, Look::Oled, Look::HighContrast] {
        let ok = contrast(color(look, OK), ground);
        assert!(
            ok >= 4.5,
            "{look:?}: the running dot on the scrim is {ok:.2}:1"
        );
    }
}

#[test]
fn warn_stays_apart_from_the_amber_of_the_action() {
    // They are close (the rule keeps warn out of filled shapes), but never the same colour.
    // Yellower is more green for its red; by day both are dark inks.
    let yellow = |c: Color32| f32::from(c.g()) / f32::from(c.r()).max(1.0);
    for (look, _) in LOOKS {
        assert_ne!(color(look, WARN), color(look, MOON), "{look:?}");
        assert!(
            yellow(color(look, WARN)) > yellow(color(look, MOON)),
            "{look:?}: warn is the yellower one"
        );
    }
}

#[test]
fn the_look_follows_the_console_type_space_and_shape() {
    let ctx = egui::Context::default();
    own_palette();
    set_look(&ctx, false, false);
    let style = ctx.global_style();
    let size = |s: TextStyle| style.text_styles[&s].size;
    assert_eq!(
        [
            size(TextStyle::Heading),
            size(TextStyle::Body),
            size(TextStyle::Button),
            size(TextStyle::Small),
            size(TextStyle::Monospace)
        ],
        [22.0, 16.0, 15.0, 12.0, 12.0]
    );
    assert_eq!(style.spacing.item_spacing, egui::vec2(8.0, 8.0));
    assert_eq!(style.spacing.button_padding.x, 16.0);
    assert_eq!(
        style.visuals.widgets.inactive.corner_radius,
        egui::CornerRadius::same(12)
    );
    assert_eq!(
        style.visuals.window_corner_radius,
        egui::CornerRadius::same(24)
    );
    assert_eq!(
        style.visuals.menu_corner_radius,
        egui::CornerRadius::same(18)
    );
    assert_eq!(
        [
            space::XS,
            space::S,
            space::M,
            space::L,
            space::XL,
            space::XXL,
            space::XXXL
        ],
        [4.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0]
    );
    assert_eq!(CONTROL_HEIGHT, 48.0);
}

#[test]
fn an_unchecked_box_shows_on_a_window_and_on_a_page() {
    let ctx = egui::Context::default();
    own_palette();
    for (look, _) in LOOKS {
        set_theme_look(&ctx, look, false);
        let v = ctx.global_style().visuals.clone();
        let box_ = &v.widgets.inactive;
        if look == Look::HighContrast {
            assert!(box_.bg_stroke.width > 0.0, "high contrast outlines the box");
        } else {
            for ground in [v.window_fill, v.panel_fill] {
                let ratio = contrast(box_.bg_fill, ground);
                assert!(ratio >= 1.3, "{look:?}: box on {ground:?} is {ratio:.2}:1");
            }
            // Buttons keep the controls' own fill.
            let control = shade::TINT_CONTROL_FILL.of(look);
            assert_eq!(box_.weak_bg_fill, control, "{look:?}");
        }
    }
}

/// A switch shows in either state (issue #217): off, its track stands apart from the surface and
/// its knob reads on the track, with an edge in high contrast; on, the track is solid ruby.
#[test]
fn a_switch_shows_whether_it_is_on_or_off() {
    let ctx = egui::Context::default();
    let size = egui::vec2(t::SIZE_SWITCH_W, t::SIZE_SWITCH_H);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    for (look, _) in LOOKS {
        own_look(look);
        let drawn = |along: f32| {
            let mut shapes = Vec::new();
            crate::ui::switch_shapes(&mut shapes, &ctx, rect, along);
            let track = shapes.iter().find_map(|s| match s {
                egui::Shape::Mesh(m) => m.vertices.iter().map(|v| v.color).max_by_key(|c| c.a()),
                _ => None,
            });
            let knob = shapes.iter().find_map(|s| match s {
                egui::Shape::Circle(c) => Some(c.fill),
                _ => None,
            });
            (track.expect("a track"), knob.expect("a knob"), shapes.len())
        };
        let (off, off_knob, parts) = drawn(0.0);
        for ground in [SURFACE, SURFACE_HIGH].map(|role| color(look, role)) {
            let track = over(off, ground);
            let ratio = contrast(off_knob, track);
            assert!(ratio >= 3.0, "{look:?}: the off knob is {ratio:.2}:1");
            let ratio = contrast(track, ground);
            assert!(
                ratio >= 1.3 || (look == Look::HighContrast && parts == 3),
                "{look:?}: the off track on {ground:?} is {ratio:.2}:1"
            );
        }
        let (on, on_knob, _) = drawn(1.0);
        assert_eq!(on, color(look, MOON), "{look:?}: on is solid ruby");
        let ratio = contrast(on_knob, on);
        assert!(ratio >= 3.0, "{look:?}: the on knob is {ratio:.2}:1");
    }
    own_palette();
}

/// `top` (maybe translucent) painted over the opaque `ground`, as egui blends it.
fn over(top: Color32, ground: Color32) -> Color32 {
    let keep = u32::from(255 - top.a());
    let mix = |t: u8, g: u8| (u32::from(t) + u32::from(g) * keep / 255).min(255) as u8;
    Color32::from_rgb(
        mix(top.r(), ground.r()),
        mix(top.g(), ground.g()),
        mix(top.b(), ground.b()),
    )
}

#[test]
fn weak_and_disabled_text_stay_readable_in_both_palettes() {
    // What `ui.weak` and a disabled control draw come from the style, not from a role of
    // ours, so read them from the style the app sets. Disabled text is exempt from WCAG; it
    // still has to be read, so it gets 3:1 (4.5:1 in high contrast).
    for (look, weak_floor) in LOOKS {
        let disabled_floor = if look == Look::HighContrast { 4.5 } else { 3.0 };
        let ctx = egui::Context::default();
        own_palette();
        set_theme_look(&ctx, look, false);
        let visuals = ctx.global_style().visuals.clone();
        for ground in GROUNDS {
            let ground = color(look, ground);
            let weak = over(visuals.weak_text_color(), ground);
            let ratio = contrast(weak, ground);
            assert!(
                ratio >= weak_floor,
                "{look:?}: weak text on {ground:?} is {ratio:.2}:1, wants {weak_floor}"
            );
            let disabled = over(visuals.disable(visuals.text_color()), ground);
            let ratio = contrast(disabled, ground);
            assert!(
                ratio >= disabled_floor,
                "{look:?}: disabled text on {ground:?} is {ratio:.2}:1, wants {disabled_floor}"
            );
        }
    }
}

#[test]
fn the_focus_ring_stands_out_from_every_surface_in_every_look() {
    for (look, _) in LOOKS {
        let ring = if look == Look::HighContrast {
            ob::HC_FOCUS_RING_COLOR
        } else {
            shade::FOCUS_RING_COLOR.of(look)
        };
        for ground in GROUNDS {
            let ratio = contrast(ring, color(look, ground));
            assert!(
                ratio >= 7.0,
                "{look:?}: luminous ring on {ground:?} is {ratio:.2}:1, wants >= 7"
            );
        }
    }
    // The ring is also thicker (4 px) in high contrast.
    TEST_HIGH.with(|h| h.set(Some(false)));
    let normal = focus_ring_width();
    TEST_HIGH.with(|h| h.set(Some(true)));
    let thick = focus_ring_width();
    TEST_HIGH.with(|h| h.set(None));
    assert!(thick > normal);
    assert_eq!(thick, 4.0);
}

#[test]
fn a_test_with_its_own_palette_leaves_the_global_one_alone() {
    own_palette();
    set_high_contrast(true);
    assert!(high_contrast());
    // Another thread has no override of its own: it still sees the global setting.
    assert!(!std::thread::spawn(high_contrast).join().unwrap());
    set_high_contrast(false);
    assert!(!high_contrast());
}

#[test]
fn hover_lifts_a_surface_one_step_and_pressing_two_never_past_the_brightest() {
    assert_eq!(lighter(SURFACE).0, SURFACE_HIGH.0);
    assert_eq!(lighter(SURFACE_HIGH).0, SURFACE_HIGHEST.0);
    assert_eq!(
        lighter(SURFACE_BRIGHT).0,
        SURFACE_BRIGHT.0,
        "the top of the ladder holds"
    );
    assert_eq!(
        lighter(NIGHT).0,
        SURFACE.0,
        "the page background steps to a card surface"
    );
    assert_eq!(state_fill(SURFACE, false, false).0, SURFACE.0);
    assert_eq!(state_fill(SURFACE, true, false).0, SURFACE_HIGH.0);
    assert_eq!(state_fill(SURFACE, true, true).0, SURFACE_HIGHEST.0);
    // Every step is a visible change and text stays readable on the brightest.
    for (look, floor) in LOOKS {
        for pair in LADDER.windows(2) {
            let (low, high) = (color(look, pair[0]), color(look, pair[1]));
            // OLED black's lower steps are all black; from there up each step shows.
            if look == Look::Oled && high == Color32::BLACK {
                continue;
            }
            assert_ne!(low, high, "{look:?}: {:?} and {:?}", pair[0], pair[1]);
        }
        for text in [ON_SURFACE, ON_SURFACE_VARIANT] {
            let ratio = contrast(color(look, text), color(look, SURFACE_BRIGHT));
            assert!(
                ratio >= floor,
                "{look:?}: {text:?} on the brightest surface is {ratio:.2}:1"
            );
        }
    }
}

#[test]
fn hover_draws_no_outline_and_focus_stays_the_luminous_ring() {
    let ctx = egui::Context::default();
    own_palette();
    for look in [Look::Night, Look::Day, Look::Oled] {
        set_theme_look(&ctx, look, false);
        let v = ctx.global_style().visuals.clone();
        assert_eq!(
            v.widgets.hovered.bg_stroke,
            Stroke::NONE,
            "{look:?}: no outline on hover"
        );
        assert_eq!(
            v.widgets.active.bg_stroke.color,
            shade::FOCUS_RING_COLOR.of(look),
            "{look:?}"
        );
    }
    set_look(&ctx, true, false);
    let v = ctx.global_style().visuals.clone();
    assert_eq!(
        v.widgets.hovered.bg_stroke, v.widgets.inactive.bg_stroke,
        "high contrast keeps the outline every control has, no brighter one"
    );
    assert_eq!(v.widgets.active.bg_stroke.color, ob::HC_FOCUS_RING_COLOR);
}

#[test]
fn high_contrast_outlines_are_visible_against_the_surfaces() {
    for ground in [NIGHT, SURFACE, SURFACE_HIGH] {
        let ratio = contrast(
            color(Look::HighContrast, OUTLINE_VARIANT),
            color(Look::HighContrast, ground),
        );
        assert!(
            ratio >= 3.0,
            "outline on {ground:?} is {ratio:.2}:1, wants 3"
        );
    }
}

#[test]
fn the_tray_shows_the_ruby_bird_on_a_clear_ground() {
    let size = 64;
    let px = logo_rgba(size);
    let at = |x: usize, y: usize| &px[(y * size + x) * 4..(y * size + x) * 4 + 4];
    for (x, y) in [(0, 0), (12, 36), (63, 63)] {
        assert_eq!(at(x, y), &[0; 4], "beside the bird");
    }
    // A bright and a dark face, both ruby.
    for (x, y) in [(34, 25), (30, 36)] {
        let face = at(x, y);
        assert_eq!(face[3], 255);
        assert!(face[0] > 3 * face[1], "ruby: {face:?}");
    }
}

/// build.rs embeds this file as nightjar.exe's icon; the shell picks the size it needs from
/// small taskbar and title bar icons up to Explorer's extra large view.
#[test]
fn windows_icon_has_every_shell_size() {
    let ico = include_bytes!("../../../desktop/packaging/icons/nightjar.ico");
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]) as usize;
    assert_eq!((u16_at(0), u16_at(2)), (0, 1), "an icon directory");
    let mut sizes = Vec::new();
    for entry in 0..usize::from(u16_at(4)) {
        let at = 6 + entry * 16;
        // A side of 0 means 256.
        let side = |byte: u8| if byte == 0 { 256 } else { usize::from(byte) };
        let (width, height) = (side(ico[at]), side(ico[at + 1]));
        assert_eq!(width, height, "square images");
        assert_eq!(u16_at(at + 6), 32, "{width} px has an alpha channel");
        assert!(
            u32_at(at + 12) + u32_at(at + 8) <= ico.len(),
            "{width} px lies inside the file"
        );
        sizes.push(width);
    }
    for size in [16, 20, 24, 32, 40, 48, 64, 128, 256] {
        assert!(sizes.contains(&size), "{size} px missing from {sizes:?}");
    }
}

#[test]
fn a_loader_that_panics_lets_its_language_go() {
    LOADING.lock().unwrap().push(Lang::Vi);
    let ended = std::thread::spawn(|| {
        let _loading = Loading(Lang::Vi);
        panic!("a font file that breaks the loader");
    })
    .join();
    assert!(ended.is_err());
    assert!(
        !LOADING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&Lang::Vi)
    );
}

#[test]
fn the_fonts_follow_the_language_once_per_change() {
    let ctx = egui::Context::default();
    apply(&ctx);
    fonts_for(&ctx, Lang::De);
    assert_eq!(
        ctx.data(|d| d.get_temp::<Lang>(fonts_key())),
        Some(Lang::De)
    );
    // A new palette or test rebuilds the fonts, and the next frame loads the language's again.
    apply(&ctx);
    assert_eq!(ctx.data(|d| d.get_temp::<Lang>(fonts_key())), None);
}

#[test]
fn a_languages_first_letters_draw_before_its_whole_faces_are_there() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static ASKED: AtomicU32 = AtomicU32::new(0);
    fn letters(_: Lang) -> Option<SystemFonts> {
        ASKED.fetch_add(1, Ordering::Relaxed);
        Some(SystemFonts {
            regular: Some(egui::FontData::from_static(FIGTREE)),
            ..SystemFonts::default()
        })
    }
    let ctx = egui::Context::default();
    apply(&ctx);
    let has_face = || ctx.fonts(|f| f.definitions().font_data.contains_key("system"));
    // `text` stands for something the frame draws before the fonts are chosen.
    let frame = |text: bool| {
        let mut passes = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            if text {
                ui.label("Nightjar");
            }
            fonts::first_letters(&ctx, Lang::ZhHans, letters, fonts::Call::InPass);
            passes.push(has_face());
        })
        .textures_delta
        .clear();
        passes
    };
    assert_eq!(frame(false), [true], "at once, in one pass");
    assert_eq!(frame(false), [true]);
    assert_eq!(ASKED.load(Ordering::Relaxed), 1, "asked once per language");
    apply(&ctx);
    assert_eq!(frame(true), [false, true], "the frame is drawn again");
    assert_eq!(ASKED.load(Ordering::Relaxed), 2);
    // The language still counts as loading, so the whole faces replace these.
    assert_eq!(ctx.data(|d| d.get_temp::<Lang>(fonts_key())), None);
    fonts::first_letters(&ctx, Lang::ZhHant, letters, fonts::Call::InPass);
    assert_eq!(ASKED.load(Ordering::Relaxed), 3);

    // The Work toolbar chooses its fonts ahead of its first pass, when egui has none.
    let ctx = egui::Context::default();
    ctx.set_fonts(definitions(SystemFonts::default()));
    fonts::first_letters(&ctx, Lang::ZhHans, letters, fonts::Call::BeforePass);
    let mut passes = Vec::new();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.label("Nightjar");
        passes.push(ctx.fonts(|f| f.definitions().font_data.contains_key("system")));
    })
    .textures_delta
    .clear();
    assert_eq!(passes, [true], "there from the first pass");
}

#[test]
fn title_script_detection_picks_matching_fallback_and_skips_ascii() {
    assert_eq!(scripts_for_text("Cyberpunk 2077"), ScriptSet::default());
    let mut mixed = scripts_for_text("デスクトップ");
    mixed.merge(scripts_for_text("한국어 게임"));
    assert_ne!(mixed.without_primary(Lang::En), ScriptSet::default());
    // Japanese primary interface covers Kana and Hanzi already, leaving only Korean extra.
    assert_ne!(mixed.without_primary(Lang::Ja), ScriptSet::default());
    assert_eq!(
        scripts_for_text("デスクトップ").without_primary(Lang::Ja),
        ScriptSet::default()
    );
    assert_ne!(
        scripts_for_text("Кириллица").without_primary(Lang::En),
        ScriptSet::default()
    );
    assert_eq!(
        scripts_for_text("Кириллица").without_primary(Lang::Ru),
        ScriptSet::default()
    );
}

#[test]
fn definitions_insert_emoji_fallback_after_figtree_and_script_faces() {
    let defs = fonts::definitions_with_extras(
        SystemFonts {
            ahead: false,
            regular: Some(egui::FontData::from_static(FIGTREE)),
            semibold: None,
            emoji: Some(egui::FontData::from_static(FIGTREE)),
        },
        &[SystemFonts {
            ahead: false,
            regular: Some(egui::FontData::from_static(FIGTREE)),
            semibold: None,
            emoji: None,
        }],
    );
    assert!(defs.font_data.contains_key("system-emoji"));
    for (family, extra_name) in [
        (egui::FontFamily::Proportional, "system-extra-0"),
        (
            egui::FontFamily::Name("semibold".into()),
            "system-extra-0-semibold",
        ),
    ] {
        let list = defs.families.get(&family).expect("family exists");
        let extra_pos = list.iter().position(|n| n == extra_name).unwrap();
        let emoji_pos = list.iter().position(|n| n == "system-emoji").unwrap();
        let hack_pos = list.iter().position(|n| n == "Hack").unwrap();
        assert!(
            extra_pos < emoji_pos && emoji_pos < hack_pos,
            "{family:?}: {list:?}"
        );
    }
}

/// Each weight has all four arrows, or the ones it lacks come from another face at another size.
#[test]
fn every_figtree_weight_draws_the_four_arrows() {
    use skrifa::MetadataProvider;
    for (weight, bytes) in [(400, FIGTREE), (600, FIGTREE_SEMIBOLD), (700, FIGTREE_BOLD)] {
        let face = skrifa::FontRef::new(bytes).expect("a font");
        for arrow in ['←', '↑', '→', '↓'] {
            assert!(face.charmap().map(arrow).is_some(), "{weight}: {arrow}");
        }
    }
}

/// Hack with a line gap as large as Yu Gothic's: its Cyrillic stands on the line of Figtree's Latin.
#[test]
fn a_system_faces_letters_stand_on_figtrees_line() {
    let mut bytes = egui::FontDefinitions::default().font_data["Hack"]
        .bytes()
        .to_vec();
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]);
    let hhea = (0..usize::from(tables))
        .map(|n| 12 + 16 * n)
        .find(|at| &bytes[*at..at + 4] == b"hhea")
        .map(|at| u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap()) as usize)
        .expect("a table with the face's row");
    bytes[hhea + 8..hhea + 10].copy_from_slice(&1700i16.to_be_bytes());

    let ctx = egui::Context::default();
    ctx.set_fonts(fonts::definitions(SystemFonts {
        regular: Some(egui::FontData::from_owned(bytes)),
        ..SystemFonts::default()
    }));
    ctx.run_ui(egui::RawInput::default(), |_| {})
        .textures_delta
        .clear();
    let row = ctx.fonts_mut(|fonts| {
        fonts.layout_no_wrap("HЖ".to_owned(), regular(40.0), egui::Color32::WHITE)
    });
    let feet: Vec<f32> = row.rows[0]
        .glyphs
        .iter()
        .map(|glyph| glyph.pos.y + glyph.uv_rect.offset.y + glyph.uv_rect.size.y)
        .collect();
    assert!(
        (feet[0] - feet[1]).abs() <= 2.0,
        "Latin and Cyrillic end at {feet:?}"
    );
}

#[test]
fn loaded_with_triggers_background_load_for_latin_languages_when_loader_registered() {
    let _guard = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    drop(_guard);
    fn emoji_loader(_lang: Lang) -> SystemFonts {
        SystemFonts {
            emoji: Some(egui::FontData::from_static(FIGTREE)),
            ..SystemFonts::default()
        }
    }
    fn accept_all(_: &egui::FontData) -> bool {
        true
    }

    LOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|e| e.0 != Lang::En);
    let ctx = egui::Context::default();
    let started = std::time::Instant::now();
    let mut result = fonts::loaded_with(&ctx, Lang::En, Some((emoji_loader, accept_all)));
    while result.is_none() {
        assert!(
            started.elapsed().as_secs() < 10,
            "English emoji load timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
        result = fonts::loaded_with(&ctx, Lang::En, Some((emoji_loader, accept_all)));
    }
    assert!(result.expect("loaded").emoji.is_some());
    // Cached in `LOADED`: second query returns immediately without re-spawning.
    assert!(fonts::loaded_with(&ctx, Lang::En, Some((emoji_loader, accept_all))).is_some());
    LOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|e| e.0 != Lang::En);
}
