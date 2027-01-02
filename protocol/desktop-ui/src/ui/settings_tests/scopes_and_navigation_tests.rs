//! Scoped PC/game/profile settings, narrow window, Apple TV, and duo layout navigation tests.

use super::*;

#[test]
fn a_pcs_row_says_whether_it_follows_the_main_settings_or_its_own() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    let main_fps = value_text(
        "fps",
        &f.l.inherited_settings,
        &f.l.display,
        crate::glyphs::Style::Xbox,
    );
    for text in [
        "1 setting is set here.",
        "Settings you leave unchanged use your defaults.",
        "From main settings",
        "For this PC",
        &format!("Otherwise {main_fps}"),
        "Use default",
    ] {
        assert!(shows(&f, text), "{text}: {:?}", f.drawn);
    }
    // Resetting Frame rate gives the row back to the main settings without leaving the PC scope.
    click_value(&mut f, "Frame rate", "Use default");
    assert!(
        f.l.edit_overrides.is_empty()
            && shows(&f, "Using main settings")
            && shows(&f, "Settings you leave unchanged use your defaults.")
            && !shows(&f, "Use defaults"),
        "{:?}",
        f.drawn
    );
    assert_eq!(
        f.l.screen,
        Screen::HostSettings(id),
        "restoring keeps PC scope"
    );
    // A PC's settings have no App section and no Profiles.
    assert!(!shows(&f, "App") && !shows(&f, "Profiles"), "{:?}", f.drawn);
}

/// A search set from code (or typed) after scrolling a long section shows its heading, not the
/// section's old scroll position.
#[test]
fn a_new_search_shows_its_results_from_the_top() {
    let mut f = settings_with(Settings::default());
    f.size = vec2(1280.0, 720.0);
    f.l.settings_view.section = "Mouse & keyboard";
    open_folds(&mut f);
    f.scroll_to_end();
    let seen = |f: &Frames, text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == text)
            .is_some_and(|(_, r, clip)| r.top() >= clip.top())
    };
    assert!(
        !seen(&f, "Mouse mode"),
        "the section scrolled: {:?}",
        f.drawn
    );
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    assert!(
        seen(&f, "Results for “bitrate”"),
        "the results start at the top: {:?}",
        f.placed.iter().find(|(t, ..)| t.starts_with("Results"))
    );
}

/// While searching, a section without matches shows no count, and its entry still opens it.
#[test]
fn a_section_without_matches_shows_no_count_and_opens_from_its_entry() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    let found = f.l.settings_view.found;
    assert!(
        found.contains(&0) && found.iter().any(|&n| n > 0),
        "{found:?}"
    );
    let rows_left = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Results for “bitrate”")
        .expect("the results")
        .1
        .left();
    let counts: Vec<&str> = f
        .placed
        .iter()
        .filter(|(t, r, _)| r.right() < rows_left && t.parse::<usize>().is_ok())
        .map(|(t, ..)| t.as_str())
        .collect();
    let expected: Vec<String> = found
        .iter()
        .filter(|&&n| n > 0)
        .map(usize::to_string)
        .collect();
    assert_eq!(
        counts, expected,
        "only the sections with matches show a count"
    );
    click_text(&mut f, "Display & image");
    assert!(
        f.l.settings_view.query.is_empty() && f.l.settings_view.section == "Display & image",
        "{:?}",
        f.l.settings_view.query
    );
    assert!(
        shows(&f, "Video scaling") && !shows(&f, "Bitrate"),
        "{:?}",
        f.drawn
    );
}

/// Profiles sit above the sections, a page of their own as on Android; a PC's settings have none.
#[test]
fn profiles_sit_above_the_sections_and_open_their_page() {
    let mut f = settings_with(Settings::default());
    // Above the sections of detail, under More settings.
    assert_eq!(
        rail_entries(&f)[5..9],
        ["AI assistant", "More settings", "Profiles", "Video"],
        "{:?}",
        f.drawn
    );
    let commands = click_text(&mut f, "Profiles");
    assert_eq!(f.l.screen, Screen::Profiles);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "{} commands",
        commands.len()
    );
    // A narrow window has it in the list too.
    f.l.go(Screen::Settings);
    f.size = vec2(800.0, 4000.0);
    f.l.settings_view.page_open = false;
    f.settle();
    assert_eq!(rail_entries(&f), RAIL_ALL, "{:?}", f.drawn);
}

/// Editing a setting on a PC's page captures an override immediately, marks it "For this PC",
/// exposes a screen-reader-labeled Reset button, and clicking Reset restores the inherited value.
#[test]
fn a_pcs_row_captures_on_edit_and_resets_with_a_named_button() {
    use egui::accesskit::Role;
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.ctx.enable_accesskit();
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert!(
        shows(&f, "Using main settings") && !shows(&f, "Use default"),
        "{:?}",
        f.drawn
    );
    click_value(&mut f, "Frame rate", "Display (60 Hz)");
    click_last(&mut f, "120 fps");
    f.settle();
    assert!(
        f.l.edit_overrides.has(&["fps"]),
        "editing Frame rate captures it for this PC"
    );
    assert!(
        shows(&f, "For this PC") && shows(&f, "Otherwise Display (60 Hz)"),
        "{:?}",
        f.drawn
    );
    let reset_bounds = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == Role::Button
                && n.label() == Some("Reset Frame rate to its default, Display (60 Hz)")
        })
        .map(|(_, n)| n.bounds().expect("laid out"))
        .expect("the Frame rate row's Reset button");
    assert!(
        reset_bounds.y1 - reset_bounds.y0 >= 24.0,
        "easy to hit: {reset_bounds:?}"
    );
    let at = Pos2::new(
        ((reset_bounds.x0 + reset_bounds.x1) / 2.0) as f32,
        ((reset_bounds.y0 + reset_bounds.y1) / 2.0) as f32,
    );
    f.click_at(at, egui::PointerButton::Primary);
    assert!(
        f.l.edit_overrides.is_empty() && shows(&f, "Using main settings"),
        "Reset gives the row back to main settings: {:?}",
        f.drawn
    );
}

