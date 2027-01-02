//! Settings rail, quick-screen return, and per-section fold tests.

use super::*;

#[test]
fn quick_screen_details_return_to_the_button_on_back() {
    for (width, toolbar) in [(700.0, false), (700.0, true), (1280.0, false)] {
        let mut f = fresh_settings(width);
        open_page(&mut f, "Quick settings");
        click_text(&mut f, "Details");
        assert_eq!(f.l.settings_view.section, "Video");
        if toolbar {
            let back = f.ctx.read_response(Id::unique("back")).expect("Back");
            f.click_at(back.rect.center(), egui::PointerButton::Primary);
        } else {
            f.press(Key::Escape);
        }
        assert_eq!(f.l.settings_view.section, "Quick settings");
        assert!(focus_shows(&f, "Details"), "at {width}");
    }
}

#[test]
fn direct_video_back_returns_to_the_section_list() {
    let mut f = fresh_settings(700.0);
    click_text(&mut f, "More settings");
    open_page(&mut f, "Video");
    f.press(Key::Escape);
    assert!(!f.l.settings_view.page_open && focus_shows(&f, "Video"));
}

#[test]
fn rail_selection_cancels_the_quick_settings_return() {
    let mut f = fresh_settings(1280.0);
    click_text(&mut f, "Details");
    assert_eq!(f.l.settings_view.section, "Video");
    click_text(&mut f, "Audio");
    assert_eq!(f.l.settings_view.section, "Audio");
    assert!(!f.l.escape_search());
}

/// A first visit opens Quick settings and lists the five main sections.
/// More settings unfolds Profiles and the sections of detail under them, and folds them again.
#[test]
fn the_list_is_simple_first_and_more_settings_unfolds_the_rest() {
    for width in [1280.0, 800.0] {
        let mut f = fresh_settings(width);
        assert_eq!(f.l.settings_view.section, "Quick settings", "at {width}");
        assert!(shows(&f, "Quick settings") && shows(&f, "All PCs and games"));
        assert!(!shows(&f, "Manage profiles"));
        assert_eq!(shows(&f, "Stream smoothness"), width >= 860.0);
        assert_eq!(rail_entries(&f), RAIL_SIMPLE, "at {width}");
        // A narrow window shows the list alone; the section is a page after it.
        let narrow = width < 860.0;
        assert_eq!(setting_keys(&f).is_empty(), narrow, "at {width}");
        open_page(&mut f, "Quick settings");
        assert_eq!(
            setting_keys(&f),
            [
                "simple_smoothness",
                "bitrate_kbps",
                "simple_picture",
                "simple_hdr",
                "audio",
                "microphone",
                "controllers",
            ]
        );
        // Every row stands in one of the four groups, at any width.
        let heads: Vec<&str> = f
            .drawn
            .iter()
            .map(String::as_str)
            .filter(|t| ["Smoothness", "Picture", "Sound", "Controls"].contains(t))
            .collect();
        assert_eq!(
            heads,
            ["Smoothness", "Picture", "Sound", "Controls"],
            "at {width}"
        );
        assert!(shows(&f, "Quick settings") && shows(&f, "All PCs and games"));
        if narrow {
            f.press(Key::Escape);
        }
        click_text(&mut f, "More settings");
        assert_eq!(rail_entries(&f), RAIL_ALL, "at {width}");
        click_text(&mut f, "Display & image");
        assert!(
            f.l.settings_view.section == "Display & image" && !shows(&f, "Stream smoothness"),
            "{:?}",
            f.drawn
        );
        if narrow {
            f.press(Key::Escape);
        }
        // Folding while a section behind the fold is open goes back to the first section: the list
        // never hides what the rows show.
        click_text(&mut f, "More settings");
        assert_eq!(rail_entries(&f), RAIL_SIMPLE, "at {width}");
        assert_eq!(f.l.settings_view.section, "Quick settings", "at {width}");
    }
}

