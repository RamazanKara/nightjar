//! Settings search, shared search questions, hints, focus ring, and keyboard controls tests.

use super::*;

/// Selecting the current scope gives focus back to its trigger. On webOS
/// the Magic Remote pointer hides the ring, the remote arrows and D-pad restore it.
#[test]
fn webos_pointer_click_hides_the_scope_ring_until_navigation() {
    use crate::input_source::InputSource;
    let mut f = fresh_settings(1280.0);
    f.l.tv = true;
    f.size = vec2(1280.0, 720.0);
    let scope = "All PCs and games";
    // Around the focused control: the cards' icons have the ring's colour too.
    let ring = |f: &Frames| {
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .expect("a focused control")
            .rect;
        meshes_holding(&f.shapes, shade::FOCUS_RING_COLOR.get())
            .iter()
            .any(|ring| ring.expand(1.0).contains_rect(focused))
    };
    for nav in [
        InputSource::Remote,
        InputSource::Pad(crate::glyphs::Style::Xbox),
    ] {
        f.l.input_source = InputSource::None;
        f.l.clicked = true;
        f.l.set_pointer_context(&f.ctx, Default::default());
        f.settle();
        click_text(&mut f, scope);
        assert!(shows(&f, "Manage profiles"));
        click_last(&mut f, scope);
        assert!(!shows(&f, "Manage profiles"));
        assert_eq!(
            f.ctx.memory(|m| m.focused()),
            Some(Id::unique("settings-scope"))
        );
        assert!(!ring(&f));

        f.l.input_source = nav;
        f.l.set_pointer_context(&f.ctx, Default::default());
        f.press(Key::ArrowDown);
        assert!(ring(&f), "{nav:?}");
        f.l.input_source = InputSource::None;
        f.l.set_pointer_context(&f.ctx, Default::default());
        f.frame(vec![egui::Event::PointerMoved(pos2(5.0, 5.0))]);
        assert!(ring(&f), "motion after {nav:?}");
    }
}



#[test]
fn the_d_pad_scrolls_each_row_it_reaches_into_view() {
    // The main settings and a PC's own, on a window too short for a section. Video, the first, is
    // short at its defaults (its developer rows sit in Debug, its dependent rows hide), so its fold
    // is open and Automatic quality shows the two rows that follow it.
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 600.0);
    f.l.settings = Settings {
        adaptive_quality: crate::config::QualityMode::Motion,
        ..Settings::default()
    };
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    let id = f.hosts.list[0].id;
    for page in [Screen::Settings, Screen::HostSettings(id)] {
        if page == Screen::Settings {
            f.l.go(page)
        } else {
            f.l.open_host_settings(id, &f.hosts.list[0])
        }
        // Video is behind More settings on the main settings; a PC's own open on it.
        (f.l.settings_view.rail_more, f.l.settings_view.section) = (true, "Video");
        f.settle();
        let first = f
            .ctx
            .memory(|m| m.focused())
            .expect("the first row has focus");
        let top = f.ctx.read_response(first).expect("laid out").rect.top();
        let mut reached = std::collections::HashSet::new();
        for _ in 0..24 {
            f.press(Key::ArrowDown);
            // The scroll animates.
            f.settle();
            f.settle();
            let focused = f.ctx.memory(|m| m.focused()).expect("a row has focus");
            reached.insert(focused);
            let rect = f.ctx.read_response(focused).expect("laid out").rect;
            assert!(
                rect.top() >= 0.0 && rect.bottom() <= f.size.y,
                "{page:?}: the focused row {rect:?} is in the window"
            );
        }
        let moved = top - f.ctx.read_response(first).expect("laid out").rect.top();
        assert!(
            reached.len() > 6 && moved > 100.0,
            "{page:?}: Down went past the window's edge and the page scrolled ({} rows, {moved})",
            reached.len()
        );
    }
}