/// Scoped inherited rows stay compact without a gaping gap between label and provenance, and a
/// customized row aligns its Reset button cleanly beside its control.
#[test]
fn a_pcs_rows_stay_compact_and_align_provenance_under_each_label() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    // Unfocused inherited row: "From main settings" sits closely beneath its label.
    let bitrate = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Bitrate")
        .expect("row")
        .1;
    let from = f
        .placed
        .iter()
        .filter(|(t, r, _)| t == "From main settings" && r.top() >= bitrate.bottom() - 1.0)
        .map(|p| p.1)
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("From main settings under Bitrate");
    assert!(
        (from.left() - bitrate.left()).abs() < 2.0 && from.top() - bitrate.bottom() < 12.0,
        "provenance aligns tightly under label: label={bitrate:?} from={from:?}"
    );
    // Customized row: "Use default" aligns vertically beside "120 fps".
    let value = f
        .placed
        .iter()
        .find(|(t, ..)| t == "120 fps")
        .expect("120 fps")
        .1;
    let reset = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Use default")
        .expect("Use default")
        .1;
    assert!(
        (value.center().y - reset.center().y).abs() < 4.0 && reset.right() < value.left(),
        "Reset sits left of the value on the same line: reset={reset:?} value={value:?}"
    );
}

/// Game, PC, and Profile settings explain their scope clearly, count the overrides beside each
/// section on a narrow window's list, and search results offer a direct Clear search button.
#[test]
fn scoped_headers_explain_scope_the_narrow_list_counts_overrides_and_search_has_clear() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(740.0, 4000.0);
    let id = f.hosts.list[0].id;
    // Game settings scope explanation + override count beside the section.
    f.l.open_app_settings(id, &f.hosts.list[0], game(7));
    f.settle();
    assert!(
        shows(&f, "Using main settings")
            && shows(&f, "Settings you leave unchanged use your defaults."),
        "{:?}",
        f.drawn
    );
    open_page(&mut f, "Video");
    click_value(&mut f, "Frame rate", "Display (60 Hz)");
    click_last(&mut f, "120 fps");
    f.settle();
    assert!(
        shows(&f, "1 setting is set here.")
            && shows(&f, "Custom for this game")
            && shows(&f, "Clear all for this game"),
        "{:?}",
        f.drawn
    );
    f.press(Key::Escape);
    assert!(!f.l.settings_view.page_open, "Escape goes back to the list");
    let video_entry = f
        .placed
        .iter()
        .filter(|(t, ..)| t == "Video")
        .map(|p| p.1)
        .min_by(|a, b| a.height().total_cmp(&b.height()))
        .expect("the Video entry");
    assert!(
        f.placed
            .iter()
            .any(|(t, r, _)| t == "1" && (r.center().y - video_entry.center().y).abs() < 8.0),
        "the list counts what the game sets: {:?}",
        f.placed
    );
    // Search results show a direct Clear search action when results exist.
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    assert!(
        shows(&f, "Results for “bitrate”") && shows(&f, "Clear search"),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Clear search");
    assert!(
        f.l.settings_view.query.is_empty(),
        "Clear search exits search"
    );
    assert_eq!(
        f.l.screen,
        Screen::AppSettings(id),
        "still inside game settings scope"
    );
    // Profile settings scope explanation.
    let pid = f.l.profiles.create("Couch", Overrides::default()).unwrap();
    f.l.edit_overrides = Overrides::default();
    f.l.inherited_settings = f.l.settings.clone();
    f.l.edit_settings = f.l.settings.clone();
    f.l.go(Screen::ProfileSettings(pid));
    f.settle();
    assert!(
        shows(&f, "Using main settings")
            && shows(&f, "Settings you leave unchanged use your defaults."),
        "{:?}",
        f.drawn
    );
}