/// Changing a default uses the same stored setting as Video. Opening a PC or game edits a layer.
#[test]
fn essentials_keep_defaults_separate_from_pc_and_game_edits() {
    for game_scope in [false, true] {
        let mut f = Frames::with(
            record("Den PC", true, false),
            Reach::Online,
            Some(answer(true, 7)),
            vec![game(7)],
        );
        f.size = vec2(1280.0, 1200.0);
        f.l.go(Screen::Settings);
        f.settle();
        // A focused row reveals its hint and moves the following controls. Use the
        // live selector position instead of the label's position before the first move.
        let mut target = None;
        for _ in 0..12 {
            let focus = f
                .ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id));
            let row = f.placed.iter().find(|(t, ..)| t == "Bitrate").unwrap().1;
            if let Some(focus) = focus
                && f.placed.iter().any(|(t, r, _)| {
                    t == "Auto" && in_row(&f, row, *r) && focus.rect.contains(r.center())
                })
            {
                target = Some(focus);
                break;
            }
            f.press(Key::ArrowDown);
            f.settle();
        }
        let selector = target.expect("D-pad reaches the bitrate selector");
        assert!(
            selector.rect.height() >= 48.,
            "touch target {:?}",
            selector.rect
        );
        f.press(Key::Enter);
        f.settle();
        assert!(shows(&f, "Adjust sooner") && shows(&f, "Manual"));
        click_last(&mut f, "Manual");
        f.settle();
        assert_eq!(
            f.l.settings.lower_bitrate,
            nightjar_policy::choices::LowerBitrate::Keep
        );
        assert!(f.l.settings.bitrate_kbps > 0 && shows(&f, "Bitrate"));
        let defaults = f.l.settings.clone();
        click_text(&mut f, "All PCs and games");
        f.settle();
        let name = if game_scope { "Game" } else { "Den PC" };
        let item = f
            .placed
            .iter()
            .filter(|(label, ..)| label == name)
            .map(|p| p.1)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("paired PC or game in the picker");
        f.click_at(item.center(), egui::PointerButton::Primary);
        f.settle();
        let pc = f.hosts.list[0].id;
        assert_eq!(
            f.l.screen,
            if game_scope {
                Screen::AppSettings(pc)
            } else {
                Screen::HostSettings(pc)
            }
        );
        assert!(shows(&f, "Settings you leave unchanged use your defaults."));
        assert!(f.l.edit_overrides.is_empty() && f.l.settings == defaults);
    }
}