#[test]
fn the_search_finds_rows_in_every_section_and_says_when_nothing_matches() {
    let mut f = settings_with(Settings {
        microphone: true,
        ..Settings::default()
    });
    f.l.settings_view.query = "microphone".into();
    f.settle();
    // Rows behind a closed fold too.
    for text in [
        "Results for “microphone”",
        "Audio",
        "Microphone forwarding",
        "Echo cancellation",
        "Microphone gain",
        "Controller",
        "USB DualSense audio and haptics",
    ] {
        assert!(shows(&f, text), "{text} is found: {:?}", f.drawn);
    }
    assert!(
        !shows(&f, "Resolution") && !shows(&f, "Audio channels"),
        "rows without the word hide: {:?}",
        f.drawn
    );
    assert_eq!(fold_words(&f), None, "a search draws no fold");
    // A section's name finds its rows; every word must match somewhere.
    f.l.settings_view.query = "audio channels".into();
    f.settle();
    assert!(
        shows(&f, "Audio channels") && !shows(&f, "Microphone forwarding"),
        "{:?}",
        f.drawn
    );
    f.l.settings_view.query = "zzzz".into();
    f.settle();
    assert!(
        shows(&f, "No settings match “zzzz”") && !shows(&f, "Audio channels"),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Clear search");
    assert!(
        f.l.settings_view.query.is_empty() && shows(&f, "Resolution"),
        "Clear search goes back to the section: {:?}",
        f.drawn
    );
}

/// A TV's app lends no USB devices, and says where that works to whoever looks for it.
#[test]
fn a_search_for_a_wheel_on_a_tv_says_where_it_works() {
    let line = "Controllers work through the stream. For a wheel or stick, use Nightjar on a computer, Android or Android TV.";
    let mut f = settings_with(Settings::default());
    for (tv, query, said) in [
        (true, "USB", true),
        (true, "racing wheel", true),
        (true, "zzzz", false),
        (true, "volume", false),
        (false, "USB", false),
    ] {
        f.l.tv = tv;
        f.l.settings_view.query = query.into();
        f.settle();
        assert_eq!(shows(&f, line), said, "{query}: {:?}", f.drawn);
        assert!(!said || !shows(&f, "Ask about USB devices"));
    }
}

/// The rows are not offered in a Flatpak, on a phone or on a TV.
#[test]
fn client_command_rows_are_hidden_when_this_nightjar_does_not_offer_them() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "command".into();
    f.settle();
    for row in ["Start command", "End command", "Wait until finished"] {
        assert!(shows(&f, row), "{row}: {:?}", f.drawn);
    }
    f.l.client_commands = false;
    f.settle();
    assert!(
        !shows(&f, "Start command")
            && !shows(&f, "End command")
            && !shows(&f, "Wait until finished"),
        "{:?}",
        f.drawn
    );
}

#[test]
fn command_fields_clamp_to_narrow_width_and_wait_row_requires_start_command() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Streaming";
    f.settle();
    assert!(
        !shows(&f, "Start command")
            && !shows(&f, "End command")
            && !shows(&f, "Wait until finished"),
        "Start and end commands should be folded under More at defaults: {:?}",
        f.drawn
    );

    // Opening Streaming's More fold reveals Start/End commands while keeping Wait until finished hidden until needed.
    let more_label = fold_words(&f).expect("More Streaming settings fold row");
    click_text(&mut f, &more_label);
    f.settle();
    assert!(
        shows(&f, "Start command") && shows(&f, "End command"),
        "expected Start and End commands inside Streaming's More fold: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Wait until finished"),
        "Wait until finished should be hidden while Start command is empty: {:?}",
        f.drawn
    );

    // Turning Wait until finished on without a Start command keeps the row visible with its note.
    f.l.settings.client_command_start = "   ".into();
    f.l.settings.client_command_wait = true;
    f.settle();
    assert!(shows(&f, "Wait until finished"), "{:?}", f.drawn);
    assert!(
        shows(&f, "Not used without Start command"),
        "expected applicability note when Start command is blank: {:?}",
        f.drawn
    );

    // Setting a Start command makes Wait until finished apply cleanly without the unused note.
    f.l.settings.client_command_start = "echo hi".into();
    f.settle();
    assert!(shows(&f, "Wait until finished"), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Not used without Start command"),
        "note must clear once Start command is non-empty: {:?}",
        f.drawn
    );

    // On a narrow window, Start/End command inputs and the SteamGridDB key input stay within bounds.
    f.size = vec2(280.0, 4000.0);
    f.l.settings_view.page_open = true;
    f.settle();
    let start_rect = f
        .ctx
        .read_response(Id::unique("client command start"))
        .expect("start command input")
        .rect;
    let end_rect = f
        .ctx
        .read_response(Id::unique("client command end"))
        .expect("end command input")
        .rect;
    assert!(
        start_rect.right() <= f.size.x && start_rect.width() < 280.0,
        "Start command TextEdit overflowed narrow window: {start_rect:?}"
    );
    assert!(
        end_rect.right() <= f.size.x && end_rect.width() < 280.0,
        "End command TextEdit overflowed narrow window: {end_rect:?}"
    );

    f.size = vec2(240.0, 4000.0);
    f.l.game_info_keys.steamgriddb = "sample-key".into();
    f.l.settings_view.section = "Expert";
    f.l.settings_view.page_open = true;
    f.settle();
    let art_rect = f
        .ctx
        .read_response(Id::unique("game info artwork key"))
        .expect("SteamGridDB key input")
        .rect;
    assert!(
        art_rect.right() <= f.size.x && art_rect.width() < 240.0,
        "SteamGridDB TextEdit overflowed narrow window: {art_rect:?}"
    );
}