/// Left from a row's control lands on the open section's entry, not on the widget
/// egui finds nearest to the left: on a wide window that is the search or the top of the list,
/// on a narrow one the chip nearest the rows.
#[test]
fn left_from_the_rows_goes_to_the_open_sections_entry() {
    for (width, section) in [
        (1280.0, "Expert"),
        (1280.0, "Audio"),
        (960.0, "Video"),
        (960.0, "Audio"),
    ] {
        let mut f = settings_with(Settings::default());
        f.size = vec2(width, 4000.0);
        f.l.go(Screen::Settings);
        f.l.settings_view.section = section;
        f.settle();
        let focused = |f: &Frames| {
            f.ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .map(|r| r.rect)
        };
        let first = focused(&f).expect("the first row's control has focus");
        f.press(Key::ArrowLeft);
        // The entry, in smaller type than the section's heading over the rows.
        let entry = f
            .placed
            .iter()
            .filter(|(t, ..)| t == section)
            .map(|p| p.1)
            .min_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("the entry");
        assert!(
            entry.right() < first.left() || entry.bottom() < first.top(),
            "{width}: {entry:?} is the entry"
        );
        assert!(
            focused(&f).is_some_and(|r| r.contains(entry.center())),
            "{width} {section}: Left lands on {:?}, not the entry {entry:?}",
            focused(&f)
        );
        // Right from the list goes back into the rows.
        f.press(Key::ArrowRight);
        assert!(
            focused(&f).is_some_and(|r| r.left() > entry.right()),
            "{width} {section}: Right leaves the entry: {:?}",
            focused(&f)
        );
    }
}

/// Left until the section list has the focus, past what stands left of it in its row.
fn left_to_the_list(f: &mut Frames) {
    for _ in 0..4 {
        f.press(Key::ArrowLeft);
        f.settle();
        let key = f.l.focused_key.as_deref();
        if key.is_some_and(|key| key.starts_with("section-")) {
            break;
        }
    }
}

/// The same from every row of a section longer than the window, once the page has scrolled: with an
/// Apple TV's remote and with a controller in a low window.
#[test]
fn left_from_a_scrolled_row_goes_to_the_open_sections_entry() {
    for apple_tv in [true, false] {
        for section in ["Quick settings", "Video", "Controller"] {
            let mut f = settings_with(Settings::default());
            if apple_tv {
                (f.l.tv, f.l.apple_tv) = (true, true);
                f.l.input_source = crate::input_source::InputSource::Remote;
            }
            f.size = vec2(960.0, 540.0);
            f.l.go(Screen::Settings);
            f.l.settings_view.section = section;
            f.settle();
            let focused = |f: &Frames| {
                let id = f.ctx.memory(|m| m.focused()).expect("a focus");
                (id, f.ctx.read_response(id).expect("it is drawn").rect)
            };
            let entry = format!("section-{section}");
            let mut walked = Vec::new();
            loop {
                let (id, from) = focused(&f);
                // Down past the last row stays, or goes on to the list at the side.
                if walked.contains(&id) || from.right() < 400.0 {
                    break;
                }
                walked.push(id);
                left_to_the_list(&mut f);
                assert_eq!(
                    f.l.focused_key.as_deref(),
                    Some(entry.as_str()),
                    "apple_tv {apple_tv}, {section}, row {}: Left from {from:?} lands on {:?}",
                    walked.len(),
                    focused(&f).1
                );
                f.ctx.memory_mut(|m| m.request_focus(id));
                f.settle();
                f.press(Key::ArrowDown);
                f.settle();
            }
            assert!(walked.len() >= 5, "{section}: only {} rows", walked.len());
        }
    }
}

/// Beside a list with a scroll of its own the page still follows the focus: Down brings every row whole
/// into view, on an Apple TV and with a controller on an open iPhone Duo.
#[test]
fn the_rows_follow_the_focus_beside_a_list_that_scrolls_by_itself() {
    for duo in [false, true] {
        let mut f = settings_with(Settings::default());
        if duo {
            safe_area::set_mobile_context(
                &f.ctx,
                safe_area::MobileContext {
                    duo: Some(safe_area::Duo::default()),
                    ..safe_area::MobileContext::default()
                },
            );
        } else {
            (f.l.tv, f.l.apple_tv) = (true, true);
            f.l.input_source = crate::input_source::InputSource::Remote;
        }
        f.size = vec2(951.0, 669.0);
        f.l.go(Screen::Settings);
        f.l.settings_view.section = "Video";
        f.settle();
        let mut rows = 0;
        for _ in 0..20 {
            let id = f.ctx.memory(|m| m.focused()).expect("a focus");
            let at = f.ctx.read_response(id).expect("it is drawn").rect;
            if at.right() < 400.0 {
                break;
            }
            rows += 1;
            // The page opens at its top, whatever has the focus.
            assert!(
                rows == 1 || at.top() >= 0.0 && at.bottom() <= 669.0,
                "duo {duo}, row {rows}: {at:?} is out of view"
            );
            f.press(Key::ArrowDown);
            f.settle();
        }
        assert!(rows >= 5, "duo {duo}: only {rows} rows");
    }
}

/// Down on an Apple TV ends at the last row, and at the last entry of the section list: it never crosses
/// over to the other column.
#[test]
fn down_on_an_apple_tv_never_leaves_its_column() {
    for section in ["Quick settings", "Video", "Audio", "Controller", "App"] {
        for in_list in [false, true] {
            let mut f = settings_with(Settings::default());
            (f.l.tv, f.l.apple_tv) = (true, true);
            f.l.input_source = crate::input_source::InputSource::Remote;
            f.size = vec2(960.0, 540.0);
            f.l.go(Screen::Settings);
            f.l.settings_view.section = section;
            f.settle();
            if in_list {
                left_to_the_list(&mut f);
            }
            let focused = |f: &Frames| {
                let id = f.ctx.memory(|m| m.focused()).expect("a focus");
                (id, f.ctx.read_response(id).expect("it is drawn").rect)
            };
            for step in 0..30 {
                f.press(Key::ArrowDown);
                f.settle();
                let at = focused(&f).1;
                assert_eq!(
                    at.center().x < 300.0,
                    in_list,
                    "{section}, list {in_list}, step {step}: Down lands on {at:?}"
                );
            }
            let end = focused(&f);
            assert!(end.1.bottom() <= 540.0, "{section}: {end:?} is out of view");
            f.press(Key::ArrowUp);
            f.settle();
            assert_ne!(focused(&f).0, end.0, "{section}: Up leads back");
        }
    }
}