/// More settings stays as the user left it across restarts, as on Android: choosing it saves the
/// choice and a launcher started from the saved settings opens with it unfolded. A section behind
/// the fold that a link or a search shows unfolds it for that visit and saves nothing.
#[test]
fn more_settings_is_remembered_but_a_link_or_search_unfold_is_not() {
    let mut f = fresh_settings(1280.0);
    let commands = click_text(&mut f, "More settings");
    assert!(
        f.l.settings.settings_more_open,
        "the choice is kept in settings.json"
    );
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "and saved"
    );
    let saved = serde_json::to_string(&f.l.settings).unwrap();
    let mut again = Frames::new(record("PC", true, false), Reach::Online);
    again.size = vec2(1280.0, 4000.0);
    again.l = launcher(false, false);
    again.l.settings = serde_json::from_str(&saved).unwrap();
    again.l.settings_view = crate::ui::settings::SettingsView::remembered(
        again.l.settings.settings_more_open,
        &again.l.settings.settings_more_sections,
    );
    again.l.go(Screen::Settings);
    again.settle();
    assert_eq!(
        rail_entries(&again),
        RAIL_ALL,
        "a new start opens with it unfolded"
    );
    assert!(
        Launcher::new(
            again.l.settings.clone(),
            Profiles::default(),
            crate::shortcuts::Shortcuts::default(),
            again.l.display
        )
        .settings_view
        .rail_more,
        "Launcher::new reads it"
    );
    // Folding it again is remembered too.
    click_text(&mut again, "More settings");
    assert!(!again.l.settings.settings_more_open);
    assert_eq!(rail_entries(&again), RAIL_SIMPLE);

    // A link to a section behind the fold, and a search: shown for the visit, nothing saved.
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.section = "Streaming";
    let mut commands = f.settle();
    assert_eq!(rail_entries(&f), RAIL_ALL);
    f.l.settings_view.query = "bitrate".into();
    commands.extend(f.settle());
    f.l.settings_view.query.clear();
    commands.extend(f.settle());
    assert!(
        !f.l.settings.settings_more_open && !f.l.settings_view.rail_more,
        "an unfold for a visit is not the user's choice"
    );
    assert!(
        !commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "nothing is saved for it"
    );
    // Reset all leaves it as it is: it is no setting.
    let kept = Settings {
        settings_more_open: true,
        settings_more_sections: vec!["Video".into()],
        setup_card_host: Some(7),
        setup_card_seen: true,
        control_center_opened: true,
        menu_hint_shown: true,
        work_browser_seconds: 86_400,
        input_monitoring_help_hidden: true,
        fps: 120,
        ..Settings::default()
    };
    let reset = crate::ui::settings::reset_to_defaults(&kept, false);
    assert_eq!(
        (
            reset.fps,
            reset.settings_more_open,
            reset.settings_more_sections,
            reset.setup_card_host,
            reset.setup_card_seen
        ),
        (
            Settings::default().fps,
            true,
            vec!["Video".into()],
            Some(7),
            true
        )
    );
    assert!(reset.control_center_opened && reset.menu_hint_shown);
    assert!(reset.input_monitoring_help_hidden);
    assert_eq!(reset.work_browser_seconds, 86_400);
}

#[test]
fn per_section_more_fold_is_remembered_and_customized_folded_rows_stay_visible() {
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.section = "Video";
    f.settle();
    // With default settings, folded Video rows sit behind "More Video settings".
    assert!(
        !shows(&f, "Frame Warp"),
        "default folded row starts hidden behind More Video settings"
    );
    let more_label = fold_words(&f).expect("More Video settings fold row");
    assert!(
        more_label.starts_with("More Video settings"),
        "{more_label}"
    );
    let commands = click_text(&mut f, &more_label);
    assert!(
        f.l.settings
            .settings_more_sections
            .iter()
            .any(|s| s == "Video"),
        "expanded section fold is recorded in settings_more_sections"
    );
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "toggling a section fold saves settings"
    );
    assert!(shows(&f, "Frame Warp"));

    // A fresh launcher restored from saved settings opens Video with its fold already expanded.
    let saved = serde_json::to_string(&f.l.settings).unwrap();
    let restored: Settings = serde_json::from_str(&saved).unwrap();
    let mut again = Frames::new(record("PC", true, false), Reach::Online);
    again.size = vec2(1280.0, 4000.0);
    again.l = Launcher::new(
        restored,
        Profiles::default(),
        crate::shortcuts::Shortcuts::default(),
        again.l.display,
    );
    again.l.go(Screen::Settings);
    again.l.settings_view.section = "Video";
    again.settle();
    assert!(
        shows(&again, "Frame Warp"),
        "remembered section fold stays open across restarts"
    );

    // Even with the section fold closed, a customized folded setting stays surfaced (#422).
    let mut custom = fresh_settings(1280.0);
    custom.l.settings.frame_warp = true;
    custom.l.settings_view.section = "Video";
    custom.settle();
    assert!(
        !custom.l.settings_view.more[1],
        "Video section fold remains closed"
    );
    assert!(
        shows(&custom, "Frame Warp"),
        "customized folded row stays surfaced outside More Video settings"
    );
    assert!(
        !shows(&custom, "Native hardware decoders"),
        "uncustomized folded rows remain behind More Video settings"
    );

    // The global assistant choice stays on its own page, even when customized.
    let mut adv = fresh_settings(1280.0);
    adv.l.settings.mcp_allow_requests = true;
    in_section(&mut adv, "Expert");
    assert!(!shows(&adv, "Allow requests"));
    in_section(&mut adv, "AI assistant");
    assert!(shows(&adv, "Allow requests"));
    assert!(fold_words(&adv).is_none());
}