/// The Ctrl+F hint shows only where the empty field's placeholder leaves it room, in every language.
#[test]
fn the_ctrl_f_hint_never_covers_the_search_placeholder() {
    let mut f = settings_with(Settings::default());
    for language in crate::config::Language::ALL
        .into_iter()
        .filter(|l| *l != crate::config::Language::System)
    {
        f.l.settings.language = language;
        for width in [640.0, 800.0, 1024.0, 1280.0] {
            f.size = vec2(width, 4000.0);
            // The field is on the list where that has a page of its own.
            f.l.settings_view.page_open = false;
            f.settle();
            let at = |text: &str| {
                f.placed
                    .iter()
                    .find(|(t, ..)| t == text)
                    .map(|(_, r, _)| *r)
            };
            let hint = at(tr("Search settings")).unwrap_or_else(|| {
                panic!("{language:?} at {width}: no placeholder in {:?}", f.drawn)
            });
            if let Some(key) = at(tr("Ctrl+F")) {
                assert!(
                    hint.right() + 8.0 <= key.left(),
                    "{language:?} at {width}: the placeholder {hint:?} runs into Ctrl+F {key:?}"
                );
            }
        }
    }
}

#[test]
fn ctrl_f_reaches_the_search_and_escape_leaves_it_before_the_page() {
    let mut f = settings_with(Settings::default());
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("settings-search")),
        "Ctrl+F focuses the search"
    );
    f.frame(vec![egui::Event::Text("hdr".into())]);
    f.settle();
    assert_eq!(f.l.settings_view.query, "hdr");
    assert!(
        shows(&f, "HDR") && !shows(&f, "Resolution"),
        "{:?}",
        f.drawn
    );
    // Escape leaves the field, then clears the search, then leaves the page.
    let commands = f.press(Key::Escape);
    assert!(
        f.l.screen == Screen::Settings && commands.is_empty() && f.l.settings_view.query == "hdr",
        "{}",
        commands.len()
    );
    let commands = f.press(Key::Escape);
    assert!(
        f.l.screen == Screen::Settings && commands.is_empty() && f.l.settings_view.query.is_empty(),
        "{}",
        commands.len()
    );
    let commands = f.press(Key::Escape);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "then Escape leaves"
    );
}

#[test]
fn a_section_opens_from_its_entry_by_mouse_and_by_controller() {
    let mut f = settings_with(Settings::default());
    assert!(shows(&f, "Resolution") && !shows(&f, "Audio channels"));
    click_text(&mut f, "Audio");
    assert!(
        shows(&f, "Audio channels") && !shows(&f, "Resolution"),
        "{:?}",
        f.drawn
    );
    // The D-pad: from the rows left to the list, down to Streaming, A opens it.
    f.l.go(Screen::Settings);
    f.l.settings_view.section = "Video";
    f.settle();
    f.press(Key::ArrowLeft);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .map(|r| r.rect);
    let rows = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Resolution")
        .expect("the first row")
        .1;
    assert!(
        focused.is_some_and(|r| r.right() < rows.left()),
        "Left reaches the search or the list: {focused:?}"
    );
    assert!(
        focus_to(&mut f, Key::ArrowDown, "Streaming"),
        "Down walks the list"
    );
    f.press(Key::Enter);
    assert!(
        shows(&f, "Performance overlay") && !shows(&f, "Resolution"),
        "{:?}",
        f.drawn
    );
    // Opening a section during a search ends the search.
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    click_text(&mut f, "Audio");
    assert!(
        f.l.settings_view.query.is_empty() && shows(&f, "Audio channels"),
        "{:?}",
        f.drawn
    );
}