/// Up from the end of an Apple TV's section list passes everything in it, the search last, then the top bar,
/// and stays there: never on something scrolled out of sight.
#[test]
fn up_an_apple_tvs_section_list_ends_on_the_top_bar() {
    let mut f = settings_with(Settings::default());
    (f.l.tv, f.l.apple_tv) = (true, true);
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(960.0, 540.0);
    f.l.go(Screen::Settings);
    f.settle();
    f.press(Key::ArrowLeft);
    f.settle();
    for _ in 0..12 {
        f.press(Key::ArrowDown);
        f.settle();
    }
    let focused = |f: &Frames| {
        let id = f.ctx.memory(|m| m.focused()).expect("a focus");
        let r = f.ctx.read_response(id).expect("it is drawn");
        (id, r.rect, r.layer_id.order)
    };
    let mut passed = vec![focused(&f)];
    for step in 0..20 {
        f.press(Key::ArrowUp);
        f.settle();
        let at = focused(&f);
        assert!(
            at.1.top() >= 0.0 && at.1.bottom() <= 540.0,
            "{step}: {at:?}"
        );
        if at.0 == passed.last().expect("the first").0 {
            break;
        }
        passed.push(at);
    }
    let (bar, list) = passed.split_last().expect("some");
    assert_eq!(bar.2, egui::Order::Middle, "it ends on the bar: {bar:?}");
    assert!(list.iter().all(|at| at.2 == egui::Order::Background));
    assert!(
        list.iter().any(|at| at.0 == Id::unique("settings-search")),
        "the search is on the way: {list:?}"
    );
}

/// The ring round an entry of an Apple TV's section list stands clear of the entries above and below it.
#[test]
fn an_apple_tvs_section_list_has_room_for_the_ring() {
    let mut f = settings_with(Settings::default());
    (f.l.tv, f.l.apple_tv) = (true, true);
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(960.0, 540.0);
    f.l.go(Screen::Settings);
    f.settle();
    let entries: Vec<Rect> = f.ctx.viewport(|v| {
        let all = v.prev_pass.widgets.layers().flat_map(|(_, layer)| layer);
        all.filter(|w| w.sense.senses_click() && !w.sense.senses_drag())
            .map(|w| w.rect)
            .filter(|r| r.center().x < 300.0 && r.height() >= 48.0 && r.top() > 100.0)
            .collect()
    });
    assert!(entries.len() >= 5, "{entries:?}");
    let reach = glass::focus_reach(&f.ctx);
    for pair in entries.windows(2) {
        let gap = pair[1].top() - pair[0].bottom();
        assert!(gap > reach, "{gap} beside a ring of {reach}: {pair:?}");
    }
}

/// Left on an Apple TV puts the ring on the open section's entry in the same frame, and the entry stands
/// still there in view, however far down the rows were: nothing slides past on the way.
#[test]
fn left_on_an_apple_tv_moves_the_ring_once_and_scrolls_nothing() {
    let open = |section| {
        let mut f = settings_with(Settings::default());
        (f.l.tv, f.l.apple_tv) = (true, true);
        f.l.input_source = crate::input_source::InputSource::Remote;
        f.size = vec2(960.0, 540.0);
        f.l.go(Screen::Settings);
        f.l.settings_view.section = section;
        f.settle();
        // As the remote opens it: from its entry, which the list has brought into view.
        left_to_the_list(&mut f);
        f.press(Key::Enter);
        f.settle();
        f
    };
    let focused = |f: &Frames| {
        let id = f.ctx.memory(|m| m.focused()).expect("a focus");
        (id, f.ctx.read_response(id).expect("it is drawn").rect)
    };
    for section in ["Quick settings", "Video", "Controller", "App"] {
        // How often Down goes from row to row before it stays or leaves them.
        let mut f = open(section);
        let mut down = 0;
        for step in 1..40 {
            let from = focused(&f).0;
            f.press(Key::ArrowDown);
            f.settle();
            let (id, rect) = focused(&f);
            if id == from || rect.right() < 400.0 {
                break;
            }
            down = step;
        }
        assert!(down >= 3, "{section}: only {down} rows below the first");
        let mut f = open(section);
        for _ in 0..down {
            f.press(Key::ArrowDown);
            f.settle();
        }
        f.frame(crate::gui::tap(Key::ArrowLeft).to_vec());
        let (entry, at) = focused(&f);
        assert!(at.top() >= 0.0 && at.bottom() <= 540.0, "{section}: {at:?}");
        for frame in 0..30 {
            f.frame(Vec::new());
            let (id, now) = focused(&f);
            assert_eq!(id, entry, "{section}: the ring moves on, {frame}");
            assert!(
                (now.min - at.min).length() < 1.0,
                "{section}: {at:?} slides to {now:?}, {frame}"
            );
        }
        assert_eq!(f.l.focused_key, Some(format!("section-{section}")));
    }
}