/// Nothing is out of reach behind the fold: a section opened from elsewhere shows with its entry,
/// a search lists every section with its count, and a controller walks into the fold.
#[test]
fn a_section_behind_more_settings_shows_with_its_entry() {
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.section = "Streaming";
    f.settle();
    assert_eq!(rail_entries(&f), RAIL_ALL);
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    let listed = rail_entries(&f);
    assert!(
        listed.contains(&"Video") && !listed.contains(&"More settings"),
        "a search looks in every section: {listed:?}"
    );
    f.l.settings_view.query.clear();
    f.settle();
    assert_eq!(
        rail_entries(&f),
        RAIL_SIMPLE,
        "the search over, the list is as it was"
    );
    // The D-pad: from the rows left to the list, down to More settings, A unfolds it, down again
    // reaches Profiles.
    let mut f = fresh_settings(1280.0);
    f.press(Key::ArrowLeft);
    assert!(
        focus_to(&mut f, Key::ArrowDown, "More settings"),
        "Down reaches More settings"
    );
    f.press(Key::Enter);
    assert_eq!(rail_entries(&f), RAIL_ALL);
    assert!(
        focus_to(&mut f, Key::ArrowDown, "Profiles"),
        "Down walks into what it unfolded"
    );
}

/// A PC's settings open on Video; the main settings, opened after them, are simple again.
#[test]
fn a_pcs_settings_do_not_unfold_the_main_list() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert_eq!(f.l.settings_view.section, "Video");
    f.l.go(Screen::Settings);
    f.settle();
    assert_eq!(f.l.settings_view.section, "Quick settings");
    assert_eq!(rail_entries(&f), RAIL_SIMPLE);
    // The fold stays open but a new visit goes back to the defaults.
    click_text(&mut f, "More settings");
    click_text(&mut f, "Video");
    f.l.go(Screen::Home);
    f.settle();
    f.l.go(Screen::Settings);
    f.settle();
    assert_eq!(f.l.settings_view.section, "Quick settings");
    assert_eq!(rail_entries(&f), RAIL_ALL);
}

/// A PC's, game's or profile's settings are the detail already: every section they have, no fold.
#[test]
fn a_pcs_settings_list_every_section_without_a_fold() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    // Expert includes the PC's codec settings. Debug follows the same rule as in main Settings.
    assert_eq!(
        rail_entries(&f),
        [
            "Video",
            "Display & image",
            "Controller",
            "Mouse & keyboard",
            "Audio",
            "Streaming",
            "Expert"
        ]
    );
}



/// An open section's rows stay in the card under its main rows, and the fold row is its last line:
/// "Fewer … settings" sits under every row it opened.
#[test]
fn an_open_sections_fold_row_is_its_last_line() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let words = fold_words(&f).expect("Video has a fold");
    assert!(words.starts_with("Fewer "), "{words}");
    let fold = f
        .placed
        .iter()
        .find(|(t, ..)| *t == words)
        .map(|p| p.1)
        .unwrap();
    let below: Vec<&String> = f
        .placed
        .iter()
        .filter(|(t, r, _)| {
            *t != words && (r.left() - fold.left()).abs() < 30.0 && r.top() > fold.bottom()
        })
        .map(|p| &p.0)
        .collect();
    assert!(
        below.is_empty(),
        "nothing of the section under its fold row: {below:?}"
    );
    assert!(
        f.l.settings_view.drawn.iter().any(|(_, folded)| *folded),
        "the opened rows are drawn"
    );
}