#[test]
fn controller_overlay_and_color_tuning_open_with_their_sections_more_row() {
    let mut f = settings_with(Settings {
        overlay: true,
        ..Settings::default()
    });
    for (section, main, tuning) in [
        (
            "Controller",
            "rumble_feel",
            &["trigger_deadzone", "stream_menu_buttons"][..],
        ),
        (
            "Streaming",
            "overlay",
            &["overlay_position", "overlay_size", "overlay_panel_opacity"],
        ),
        ("Expert", "codec", &["prefer_yuv444", "sdr_10bit"]),
    ] {
        in_section(&mut f, section);
        let closed = setting_keys(&f);
        assert!(closed.contains(&main), "{section}: {closed:?}");
        let more = fold_words(&f).expect("a More row");
        click_text(&mut f, &more);
        let open = &f.l.settings_view.drawn;
        for key in tuning {
            assert!(!closed.contains(key), "{section}: {closed:?}");
            assert!(open.contains(&(*key, true)), "{section}: {open:?}");
        }
        let first = open.iter().position(|(_, folded)| *folded).unwrap();
        assert!(
            open[first..].iter().all(|(key, _)| !main_row(key)),
            "{section}: {open:?}"
        );
    }
    f.l.settings.hdr = true;
    f.settle();
    assert!(f.l.settings_view.drawn.contains(&("hdr_format", true)));
    assert!(!setting_keys(&f).contains(&"sdr_10bit"));
}