/// Select on a section in an Apple TV's side list opens it with the focus on its first row, also when it
/// is the open one already; a computer's list keeps the focus.
#[test]
fn select_in_an_apple_tvs_section_list_goes_to_the_rows() {
    for apple_tv in [true, false] {
        for section in ["Video", "Audio", "Controller", "App"] {
            let mut f = settings_with(Settings::default());
            f.l.apple_tv = apple_tv;
            if apple_tv {
                f.l.tv = true;
                f.l.input_source = crate::input_source::InputSource::Remote;
            }
            f.size = vec2(960.0, 540.0);
            f.l.go(Screen::Settings);
            f.settle();
            let entry = format!("section-{section}");
            left_to_the_list(&mut f);
            // To the head of the list, then down it: past its end Down goes on to the rows.
            for (key, to) in [
                (Key::ArrowUp, "section-Quick settings"),
                (Key::ArrowDown, entry.as_str()),
            ] {
                for _ in 0..12 {
                    if f.l.focused_key.as_deref() != Some(to) {
                        f.press(key);
                        f.settle();
                    }
                }
            }
            for again in [false, true] {
                assert_eq!(f.l.focused_key.as_deref(), Some(entry.as_str()));
                f.press(Key::Enter);
                f.settle();
                assert_eq!(f.l.settings_view.section, section);
                let id = f.ctx.memory(|m| m.focused()).expect("a focus");
                let at = f.ctx.read_response(id).expect("it is drawn").rect;
                if !apple_tv {
                    assert_eq!(f.l.focused_key.as_deref(), Some(entry.as_str()));
                    continue;
                }
                assert!(
                    at.left() > 240.0 && at.top() >= 0.0 && at.bottom() <= 540.0,
                    "{section}, again {again}: Select lands on {at:?}"
                );
                left_to_the_list(&mut f);
            }
        }
    }
}

/// On a narrow window the list of sections comes first and leads to a page per section: the D-pad
/// walks it, A opens a page with the focus on its first row, and B comes back to the entry, then
/// leaves Settings.
#[test]
fn a_narrow_window_lists_the_sections_first_and_a_page_leads_back_to_its_entry() {
    for section in ["Audio", "Controller", "App"] {
        let mut f = fresh_settings(700.0);
        let focused = |f: &Frames| {
            f.ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .map(|r| r.rect)
        };
        assert_eq!(rail_entries(&f), RAIL_SIMPLE);
        assert!(
            setting_keys(&f).is_empty() && focus_shows(&f, "Quick settings"),
            "the list alone, on its first entry: {:?}",
            f.drawn
        );
        assert!(
            focus_to(&mut f, Key::ArrowDown, section),
            "Down reaches {section}"
        );
        f.press(Key::Enter);
        assert_eq!(f.l.settings_view.section, section);
        assert!(
            !setting_keys(&f).is_empty() && rail_entries(&f).len() <= 1,
            "{section}: its rows, without the list: {:?}",
            f.drawn
        );
        let first = focused(&f).expect("the first row's control has focus");
        // Up from the rows reaches who the settings are for or the way back, never the bar.
        f.press(Key::ArrowUp);
        let above = focused(&f).expect("Up keeps a focus");
        assert!(
            above.bottom() <= first.top() && above.top() >= frame::page_top(&f.ctx) - 0.5,
            "{section}: Up lands on {above:?}"
        );
        f.press(Key::ArrowDown);
        assert!(
            focused(&f).is_some_and(|r| r.top() >= above.bottom() - 0.5),
            "{section}: Down goes back to the rows"
        );
        let commands = f.press(Key::Escape);
        assert!(commands.is_empty() && f.l.screen == Screen::Settings);
        assert!(
            focus_shows(&f, section),
            "{section}: B comes back to its entry, not {:?}",
            focused(&f)
        );
        let commands = f.press(Key::Escape);
        assert!(
            commands.iter().any(|c| matches!(c, Command::SaveSettings)),
            "then B leaves Settings"
        );
    }
}

/// The way back stands over a section's page as a button too, and a link into a section opens its
/// page, not the list.
#[test]
fn a_narrow_pages_back_button_leads_to_the_list_and_links_open_the_page() {
    let mut f = fresh_settings(420.0);
    f.l.go(Screen::Home);
    f.settle();
    f.l.open_settings_section("Controller");
    f.settle();
    assert!(
        f.l.settings_view.page_open && !setting_keys(&f).is_empty(),
        "{:?}",
        f.drawn
    );
    let back = f
        .ctx
        .read_response(Id::unique("back"))
        .expect("the way back");
    assert!(back.rect.height() >= 48.0 && back.rect.width() >= 48.0);
    f.click_at(back.rect.center(), egui::PointerButton::Primary);
    f.settle();
    assert!(!f.l.settings_view.page_open && f.l.screen == Screen::Settings);
    assert!(shows(&f, "Audio") && setting_keys(&f).is_empty());
}