/// Each section shows its main rows (Android's `settings_tiers.xml`), then one row that says how
/// many more it holds and opens them; it closes them again. A search finds folded rows anyway.
#[test]
fn a_sections_fold_counts_its_rows_and_opens_and_closes() {
    let mut f = settings_with(Settings::default());
    let video = SETTINGS_SECTIONS
        .iter()
        .position(|s| *s == "Video")
        .unwrap();
    assert_eq!(
        f.l.settings_view.more,
        [false; crate::ui::settings::SECTION_COUNT]
    );
    assert!(
        f.l.settings_view.drawn.iter().all(|(_, folded)| !folded),
        "only main rows: {:?}",
        f.l.settings_view.drawn
    );
    assert!(!shows(&f, "Frame Warp"), "{:?}", f.drawn);
    let more = fold_words(&f).expect("Video has a fold");
    click_text(&mut f, &more);
    assert!(
        f.l.settings_view.more[video]
            && shows(&f, "Fewer Video settings")
            && shows(&f, "Frame Warp"),
        "{:?}",
        f.drawn
    );
    let drawn = f.l.settings_view.drawn.clone();
    let folded = drawn.iter().filter(|(_, folded)| *folded).count();
    assert_eq!(
        more,
        format!("More Video settings ({folded})"),
        "the count is the rows it opens: {drawn:?}"
    );
    let first = drawn
        .iter()
        .position(|(_, folded)| *folded)
        .expect("a folded row");
    assert!(
        drawn[first..].iter().all(|(_, folded)| *folded),
        "the main rows come first: {drawn:?}"
    );
    // A fold is the section's own: Audio's stays closed.
    click_text(&mut f, "Audio");
    assert!(
        shows(&f, "Audio channels")
            && !shows(&f, "Mute audio")
            && fold_words(&f).is_some_and(|w| w.starts_with("More Audio settings")),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Video");
    click_text(&mut f, "Fewer Video settings");
    assert!(
        !f.l.settings_view.more[video] && !shows(&f, "Frame Warp"),
        "{:?}",
        f.drawn
    );
    // The search finds a folded row, and draws no fold.
    f.l.settings_view.query = "frame warp".into();
    f.settle();
    assert!(
        shows(&f, "Frame Warp") && fold_words(&f).is_none(),
        "{:?}",
        f.drawn
    );
}

/// `policy/search-questions.json`: what people type, which every app answers among its first three.
#[test]
fn the_shared_questions_are_answered_among_the_first_three() {
    let questions: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../../../policy/search-questions.json"))
            .expect("the questions");
    assert!(!questions.is_empty());
    let unique_asks: std::collections::BTreeSet<_> = questions
        .iter()
        .map(|q| q["ask"].as_str().expect("a question"))
        .collect();
    assert_eq!(unique_asks.len(), questions.len());
    let mut f = settings_with(Settings::default());
    f.l.sign_in = Some(false);
    f.l.tearing_supported = true;
    let mut rows = |typed: &str| -> Vec<&'static str> {
        f.l.settings_view.query = typed.into();
        f.settle();
        f.l.settings_view.drawn.iter().map(|(id, _)| *id).collect()
    };
    // Every row has an "e" somewhere: these are the ones this device offers.
    let offered = rows("e");
    let (mut asked, mut missed) = (0, Vec::new());
    for question in &questions {
        let ask = question["ask"].as_str().expect("a question");
        let wanted: Vec<&str> = question["desktop"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str())
            .filter(|id| offered.contains(id))
            .collect();
        if wanted.is_empty() {
            continue;
        }
        asked += 1;
        let first: Vec<&str> = rows(ask).into_iter().take(3).collect();
        if !first.iter().any(|id| wanted.contains(id)) {
            missed.push(format!("{ask}: {first:?}, not {wanted:?}"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
    assert!(asked >= 40, "asked {asked}, offered {offered:?}");
}

/// The best answer is the first row, says by which of people's words it was found, and no row is
/// drawn twice though a search draws them once for each rank.
#[test]
fn a_search_draws_each_row_once_best_first() {
    let mut f = settings_with(Settings {
        mcp_allow_requests: true,
        ..Settings::default()
    });
    f.l.settings_view.query = "judder".into();
    f.settle();
    assert!(shows(&f, "Also: judder"), "{:?}", f.drawn);
    for query in ["e", "hdr", "frame rate", "enable mcp computer use"] {
        f.l.settings_view.query = query.into();
        f.settle();
        let ids: Vec<&str> = f.l.settings_view.drawn.iter().map(|(id, _)| *id).collect();
        let once: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
        // The Control Center's four buttons have a row each and one name.
        let buttons = ids.iter().filter(|id| **id == "stream_menu_buttons");
        let buttons = buttons.count().saturating_sub(1);
        assert!(buttons <= 3, "{query}: {ids:?}");
        // Custom resolution and Bitrate share their setting with the row above them.
        let twice = ids.len() - once.len() - buttons;
        assert!(twice <= 2, "{query}: {ids:?}");
        let cards = f
            .drawn
            .iter()
            .filter(|t| *t == "Connect an assistant")
            .count();
        assert!(cards <= 1, "{query}: {cards} cards");
        assert_eq!(
            f.l.settings_view.found.iter().sum::<usize>(),
            ids.len(),
            "{query}"
        );
    }
    f.l.settings_view.query = "frame rate".into();
    f.settle();
    assert_eq!(f.l.settings_view.drawn[0].0, "fps");
}

/// A missing local helper must not produce a command using another installation.
#[test]
fn the_troubleshooting_card_says_which_program_it_needs() {
    let mut f = settings_with(Settings {
        mcp_allow_requests: true,
        ..Settings::default()
    });
    f.l.mcp_bridge_status = McpBridgeStatus::Ready;
    f.l.settings_view.query = "find stream problems".into();
    f.settle();
    assert!(shows(&f, "Allow requests"), "{:?}", f.drawn);
    assert!(shows(&f, "Connect an assistant"));
    assert!(shows(
        &f,
        "Nightjar could not find its assistant helper. Repair the installation and try again."
    ));
    assert!(!shows(&f, "Codex"));
}

#[test]
#[ignore = "renders the desktop assistant page with local test data"]
fn assistant_settings_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    let german = std::env::var_os("NIGHTJAR_SHOTS_DE").is_some();
    if german {
        crate::strings::set(crate::strings::Lang::De);
        f.l.settings.language = crate::config::Language::German;
    }
    f.native_ppp = 1.5;
    f.size = vec2(1280.0, 800.0);
    f.l.settings.mcp_allow_requests = true;
    f.l.mcp_bridge_status = McpBridgeStatus::Ready;
    f.ctx.data_mut(|d| {
        d.insert_temp(
            Id::unique("local Nightjar assistant helper"),
            Some(rubylight_native_api::mcp_ipc::setup::Setup {
                cursor: String::new(),
                vscode: String::new(),
                claude_code: String::new(),
                codex: String::new(),
                other: String::new(),
            }),
        )
    });
    f.l.open_settings_section("AI assistant");
    f.settle();
    f.shoot(&dir, "real-nightjar");
    f.l.assist.access = Some(rubylight_native_api::mcp_ipc::assist::AssistSnapshot {
        enabled: true,
        connected: true,
        grant: None,
        activity: Vec::new(),
        pending: Some(rubylight_native_api::mcp_ipc::assist::AssistPending {
            id: "demo".into(),
            client: if german {
                "Mein Assistent"
            } else {
                "My assistant"
            }
            .into(),
            reason: if german {
                "Finde heraus, warum der Stream ruckelt."
            } else {
                "Find out why the stream stutters."
            }
            .into(),
            remaining_seconds: 260,
        }),
    });
    f.settle();
    f.shoot(&dir, "real-nightjar-request");
}

#[test]
fn an_empty_search_offers_the_pages_that_answer_most_questions() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "teleport".into();
    f.settle();
    click_text(&mut f, "Connection test");
    f.settle();
    assert!(f.l.settings_view.query.is_empty());
    assert_eq!(f.l.settings_view.section, "Streaming");
    f.l.settings_view.query = "teleport".into();
    f.settle();
    click_text(&mut f, "Help");
    f.settle();
    assert_eq!(f.l.screen, Screen::Help);
}

/// A row shows its label and value; its hint comes whole while the pointer is over it or focus is in it.
#[test]
fn a_rows_hint_shows_on_hover_and_focus_only() {
    let mut f = settings_with(Settings::default());
    let (size_hint, rate_hint) = (
        "Video resolution sent by the PC. Higher looks sharper but needs more bandwidth and decoding power.",
        "Higher frame rates look smoother and use more bandwidth and decoding power.",
    );
    // Resolution has focus on arrival.
    assert!(
        shows(&f, size_hint) && !shows(&f, rate_hint),
        "{:?}",
        f.drawn
    );
    let y = |f: &Frames, text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == text)
            .unwrap_or_else(|| panic!("{text}"))
            .1
            .top()
    };
    let below = y(&f, "HDR");
    let rate = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Frame rate")
        .expect("the row")
        .1;
    f.frame(vec![egui::Event::PointerMoved(rate.center())]);
    f.settle();
    assert!(shows(&f, rate_hint), "{:?}", f.drawn);
    assert!(y(&f, "HDR") >= below - 0.5, "the rows below never move up");
    // In less room the hint takes the lines it needs: it is never cut, and no tooltip covers the next row.
    f.size = vec2(740.0, 4000.0);
    f.settle();
    let below = y(&f, "HDR");
    let rate = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Frame rate")
        .expect("the row")
        .1;
    f.frame(vec![egui::Event::PointerMoved(rate.center())]);
    f.settle();
    let hints: Vec<Rect> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == rate_hint)
        .map(|p| p.1)
        .collect();
    assert_eq!(hints.len(), 1, "in the row alone");
    assert!(!hint_elided(&f, rate_hint), "whole under a pointer");
    assert!(
        y(&f, "HDR") >= below - 0.5 && hints[0].bottom() < y(&f, "HDR"),
        "the row makes room for it: {:?}",
        hints[0]
    );
}

/// Whether the galley of `text` the last frame drew was cut short with "…".
fn hint_elided(f: &Frames, text: &str) -> bool {
    fn walk(shape: &egui::Shape, text: &str, out: &mut Option<bool>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, text, out)),
            egui::Shape::Text(t) if t.galley.job.text == text => *out = Some(t.galley.elided),
            _ => {}
        }
    }
    let mut out = None;
    f.shapes.iter().for_each(|c| walk(&c.shape, text, &mut out));
    out.unwrap_or_else(|| panic!("{text} is not drawn"))
}

/// At 1280 x 800, as the screenshots were taken, the focused Resolution row shows its whole hint,
/// the "when to change it" clause included.
#[test]
fn the_focused_rows_hint_is_drawn_whole_at_1280_by_800() {
    let mut f = settings_with(Settings::default());
    // Keys in the hand: under a pointer the row keeps its size and the hint one line.
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.size = vec2(1280.0, 800.0);
    f.settle();
    let size_hint = "Video resolution sent by the PC. Higher looks sharper but needs more bandwidth and decoding power.";
    assert!(
        shows(&f, size_hint),
        "Resolution has focus on arrival: {:?}",
        f.drawn
    );
    assert!(!hint_elided(&f, size_hint));
    let hint = f.placed.iter().find(|(t, ..)| t == size_hint).unwrap().1;
    let label = f.placed.iter().find(|(t, ..)| t == "Resolution").unwrap().1;
    assert!(
        hint.top() >= label.bottom() - 0.5,
        "under the label: {hint:?} {label:?}"
    );
}