fn closed_duo_settings(
    zoom: f32,
) -> (
    Frames,
    crate::ui::safe_area::SafeAreaInsets,
    crate::ui::safe_area::Duo,
) {
    use crate::ui::safe_area::{Duo, MobileContext, SafeAreaInsets, set_mobile_context};
    let mut f = fresh_settings(466.0 / zoom);
    f.size.y = 678.0 / zoom;
    let safe = SafeAreaInsets {
        bottom: 34.0 / zoom,
        right: 84.0 / zoom,
        ..SafeAreaInsets::ZERO
    };
    let duo = Duo {
        zoom,
        ..Duo::default()
    };
    set_mobile_context(
        &f.ctx,
        MobileContext {
            safe,
            duo: Some(duo),
            touch_device: true,
            finger: true,
            ..MobileContext::default()
        },
    );
    (f, safe, duo)
}

#[test]
fn a_closed_duo_lists_one_working_scope_picker_for_customized_settings() {
    let (mut f, _, _) = closed_duo_settings(1.0);
    f.l.settings.fps = 120;
    f.settle();
    click_customized(&mut f);
    f.settle();
    assert_eq!(
        f.placed
            .iter()
            .filter(|(text, ..)| text == "All PCs and games")
            .count(),
        1
    );
    click_text(&mut f, "All PCs and games");
    f.settle();
    assert!(shows(&f, "Manage profiles"));
}

/// iPhone Duo closed: a section's page has its way back under the rail, as every other page there, not
/// at its top, and who the settings are for beside its title. With the usual and with larger text.
#[test]
fn a_closed_duo_has_a_sections_way_back_under_the_rail() {
    use crate::ui::safe_area::{nav_rail_rect, rail_back_rect};
    for zoom in [1.0, 1.12, 1.3] {
        let (mut f, safe, duo) = closed_duo_settings(zoom);
        f.settle();
        assert!(
            f.ctx.read_response(Id::unique("back")).is_none(),
            "the list is a destination of its own"
        );
        f.l.open_settings_section("Audio");
        f.settle();
        assert!(f.l.settings_view.page_open && !setting_keys(&f).is_empty());
        let screen = f.ctx.content_rect();
        let rail = nav_rail_rect(screen, safe, duo, f.l.places().len());
        let back = f
            .ctx
            .read_response(Id::unique("back"))
            .expect("the way back");
        let place = rail_back_rect(rail, duo, 48.0);
        assert!(
            back.rect.contains_rect(place.shrink(0.5)) && back.rect.left() >= rail.left() - 0.5,
            "at {zoom}: {:?}, not {place:?}",
            back.rect
        );
        let title = f
            .placed
            .iter()
            .find(|(text, ..)| text == "Audio")
            .expect("the page's name");
        assert!(
            title.1.top() < frame::page_top(&f.ctx) + 40.0,
            "no empty row over the name at {zoom}: {:?}",
            title.1
        );
        f.click_at(place.center(), egui::PointerButton::Primary);
        f.settle();
        assert!(!f.l.settings_view.page_open && f.l.screen == Screen::Settings);
        assert!(shows(&f, "Audio") && setting_keys(&f).is_empty());
    }
}

/// Every way an iPhone Duo is held, beside another app too, with the rail at either side and with the usual
/// and larger text: Down and Up through a section keep the focus in view and off the rail. Where the rows
/// stand beside the list, Up passes every row that Down did.
#[test]
fn a_duo_keeps_the_focus_in_view_however_it_is_held() {
    use crate::ui::safe_area::{
        Duo, MobileContext, SafeAreaInsets, nav_rail_rect, set_mobile_context,
    };
    /// The camera's strip on the outer screen.
    const STRIP: f32 = 84.0;
    let across = Rect::from_min_max(Pos2::new(0.0, 465.5), Pos2::new(669.0, 485.5));
    let upright = Rect::from_min_max(Pos2::new(465.5, 0.0), Pos2::new(485.5, 669.0));
    let held = [
        ("closed, upright", vec2(466.0, 678.0), None, STRIP),
        ("closed, sideways", vec2(678.0, 466.0), None, STRIP),
        ("open, upright", vec2(669.0, 951.0), None, 0.0),
        ("open, sideways", vec2(951.0, 669.0), None, 0.0),
        ("half open, a laptop", vec2(669.0, 951.0), Some(across), 0.0),
        ("half open, a book", vec2(951.0, 669.0), Some(upright), 0.0),
        ("beside another app", vec2(475.0, 669.0), None, 0.0),
    ];
    for (name, size, fold, strip) in held {
        for (zoom, rail_right) in [(1.0, false), (1.12, true)] {
            for section in ["Video", "App", "Controller"] {
                let beside_the_list = size.x > 900.0;
                // The long ones only where there is a way up of its own to check.
                if section != "Video" && !beside_the_list {
                    continue;
                }
                // A side that is not the default brings the row's Reset.
                let mut f = settings_with(Settings {
                    duo_rail_right: rail_right,
                    ..Settings::default()
                });
                f.l.ios = true;
                open_folds(&mut f);
                f.size = size / zoom;
                let mobile = MobileContext {
                    safe: SafeAreaInsets {
                        bottom: 21.0 / zoom,
                        right: strip / zoom,
                        ..SafeAreaInsets::ZERO
                    },
                    duo: Some(Duo {
                        zoom,
                        fold: fold.map(|fold| fold / zoom),
                        ..Duo::default()
                    }),
                    touch_device: true,
                    ..MobileContext::default()
                }
                .with_rail_room(f.size, rail_right);
                set_mobile_context(&f.ctx, mobile);
                f.settle();
                f.l.open_settings_section(section);
                f.settle();
                let case = format!("{name}, {zoom}, rail right {rail_right}, {section}");
                let screen = f.ctx.content_rect();
                let duo = mobile.duo.expect("a Duo");
                let rail = nav_rail_rect(screen, mobile.safe, duo, f.l.places().len());
                // The ids the focus passes until it stays or leaves the page.
                let mut walk = |key: Key| {
                    let mut passed: Vec<Id> = Vec::new();
                    for _ in 0..60 {
                        f.press(key);
                        // The row grows by its hint, and the page follows.
                        f.settle();
                        let id = f.ctx.memory(|m| m.focused()).unwrap_or_else(|| {
                            panic!(
                                "{case}: {key:?} loses the focus after {} rows",
                                passed.len()
                            )
                        });
                        let at = f.ctx.read_response(id).expect("it is drawn");
                        if passed.last() == Some(&id)
                            || at.layer_id.order != egui::Order::Background
                        {
                            return passed;
                        }
                        assert!(
                            at.rect.top() >= 0.0 && at.rect.bottom() <= screen.bottom(),
                            "{case}: {key:?} goes out of view, to {:?}",
                            at.rect
                        );
                        assert!(
                            !at.rect.intersects(rail),
                            "{case}: {key:?} goes beneath the rail, to {:?}",
                            at.rect
                        );
                        passed.push(id);
                    }
                    panic!("{case}: {key:?} never ends");
                };
                let down = walk(Key::ArrowDown);
                let up = walk(Key::ArrowUp);
                assert!(down.len() >= 5, "{case}: only {} rows", down.len());
                if beside_the_list {
                    let at = |id: &Id| f.ctx.read_response(*id).expect("it is drawn").rect;
                    // The controller's picture leads from its parts to their rows and back by itself.
                    let own_way = if section == "Controller" { 3 } else { 0 };
                    // The last one is where Up starts, and a row can hold more than one control.
                    for id in down.iter().skip(own_way).rev().skip(1) {
                        let row = at(id).y_range();
                        assert!(
                            up.iter().any(|id| row.contains(at(id).center().y)),
                            "{case}: Up passes over {:?}",
                            at(id)
                        );
                    }
                }
            }
        }
    }
}