#[test]
fn a_changed_row_offers_its_default_back() {
    let mut f = settings_with(Settings {
        fps: 120,
        ..Settings::default()
    });
    let resets: Vec<_> = f.placed.iter().filter(|(t, ..)| t == "Reset").collect();
    assert_eq!(
        resets.len(),
        1,
        "only the changed row has a Reset: {:?}",
        f.drawn
    );
    click_text(&mut f, "Reset");
    assert_eq!(f.l.settings.fps, Settings::default().fps);
    assert!(!shows(&f, "Reset") && f.l.settings_dirty, "{:?}", f.drawn);
}

#[test]
fn keyboard_space_accepts_a_choice_and_returns_to_the_row() {
    let mut f = settings_with(Settings {
        fps: 120,
        ..Settings::default()
    });
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.press(Key::ArrowDown);
    assert!(focus_shows(&f, "120 fps"));
    for key in [Key::Space, Key::ArrowDown, Key::ArrowDown, Key::Space] {
        f.press(key);
    }
    assert_eq!(f.l.settings.fps, 60);
    assert!(!egui::Popup::is_any_open(&f.ctx));
    assert!(focus_shows(&f, "60 fps"));
}

#[test]
fn keyboard_reset_returns_to_the_value_when_reset_disappears() {
    let mut f = settings_with(Settings {
        fps: 120,
        ..Settings::default()
    });
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.press(Key::ArrowDown);
    assert!(focus_shows(&f, "120 fps"));
    let value = f.ctx.memory(|m| m.focused());
    f.press(Key::ArrowLeft);
    assert!(focus_shows(&f, "Reset"));
    f.press(Key::Enter);
    assert_eq!(f.l.settings.fps, Settings::default().fps);
    assert!(!shows(&f, "Reset"));
    assert_eq!(f.ctx.memory(|m| m.focused()), value);
}

#[test]
fn keyboard_cancel_keeps_the_reset_result_and_its_focus() {
    let mut f = settings_with(Settings {
        fps: 120,
        ..Settings::default()
    });
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    f.frame(vec![egui::Event::Text("reset all settings".into())]);
    f.settle();
    f.press(Key::Escape);
    assert!(focus_shows(&f, "Reset all…"), "{:?}", f.drawn);
    for cancel in [Key::Enter, Key::Escape] {
        f.press(Key::Enter);
        assert!(focus_shows(&f, "Cancel"), "{:?}", f.drawn);
        f.press(cancel);
        assert_eq!(f.l.settings.fps, 120);
        assert_eq!(f.l.settings_view.query, "reset all settings");
        assert!(focus_shows(&f, "Reset all…"));
    }
}

#[test]
fn reset_all_asks_first_and_keeps_the_language() {
    let mut f = settings_with(Settings {
        fps: 120,
        hdr: true,
        language: Language::English,
        ..Settings::default()
    });
    click_text(&mut f, "App");
    let more = fold_words(&f).expect("App has a fold");
    click_text(&mut f, &more);
    click_text(&mut f, "Reset all…");
    assert!(
        shows(&f, "Reset all settings?") && shows(&f, "Cancel"),
        "{:?}",
        f.drawn
    );
    // The question says what stays.
    assert!(
        shows(
            &f,
            "Every setting on this page goes back to its default. Your language, PCs, games, profiles, PIN lock, controller buttons, shortcuts and anything not on this page stay as they are. This can’t be undone."
        ),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Cancel");
    assert!(
        f.l.settings.fps == 120 && shows(&f, "Reset all…"),
        "Cancel changes nothing"
    );
    // The cap for mobile data is on the page while one is set.
    f.l.profiles.mobile_limit_kbps = 5_000;
    f.settle();
    click_text(&mut f, "Reset all…");
    let commands = click_text(&mut f, "Reset all");
    assert_eq!(f.l.profiles.mobile_limit_kbps, 0);
    assert!(commands.iter().any(|c| matches!(c, Command::SaveProfiles)));
    assert_eq!(
        (f.l.settings.fps, f.l.settings.hdr, f.l.settings.language),
        (0, false, Language::English)
    );
    assert!(
        f.l.settings_dirty && shows(&f, "Reset all…"),
        "{:?}",
        f.drawn
    );
}