/// Left from a row of an open iPhone Duo further down than the first screenful goes to the open section too.
#[test]
fn left_from_a_low_row_of_an_open_duo_goes_to_the_open_section() {
    use crate::ui::safe_area::{Duo, MobileContext, set_mobile_context};
    for rail_right in [false, true] {
        let mut f = settings_with(Settings::default());
        open_folds(&mut f);
        f.size = vec2(951.0, 669.0);
        let mobile = MobileContext {
            duo: Some(Duo::default()),
            touch_device: true,
            ..MobileContext::default()
        };
        set_mobile_context(&f.ctx, mobile.with_rail_room(f.size, rail_right));
        f.settle();
        f.l.open_settings_section("Video");
        f.settle();
        for _ in 0..9 {
            f.press(Key::ArrowDown);
            f.settle();
        }
        assert!(f.l.page_scrolled > 669.0, "{}", f.l.page_scrolled);
        f.press(Key::ArrowLeft);
        f.settle();
        assert_eq!(
            f.l.focused_key.as_deref(),
            Some("section-Video"),
            "rail right {rail_right}"
        );
    }
}

/// An open iPhone Duo held sideways has the list left of the fold and the rows right of it, and a finger
/// scrolls the half it is on: the other one stands still.
#[test]
fn an_open_duo_scrolls_the_list_and_the_rows_apart() {
    use crate::ui::safe_area::{Duo, MobileContext, SafeAreaInsets, set_mobile_context};
    for (zoom, rail_right) in [(1.0, true), (1.12, true), (1.12, false)] {
        let mut f = fresh_settings(951.0 / zoom);
        f.size.y = 669.0 / zoom;
        let mobile = MobileContext {
            safe: SafeAreaInsets {
                bottom: 21.0 / zoom,
                ..SafeAreaInsets::ZERO
            },
            duo: Some(Duo {
                zoom,
                ..Duo::default()
            }),
            touch_device: true,
            finger: true,
            ..MobileContext::default()
        };
        set_mobile_context(&f.ctx, mobile.with_rail_room(f.size, rail_right));
        f.settle();
        click_text(&mut f, "More settings");
        f.settle();
        let at = |f: &Frames, words: &str| {
            let found = f.placed.iter().find(|(text, ..)| text == words);
            found.map(|(_, rect, _)| rect.top())
        };
        let title = |f: &Frames| {
            let rows = f.ctx.content_rect().center().x;
            let found = |t: &&(String, Rect, Rect)| t.0 == "Presets" && t.1.left() > rows;
            f.placed.iter().find(found).map(|(_, rect, _)| rect.top())
        };
        // Gives where the list was with the finger still down.
        let drag_or_flick = |f: &mut Frames, x: f32, by: f32, flick: bool| {
            let from = Pos2::new(x, f.size.y * 0.6);
            let touch = |phase, pos| egui::Event::Touch {
                device_id: egui::TouchDeviceId(1),
                id: egui::TouchId(1),
                phase,
                pos,
                force: None,
            };
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            // The previous click ended at another position. Move without dragging first.
            f.frame(vec![egui::Event::PointerMoved(from)]);
            f.frame(vec![
                touch(egui::TouchPhase::Start, from),
                egui::Event::PointerMoved(from),
                button(from, true),
            ]);
            for step in 1..=10 {
                if flick {
                    f.time -= 0.04;
                }
                let to = from + vec2(0.0, by * step as f32 / 10.0);
                f.frame(vec![
                    touch(egui::TouchPhase::Move, to),
                    egui::Event::PointerMoved(to),
                ]);
            }
            // Lift immediately for a flick, otherwise hold still before releasing.
            if flick {
                f.time -= 0.04;
                let end = from + vec2(0.0, by);
                f.frame(vec![
                    touch(egui::TouchPhase::End, end),
                    button(end, false),
                    egui::Event::PointerGone,
                ]);
                return at(f, "Controller");
            }
            for _ in 0..20 {
                f.frame(Vec::new());
            }
            let held = at(f, "Controller");
            let end = from + vec2(0.0, by);
            f.frame(vec![
                touch(egui::TouchPhase::End, end),
                button(end, false),
                egui::Event::PointerGone,
            ]);
            // What was pulled past its end is back.
            for _ in 0..40 {
                f.frame(Vec::new());
            }
            held
        };
        let drag = |f: &mut Frames, x, by| drag_or_flick(f, x, by, false);
        let (left, right) = (f.size.x * 0.25, f.size.x * 0.65);
        // egui's areas follow a finger from the second touch on: the first one names the touch screen.
        drag(&mut f, right, 0.0);
        let (list, rows) = (at(&f, "Controller"), title(&f));
        assert!(list.is_some() && rows.is_some(), "{:?}", f.drawn);
        // With the rows at their top only the list passes beneath the bar, which then needs a ground there.
        let ground = |f: &Frames| {
            let (canvas, end) = (frame::canvas(&f.ctx), frame::bar_end(&f.ctx));
            f.shapes.iter().rposition(|c| {
                matches!(&c.shape, egui::Shape::Rect(r) if r.fill == canvas
                    && r.rect.top() <= 0.0
                    && (r.rect.bottom() - end).abs() < 0.5
                    && r.rect.x_range().contains(left)
                    && r.rect.right() < right)
            })
        };
        let entry = |f: &Frames| {
            f.shapes.iter().rposition(
                |c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == "Controller"),
            )
        };
        assert!(ground(&f).is_none(), "nothing to cover yet at {zoom}");
        drag(&mut f, left, -60.0);
        assert!(at(&f, "Controller") < list && title(&f) == rows);
        assert!(
            ground(&f).is_some() && ground(&f) > entry(&f),
            "the bar covers the list at {zoom}"
        );
        drag(&mut f, left, 60.0);
        assert_eq!(at(&f, "Controller"), list, "back at {zoom}");
        drag(&mut f, right, -60.0);
        assert_eq!(at(&f, "Controller"), list, "the list stays at {zoom}");
        let moved = title(&f);
        assert!(
            moved < rows,
            "the rows scroll at {zoom}: {rows:?} {moved:?}"
        );
        drag(&mut f, left, -60.0);
        assert!(at(&f, "Controller") < list, "the list scrolls at {zoom}");
        assert_eq!(title(&f), moved, "the rows stay at {zoom}");
        // Its last entry comes clear of the window's end, and what is under the finger still opens.
        for _ in 0..8 {
            drag(&mut f, left, -200.0);
        }
        let last = at(&f, "Expert").expect("the last section");
        assert!(last < f.size.y - 40.0 / zoom, "at {zoom}: {last}");
        assert_eq!(title(&f), moved, "still, at the list's end");
        // The rows pulled past their top take nothing along either.
        let list = at(&f, "Controller");
        let held = drag(&mut f, right, 400.0);
        assert!(f.l.page_scrolled < 1.0, "at {zoom}");
        assert_eq!(
            held, list,
            "the list stays while the page is pulled at {zoom}"
        );
        assert_eq!(at(&f, "Controller"), list, "at {zoom}");
        click_text(&mut f, "Expert");
        assert_eq!(f.l.settings_view.section, "Expert");
        f.settle();
        let before = f.l.settings_view.section;
        let released = drag_or_flick(&mut f, left, 35.0, true);
        f.time -= 0.04;
        f.frame(Vec::new());
        let next = at(&f, "Controller");
        assert!(
            next > released,
            "list coasts at {zoom}: {released:?} to {next:?}"
        );
        let target = f
            .placed
            .iter()
            .find(|(name, rect, _)| {
                SETTINGS_SECTIONS.contains(&name.as_str())
                    && name != before
                    && rect.center().x < f.size.x / 2.0
                    && (0.35..0.65).contains(&(rect.center().y / f.size.y))
            })
            .expect("visible section in the middle of the side list")
            .0
            .clone();
        click_text(&mut f, &target);
        assert_eq!(f.l.settings_view.section, before, "first tap stops motion");
        let stopped = at(&f, &target);
        f.settle();
        assert_eq!(at(&f, &target), stopped, "the list stopped at {zoom}");
        click_text(&mut f, &target);
        assert_eq!(f.l.settings_view.section, target, "at {zoom}, {stopped:?}");
    }
}
