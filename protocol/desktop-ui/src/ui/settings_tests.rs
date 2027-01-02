//! The settings page as people use it: sections and their folds, search, reset to default and the
//! PC and game layers, driven through whole frames like the launcher's other tests.

use super::*;
use crate::config::FramePacing;
use crate::ui::settings::{simple_apply, simple_caps, simple_state};
use nightjar_policy::choices::LowerBitrate;
use nightjar_policy::presets::{self, Preset};
use nightjar_policy::simple_profile as simple;

/// Main settings at their defaults but `changed`, on a tall window where a section never scrolls,
/// with "More settings" chosen and Video open: the whole list of sections and the rows most of
/// these tests are about. `fresh_settings` is the page as a first visit finds it.
fn settings_with(changed: Settings) -> Frames {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.l.settings = changed;
    f.l.settings_view.rail_more = true;
    f.l.settings_view.section = "Video";
    f.l.go(Screen::Settings);
    f.settle();
    f
}

/// Main settings as a first visit finds them, at `width`.
fn fresh_settings(width: f32) -> Frames {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(width, 4000.0);
    f.l.go(Screen::Settings);
    f.settle();
    f
}

/// On a narrow window the list of sections comes first: opens `section` from it. Beside the rows it is
/// open already.
fn open_page(f: &mut Frames, section: &str) {
    if f.l.settings_view.stacked && !f.l.settings_view.page_open {
        click_text(f, section);
        assert!(f.l.settings_view.page_open, "{section} opens its page");
    }
}

/// The entries of the list of sections, beside the rows or a page of its own, top to bottom: the
/// sections, Profiles and "More settings". The page's own title is not one of them.
fn rail_entries(f: &Frames) -> Vec<&str> {
    let named = |t: &str| SETTINGS_SECTIONS.contains(&t) || t == "Profiles" || t == "More settings";
    let small = f
        .placed
        .iter()
        .filter(|(t, ..)| named(t))
        .map(|p| p.1.height())
        .fold(f32::MAX, f32::min);
    // The title is the open section's name again, in the page title's size.
    let mut entries: Vec<(&str, Rect)> = f
        .placed
        .iter()
        .filter(|(t, r, _)| named(t) && r.height() < small * 1.3)
        .map(|(t, r, _)| (t.as_str(), *r))
        .collect();
    entries.sort_by(|a, b| {
        (a.1.top(), a.1.left())
            .partial_cmp(&(b.1.top(), b.1.left()))
            .unwrap()
    });
    entries.dedup_by(|a, b| a.0 == b.0);
    entries.into_iter().map(|e| e.0).collect()
}

const RAIL_SIMPLE: [&str; 7] = [
    "Quick settings",
    "Controller",
    "Mouse & keyboard",
    "Audio",
    "App",
    "AI assistant",
    "More settings",
];
/// The list unfolded at the defaults: Debug is listed only on request
/// (`debug_is_listed_on_request_or_while_a_debug_setting_is_changed`).
const RAIL_ALL: [&str; 12] = [
    "Quick settings",
    "Controller",
    "Mouse & keyboard",
    "Audio",
    "App",
    "AI assistant",
    "More settings",
    "Profiles",
    "Video",
    "Display & image",
    "Streaming",
    "Expert",
];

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

/// Opens every section's fold, as its "More … settings" row does.
/// The pointer goes over a row, which says its hint then.
fn point_at(f: &mut Frames, row: &str) {
    let at = f
        .placed
        .iter()
        .find(|(text, ..)| text == row)
        .unwrap_or_else(|| panic!("no row {row}: {:?}", f.drawn))
        .1;
    f.frame(vec![egui::Event::PointerMoved(at.center())]);
    f.settle();
}

fn open_folds(f: &mut Frames) {
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.settle();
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

/// The open section's fold row as the last frame wrote it, if it has one.
fn fold_words(f: &Frames) -> Option<String> {
    f.drawn
        .iter()
        .find(|t| {
            (t.starts_with("More ") || t.starts_with("Fewer "))
                && t.contains(" settings")
                && *t != "More settings"
        })
        .cloned()
}

/// The rows the last frame drew that hold a setting, by their first key (action rows left out).
fn setting_keys(f: &Frames) -> Vec<&'static str> {
    f.l.settings_view
        .drawn
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| !ACTION_ROWS.contains(key))
        .collect()
}

/// The words right of the row labelled `label`: its control's, and nothing of another row.
/// The words drawn to the right of the setting row labelled `label` (its control value / Reset).
/// Picks the last matching label that carries controls to its right so visual preview chips above
/// the rows (such as `HDR`) do not shadow the setting row underneath.
fn row_words<'f>(f: &'f Frames, label: &str) -> Vec<&'f str> {
    let words_for = |at: Rect| -> Vec<&'f str> {
        f.placed
            .iter()
            .filter(|(t, r, _)| t != label && in_row(f, at, *r))
            .map(|(t, ..)| t.as_str())
            .collect()
    };
    let matches: Vec<Rect> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == label)
        .map(|(_, r, _)| *r)
        .collect();
    assert!(!matches.is_empty(), "{label} is not drawn: {:?}", f.drawn);
    matches
        .iter()
        .rev()
        .map(|&at| words_for(at))
        .find(|w| !w.is_empty())
        .unwrap_or_default()
}

/// Where the words of the row labelled at `label` have their middle: the control stands level with all of
/// them, the hint, the note and where the value is from included.
fn row_middle(f: &Frames, label: Rect) -> f32 {
    let mut words = label;
    let mut lines: Vec<Rect> = f
        .placed
        .iter()
        .map(|p| p.1)
        .filter(|r| (r.left() - label.left()).abs() < 1.0 && r.top() >= label.bottom() - 1.0)
        .collect();
    lines.sort_by(|a, b| a.top().total_cmp(&b.top()));
    for line in lines {
        if line.top() > words.bottom() + 4.0 {
            break;
        }
        words = words.union(line);
    }
    words.center().y
}

/// Whether `value` stands in the row labelled at `label`.
fn in_row(f: &Frames, label: Rect, value: Rect) -> bool {
    let y = value.center().y;
    value.left() > label.right()
        && ((y - label.center().y).abs() < 32.0 || (y - row_middle(f, label)).abs() < 24.0)
}

/// Clicks `text` in the row labelled `label`: its value, which opens its list.
fn click_value(f: &mut Frames, label: &str, text: &str) -> Vec<Command> {
    let rows: Vec<Rect> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == label)
        .map(|(_, r, _)| *r)
        .collect();
    assert!(!rows.is_empty(), "{label} is not drawn: {:?}", f.drawn);
    let at = rows
        .iter()
        .rev()
        .find_map(|row| {
            f.placed
                .iter()
                .find(|(t, r, _)| t == text && in_row(f, *row, *r))
                .map(|(_, r, _)| r.center())
        })
        .unwrap_or_else(|| panic!("{text:?} is not in {label}: {:?}", row_words(f, label)));
    f.click_at(at, egui::PointerButton::Primary)
}

/// Clicks the last `text` drawn: an open list's entry rather than a row's value.
fn click_last(f: &mut Frames, text: &str) -> Vec<Command> {
    let at = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == text)
        .unwrap_or_else(|| panic!("{text:?} is not drawn: {:?}", f.drawn))
        .1
        .center();
    f.click_at(at, egui::PointerButton::Primary)
}

/// The stops of the line in the row labelled `label`: their words, whether each is the marked one, and
/// where they are.
fn stops(f: &mut Frames, label: &str) -> Vec<(String, bool, Rect)> {
    f.ctx.enable_accesskit();
    f.frame(Vec::new());
    let name = format!("{label}: ");
    let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
    nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::RadioButton)
        .filter_map(|(_, node)| {
            let words = node.label()?.strip_prefix(&name)?;
            let at = node.bounds().expect("laid out");
            let at = Rect::from_min_max(
                pos2(at.x0 as f32, at.y0 as f32),
                pos2(at.x1 as f32, at.y1 as f32),
            );
            let on = node.toggled() == Some(egui::accesskit::Toggled::True);
            Some((words.to_owned(), on, at))
        })
        .collect()
}

/// The marked stop of the line in the row labelled `label`; None while the settings match none.
fn marked_stop(f: &mut Frames, label: &str) -> Option<String> {
    let stops = stops(f, label);
    assert!(!stops.is_empty(), "{label} has no line: {:?}", f.drawn);
    let mut marked = stops.into_iter().filter(|(_, on, _)| *on);
    let first = marked.next().map(|(words, ..)| words);
    assert!(marked.next().is_none(), "{label}: one stop at most");
    first
}

/// Clicks the stop `words` of the line in the row labelled `label`.
fn click_stop(f: &mut Frames, label: &str, words: &str) -> Vec<Command> {
    let stops = stops(f, label);
    let at = stops
        .iter()
        .find(|(name, ..)| name == words)
        .unwrap_or_else(|| panic!("{words:?} is not on {label}: {stops:?}"))
        .2
        .center();
    f.click_at(at, egui::PointerButton::Primary)
}

/// Clicks the Reset of the row labelled `label` whose line stands under its name; false where it has none.
fn reset_line(f: &mut Frames, label: &str) -> bool {
    let stops = stops(f, label);
    let line = stops
        .iter()
        .map(|(.., at)| *at)
        .reduce(|a, b| a | b)
        .unwrap_or_else(|| panic!("{label} has no line: {:?}", f.drawn));
    let at = f
        .placed
        .iter()
        .find(|(t, at, _)| t == "Reset" && line.y_range().contains(at.center().y))
        .map(|(_, at, _)| at.center());
    if let Some(at) = at {
        f.click_at(at, egui::PointerButton::Primary);
    }
    at.is_some()
}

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

/// Presses `key` until focus lands on the widget drawn with `text`. False when it never does.
fn focus_to(f: &mut Frames, key: Key, text: &str) -> bool {
    for _ in 0..16 {
        f.press(key);
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect);
        let at = f
            .placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1.center());
        if focused.zip(at).is_some_and(|(r, at)| r.contains(at)) {
            return true;
        }
    }
    false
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
        serde_json::from_str(include_str!("../../../policy/search-questions.json"))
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

/// On a TV (`Launcher::tv`, the webOS app) Settings leaves out what only the desktop app does with
/// a stream: Debug has no entry, Display & image keeps only the PC's display, Mouse &
/// keyboard what a TV stream follows, and a section the TV keeps draws its rows without the
/// desktop's own (Streaming without Seamless network roaming).
#[test]
fn a_tv_leaves_out_the_settings_only_the_desktop_uses() {
    let mut f = settings_with(Settings::default());
    in_section(&mut f, "Streaming");
    open_folds(&mut f);
    assert!(
        setting_keys(&f).contains(&"auto_reconnect"),
        "{:?}",
        setting_keys(&f)
    );
    f.l.tv = true;
    f.settle();
    let entries = rail_entries(&f);
    assert!(
        !entries.contains(&"Debug") && entries.contains(&"Expert"),
        "{entries:?}"
    );
    assert!(
        entries.contains(&"Mouse & keyboard")
            && entries.contains(&"Controller")
            && entries.contains(&"Streaming"),
        "{entries:?}"
    );
    let keys = setting_keys(&f);
    assert!(
        !keys.contains(&"client_roaming")
            && keys.contains(&"network_grace_ms")
            && keys.contains(&"auto_reconnect")
            && keys.contains(&"overlay")
            && keys.contains(&"hide_connection_warnings"),
        "{keys:?}"
    );
    in_section(&mut f, "Expert");
    open_folds(&mut f);
    assert_eq!(setting_keys(&f), ["codec", "sdr_10bit"]);
    in_section(&mut f, "Controller");
    open_folds(&mut f);
    let pad_keys = setting_keys(&f);
    assert!(
        pad_keys.contains(&"emulated_controller") && !pad_keys.contains(&"usb_auto_forwarding"),
        "{pad_keys:?}"
    );
    f.l.settings.vsync = false;
    f.l.settings.phase_lock = false;
    in_section(&mut f, "Display & image");
    open_folds(&mut f);
    let display_keys = setting_keys(&f);
    assert!(
        display_keys.contains(&"host_display")
            && display_keys.contains(&"virtual_display_dpi")
            && display_keys.contains(&"phase_lock"),
        "{display_keys:?}"
    );
    for key in display_keys {
        assert!(
            matches!(
                key,
                "host_display" | "virtual_display_scale" | "virtual_display_dpi" | "phase_lock"
            ),
            "{key} does nothing on a TV"
        );
    }
    in_section(&mut f, "Mouse & keyboard");
    open_folds(&mut f);
    let mk_keys = setting_keys(&f);
    for kept in [
        "mouse_mode",
        "mouse_speed",
        "mouse_nav_buttons",
        "capture_system_keys",
    ] {
        assert!(mk_keys.contains(&kept), "{kept} is missing: {mk_keys:?}");
    }
    for desktop_only in [
        "scroll_speed",
        "clipboard_sync",
        "right_alt_as_meta",
        "macos_command_key",
        "swap_macos_modifiers",
        "shift_wheel_vertical",
        "raw_mouse",
        "pc_keyboard_function_keys",
        "pc_keyboard_number_row",
        "pc_keyboard_navigation_keys",
    ] {
        assert!(
            !mk_keys.contains(&desktop_only),
            "{desktop_only} should stay hidden on TV: {mk_keys:?}"
        );
    }
    // Turning on Debug settings on a TV reveals Debug with Error correction only.
    f.l.settings.show_debug_settings = true;
    f.settle();
    assert!(rail_entries(&f).contains(&"Debug"));
    in_section(&mut f, "Debug");
    open_folds(&mut f);
    assert_eq!(setting_keys(&f), ["error_correction"]);
}

/// The search looks through every section, but on a TV never finds a row the app there does nothing
/// with: neither one of a section it leaves out nor one inside a section it keeps.
#[test]
fn the_search_on_a_tv_finds_no_setting_the_tv_ignores() {
    let mut f = settings_with(Settings::default());
    let dead = [
        ("mcp", "mcp_allow_requests"),
        ("fractional", "fractional_vsync"),
        ("second desktop shortcut", "work_shortcut_mode"),
        ("radial wheel", "gamepad_radial_wheel"),
        ("control center size", "control_center_scale"),
        ("interface sounds", "ui_sounds"),
    ];
    for tv in [false, true] {
        f.l.tv = tv;
        for (words, key) in dead {
            f.l.settings_view.query = words.into();
            f.settle();
            assert_eq!(
                setting_keys(&f).contains(&key),
                !tv,
                "{words} on a TV: {tv}, {:?}",
                setting_keys(&f)
            );
        }
        // What the TV's app reads stays: phase lock, the Control Center's buttons and the pointer's speed.
        for (words, key) in [
            ("phase lock", "phase_lock"),
            ("show/hide", "gamepad_menu_combo"),
            (
                "controller mouse sensitivity",
                "mouse_emulation_sensitivity",
            ),
            ("overlay opacity", "overlay_panel_opacity"),
            ("error correction", "error_correction"),
        ] {
            f.l.settings_view.query = words.into();
            f.settle();
            assert!(setting_keys(&f).contains(&key), "{words} on a TV: {tv}");
        }
    }
}

/// Font size in actual display pixels of the preview the player sees.
fn micro_preview_pixels(f: &Frames) -> f32 {
    fn sample(shape: &egui::Shape) -> Option<f32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(sample),
            egui::Shape::Text(t) if t.galley.text() == "120 · 8ms · 0%" => {
                Some(t.galley.job.sections[0].format.font_id.size)
            }
            _ => None,
        }
    }
    f.shapes
        .iter()
        .find_map(|s| sample(&s.shape))
        .expect("Micro preview")
        * f.ctx.pixels_per_point()
}

fn preview_frame() -> Frames {
    let mut f = settings_with(Settings {
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Micro,
        ..Settings::default()
    });
    f.monitor = Some(vec2(3840.0, 2160.0));
    f.window = f.monitor;
    f.settle();
    f
}

fn open_preview_profile(f: &mut Frames, saved: Overrides) {
    let profile = f.l.profiles.create("Desk", saved).unwrap();
    f.l.inherited_settings = f.l.settings.clone();
    f.l.edit_overrides =
        f.l.profiles
            .entries
            .iter()
            .find(|p| p.id == profile)
            .unwrap()
            .settings
            .clone();
    f.l.edit_settings = f.l.edit_overrides.apply(&f.l.inherited_settings);
    f.l.go(Screen::ProfileSettings(profile));
}

#[test]
fn overlay_preview_follows_global_zoom_keys_in_every_scope() {
    for scope in ["main", "PC", "game", "profile"] {
        let mut f = preview_frame();
        let pc = f.hosts.list[0].id;
        match scope {
            "main" => {}
            "PC" => f.l.open_host_settings(pc, &f.hosts.list[0]),
            "game" => f.l.open_app_settings(pc, &f.hosts.list[0], game(7)),
            _ => open_preview_profile(&mut f, Overrides::default()),
        }
        f.settle();
        in_section(&mut f, "Streaming");
        assert!((micro_preview_pixels(&f) - 18.0).abs() < 0.01, "{scope}");
        for (key, zoom, pixels) in [
            (Key::Equals, 250, 22.5),
            (Key::Minus, 200, 18.0),
            (Key::Equals, 250, 22.5),
            (Key::Num0, 0, 18.0),
        ] {
            f.press_with(key, egui::Modifiers::COMMAND);
            assert_eq!(f.l.settings.ui_zoom, zoom);
            let actual = micro_preview_pixels(&f);
            assert!(
                (actual - pixels).abs() < 0.01,
                "{scope} {key:?}: {actual} vs {pixels}"
            );
        }
    }
}

#[test]
fn overlay_preview_uses_global_zoom_even_with_a_saved_profile_override() {
    let mut f = preview_frame();
    let saved: Overrides = serde_json::from_value(serde_json::json!({"ui_zoom": 250})).unwrap();
    open_preview_profile(&mut f, saved);
    f.settle();
    in_section(&mut f, "Streaming");
    assert_eq!(f.l.edit_settings.ui_zoom, 250);
    assert_eq!(f.l.settings.ui_zoom, 0);
    let actual = micro_preview_pixels(&f);
    assert!(
        (actual - 18.0).abs() < 0.01,
        "saved profile: {actual} vs 18"
    );
}

#[test]
fn overlay_preview_follows_the_mode_and_stays_out_of_hidden_rows() {
    use crate::config::OverlayMode;
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.section = "Streaming";
    f.l.settings.overlay = false;
    f.settle();
    assert!(!shows(&f, "Overlay preview"));
    f.l.settings.overlay = true;
    for (mode, sample) in [
        (OverlayMode::Compact, "119.9 fps · 8 ms RTT · 0.0% loss"),
        (OverlayMode::Micro, "120 · 8ms · 0%"),
        (OverlayMode::Statistics, "119.9 shown · 120.0 received"),
        (OverlayMode::Debug, "9.5 ms present to send, 2.4 ms encode"),
    ] {
        f.l.settings.overlay_mode = mode;
        f.settle();
        assert!(
            shows(&f, "Overlay preview") && shows(&f, sample),
            "{mode:?}"
        );
    }
    f.l.settings_view.query = "mouse".into();
    f.settle();
    assert!(!shows(&f, "Overlay preview"));
}

/// An LG TV's app draws one overlay, Statistics: the row offers that one, and names it whatever
/// another device saved. Its texts speak only of what the TV has.
#[test]
fn a_tv_names_the_one_overlay_it_draws() {
    let mut f = settings_with(Settings {
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Micro,
        ..Settings::default()
    });
    for (section, row, words, on_tv) in [
        (
            "Mouse & keyboard",
            "Mouse mode",
            "Automatic captures the mouse",
            "Captured passes on how far",
        ),
        (
            "Streaming",
            "Performance overlay",
            "Compact shows fps, ping and packet loss",
            "Shows live stream stats",
        ),
    ] {
        for tv in [false, true] {
            f.l.tv = tv;
            in_section(&mut f, section);
            open_folds(&mut f);
            point_at(&mut f, row);
            let says = |part: &str| f.drawn.iter().any(|text| text.contains(part));
            assert_eq!(
                (says(words), says(on_tv)),
                (!tv, tv),
                "{row} on a TV: {tv}: {:?}",
                f.drawn
            );
        }
    }
    let at = SECTION_KEYS
        .iter()
        .position(|keys| keys.iter().any(|k| k[0] == "overlay"))
        .unwrap();
    in_section(&mut f, SETTINGS_SECTIONS[at]);
    click_value(&mut f, "Performance overlay", "Statistics");
    assert!(shows(&f, "Off") && !shows(&f, "Compact"), "{:?}", f.drawn);
}

/// An LG TV plays any surround as 5.1: a 7.1 saved on another device reads so, and it is not offered.
#[test]
fn a_tv_offers_the_surround_it_plays() {
    let mut f = settings_with(Settings {
        audio: AudioChannels::Surround71,
        ..Settings::default()
    });
    f.l.tv = true;
    in_section(&mut f, "Audio");
    click_value(&mut f, "Audio channels", "5.1 surround");
    assert!(
        shows(&f, "Stereo") && !shows(&f, "7.1 surround"),
        "{:?}",
        f.drawn
    );
    assert_eq!(f.l.settings.audio, AudioChannels::Surround71, "only read");
}

#[test]
fn a_tv_can_continue_the_last_game_at_startup() {
    let mut f = settings_with(Settings::default());
    f.l.tv = true;
    in_section(&mut f, "App");
    click_value(&mut f, "Startup screen", "Home");
    assert!(
        shows(&f, "Show my PCs") && shows(&f, "Continue my last game"),
        "{:?}",
        f.drawn
    );
}

/// On a TV (webOS), Mouse mode hides Automatic, maps stored Automatic to Captured for display,
/// and offers only Captured and Desktop pointer (matching runtime fallback).
#[test]
fn tv_mouse_mode_hides_automatic_and_displays_captured() {
    use crate::config::MouseMode;
    let mut f = settings_with(Settings {
        mouse_mode: MouseMode::Automatic,
        ..Settings::default()
    });
    in_section(&mut f, "Mouse & keyboard");
    assert!(
        shows(&f, "Automatic"),
        "desktop shows Automatic: {:?}",
        f.drawn
    );

    f.l.tv = true;
    f.settle();
    assert!(
        shows(&f, "Captured"),
        "TV maps stored Automatic to Captured: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Automatic"),
        "TV must not show Automatic as selected: {:?}",
        f.drawn
    );
    assert_eq!(
        f.l.settings.mouse_mode,
        MouseMode::Automatic,
        "display mapping alone does not overwrite stored setting"
    );

    // Opening the Mouse mode combo on TV lists only Captured and Desktop pointer.
    click_text(&mut f, "Captured");
    assert!(
        shows(&f, "Desktop pointer"),
        "TV combo offers Desktop pointer: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Automatic"),
        "TV combo must not offer Automatic: {:?}",
        f.drawn
    );

    // Selecting Desktop pointer persists MouseMode::Absolute.
    click_text(&mut f, "Desktop pointer");
    assert_eq!(f.l.settings.mouse_mode, MouseMode::Absolute);
    assert!(
        shows(&f, "Reset"),
        "non-default Absolute shows Reset on TV: {:?}",
        f.drawn
    );

    // Selecting Captured on TV matches the effective TV default (no bogus Reset button).
    click_text(&mut f, "Desktop pointer");
    click_text(&mut f, "Captured");
    assert_eq!(f.l.settings.mouse_mode, MouseMode::Capture);
    assert!(
        !shows(&f, "Reset"),
        "Captured matches TV effective default without Reset: {:?}",
        f.drawn
    );
}

/// Main settings like `settings_with`, with the AccessKit tree on.
fn settings_read_with(changed: Settings) -> Frames {
    let mut f = settings_with(changed);
    f.ctx.enable_accesskit();
    f.settle();
    f
}

/// These PCs, each paired or not and answering or not, every one with both network tests.
fn network_test_pcs(pcs: &[(&str, bool, Reach)]) -> Hosts {
    let answer = nightjar_policy::http::ServerInfo::parse("<root status_code=\"200\"><uniqueid>uid</uniqueid><state>SUNSHINE_SERVER_FREE</state>\
        <PairStatus>1</PairStatus><RustHostVersion>3.0.0</RustHostVersion><MaxVideoPacket>8192</MaxVideoPacket><PyroWaveBandwidthProbeBytes>33554432</PyroWaveBandwidthProbeBytes>\
        <PyroWaveUdpProbeVersion>1</PyroWaveUdpProbeVersion><PyroWaveUdpHandshakeVersion>1</PyroWaveUdpHandshakeVersion>\
        <PyroWaveUdpProbeBurstVersion>1</PyroWaveUdpProbeBurstVersion><PyroWaveWireBudgetVersion>1</PyroWaveWireBudgetVersion></root>", 47989).expect("the answer parses");
    let mut hosts = Hosts::without_discovery(
        pcs.iter()
            .map(|(name, paired, _)| record(name, *paired, false))
            .collect(),
        Arc::new(|| {}),
    );
    for (host, (.., reach)) in hosts.list.iter_mut().zip(pcs) {
        (host.reach, host.info) = (*reach, Some(answer.clone()));
    }
    hosts
}

/// The main settings with `pcs` (see `network_test_pcs`), every fold open, on a tall window.
fn settings_with_pcs(pcs: &[(&str, bool, Reach)]) -> Frames {
    let mut f = settings_read_with(Settings::default());
    f.hosts = network_test_pcs(pcs);
    open_folds(&mut f);
    f
}

fn in_section(f: &mut Frames, section: &'static str) {
    f.l.settings_view.section = section;
    f.settle();
}

/// The Graphics card row is drawn only on a Windows PC with two GPUs.
fn graphics_card_here() -> bool {
    #[cfg(windows)]
    {
        (crate::platform_hooks::hooks().gpu_pair)().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[path = "settings_tests/compact_metrics_tests.rs"]
mod compact_metrics_tests;
#[path = "settings_tests/controller_layers_tests.rs"]
mod controller_layers_tests;
#[path = "settings_tests/controller_test_tests.rs"]
mod controller_test_tests;
#[path = "settings_tests/interactive_limits_tests.rs"]
mod interactive_limits_tests;
#[path = "settings_tests/interactive_shots.rs"]
mod interactive_shots;
#[path = "settings_tests/interactive_tests.rs"]
mod interactive_tests;
#[path = "settings_tests/mac_keys_mic.rs"]
mod mac_keys_mic;
#[path = "settings_tests/network_and_layout_tests.rs"]
mod network_and_layout_tests;
#[path = "settings_tests/overrides_and_vrr_tests.rs"]
mod overrides_and_vrr_tests;
#[path = "settings_tests/own_preset_tests.rs"]
mod own_preset_tests;
#[path = "settings_tests/presets_and_display_tests.rs"]
mod presets_and_display_tests;
#[path = "settings_tests/preview_tests.rs"]
mod preview_tests;
#[path = "settings_tests/profile_values_tests.rs"]
mod profile_values_tests;
#[path = "settings_tests/scoped_profiles_tests.rs"]
mod scoped_profiles_tests;
#[path = "settings_tests/screen_rest_tests.rs"]
mod screen_rest_tests;
#[path = "settings_tests/simple_and_debug_tests.rs"]
mod simple_and_debug_tests;

/// Whole-page settings captures, including the keyboard focus and the narrower handheld height.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn settings_scope_screenshots() {
    use crate::config::{Language, Theme};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    // What a picture shows, beyond the main settings as a visit finds them.
    #[derive(Clone, Copy, PartialEq)]
    enum Shot {
        Main,
        /// The menu of who the settings are for.
        Menu,
        Pc,
        Section(&'static str),
        Search(&'static str),
    }
    use Shot::{Main, Menu, Pc, Search, Section};
    const DESK: Vec2 = vec2(1280., 800.);
    const LOW: Vec2 = vec2(1280., 720.);
    const FULL: Vec2 = vec2(1920., 1080.);
    const SMALL: Vec2 = vec2(412., 860.);
    const MEDIUM: Vec2 = vec2(760., 700.);
    let (en, de, ja) = (Language::English, Language::German, Language::Japanese);
    for (name, theme, language, size, shot) in [
        ("night", Theme::Dark, en, DESK, Main),
        ("day", Theme::Light, en, LOW, Main),
        ("oled", Theme::Oled, en, DESK, Main),
        ("hc", Theme::Dark, en, LOW, Main),
        ("de", Theme::Dark, de, LOW, Main),
        ("ja", Theme::Light, ja, DESK, Main),
        ("pc", Theme::Dark, en, DESK, Pc),
        ("menu", Theme::Dark, en, DESK, Menu),
        ("menu-day", Theme::Light, de, DESK, Menu),
        ("manual", Theme::Light, de, DESK, Main),
        ("fullhd", Theme::Dark, en, FULL, Main),
        ("4k", Theme::Dark, en, FULL, Main),
        ("video", Theme::Dark, en, DESK, Section("Video")),
        ("video-de", Theme::Light, de, LOW, Section("Video")),
        (
            "recommended",
            Theme::Dark,
            en,
            DESK,
            Section("Quick settings"),
        ),
        ("controller", Theme::Dark, en, DESK, Section("Controller")),
        (
            "controller-hc",
            Theme::Dark,
            en,
            DESK,
            Section("Controller"),
        ),
        ("advanced", Theme::Dark, en, DESK, Section("Expert")),
        ("search", Theme::Dark, en, DESK, Search("hdr")),
        ("small-list", Theme::Dark, en, SMALL, Main),
        ("small-list-de", Theme::Light, de, SMALL, Main),
        (
            "small-page",
            Theme::Dark,
            en,
            SMALL,
            Section("Quick settings"),
        ),
        (
            "small-page-de",
            Theme::Dark,
            de,
            SMALL,
            Section("Quick settings"),
        ),
        ("small-page-hc", Theme::Dark, en, SMALL, Section("Audio")),
        ("small-video", Theme::Dark, en, SMALL, Section("Video")),
        ("small-search", Theme::Dark, en, SMALL, Search("hdr")),
        ("small-pc", Theme::Dark, en, SMALL, Pc),
        ("medium-list", Theme::Dark, en, MEDIUM, Main),
        (
            "medium-page-de",
            Theme::Dark,
            de,
            MEDIUM,
            Section("Quick settings"),
        ),
    ] {
        if std::env::var("NIGHTJAR_SHOTS_ONLY")
            .is_ok_and(|only| !only.split(',').any(|s| s == name))
        {
            continue;
        }
        let mut f = Frames::with(
            record("Living Room PC", true, false),
            Reach::Online,
            Some(answer(true, 7)),
            vec![game(7)],
        );
        f.size = size;
        if name == "4k" {
            f.native_ppp = 2.;
        }
        f.l.settings.ui_zoom = 100;
        f.l.settings.theme = theme;
        f.l.settings.language = language;
        f.l.settings.high_contrast = name.contains("hc");
        f.l.go(Screen::Settings);
        if shot == Pc {
            f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
            f.l.open_host_settings(f.hosts.list[0].id, &f.hosts.list[0]);
        }
        if language == Language::Japanese {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        }
        f.settle();
        match shot {
            Main | Pc => {}
            Menu => {
                click_text(&mut f, tr("All PCs and games"));
            }
            Section(section) => {
                f.l.open_settings_section(section);
            }
            Search(query) => f.l.settings_view.query = query.into(),
        }
        if name == "manual" {
            f.l.settings.bitrate_kbps = 40_000;
        }
        if name == "hc" {
            f.press(Key::ArrowDown);
        }
        for _ in 0..6 {
            f.settle();
        }
        f.shoot(&dir, name);
    }
}

#[test]
fn mcp_computer_use_always_requires_a_separate_approval() {
    let mut f = settings_with(Settings::default());
    in_section(&mut f, "AI assistant");
    assert!(shows(&f, "Allow requests"), "{:?}", f.drawn);
    assert!(!shows(&f, "Try asking"));
    f.l.settings.mcp_allow_requests = true;
    f.l.mcp_bridge_status = McpBridgeStatus::Ready;
    f.settle();
    for retired in [
        "Enable MCP computer use",
        "Require session approval",
        "Human takeover cooldown",
        "Max agent actions per second",
        "Use spectator virtual display",
        "Copy MCP config",
    ] {
        assert!(!shows(&f, retired), "{retired}: {:?}", f.drawn);
    }
    assert!(shows(&f, "Connect an assistant"));
    assert!(shows(&f, "Try asking"));
    assert!(f.l.settings.mcp_guard_config().require_session_approval);
}

/// An assistant's access is the player's to give: the card appears with the switch, shows who asks
/// in the assistant's own words, and every click carries the ID it was drawn for.
#[test]
fn an_assistant_gets_access_and_changes_a_setting_only_by_a_click() {
    use rubylight_native_api::mcp_ipc::assist::proposals::{Change, Proposal, State};
    use rubylight_native_api::mcp_ipc::assist::{
        AssistActivity, AssistGrant, AssistPending, AssistRight, AssistRights, AssistSnapshot,
    };

    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "AI assistant");
    assert!(shows(&f, "Allow requests"));
    assert!(!shows(&f, "No assistant has access now."));

    f.l.settings.mcp_allow_requests = true;
    let mut access = AssistSnapshot {
        connected: false,
        enabled: true,
        pending: None,
        grant: None,
        activity: Vec::new(),
    };
    f.l.assist.access = Some(access.clone());
    f.settle();
    assert!(shows(&f, "No assistant has access now."), "{:?}", f.drawn);

    access.pending = Some(AssistPending {
        id: "ask-7".into(),
        client: "Helper".into(),
        reason: "It stutters".into(),
        remaining_seconds: 200,
    });
    let before = f.l.assist.clone();
    f.l.assist.access = Some(access);
    assert!(f.l.assist.new_since(&before).is_some());
    assert_eq!(f.l.assist.new_since(&f.l.assist.clone()), None);
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|text| text.contains("It usually sends what it reads to its provider."))
    );
    let commands = click_text(&mut f, "Allow for one hour");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Assist(AssistClick::Allow(id)) if id == "ask-7"))
    );

    let call = |call, ok, times| AssistActivity {
        seconds_ago: 3,
        call,
        ok,
        times,
    };
    f.l.assist.access = Some(AssistSnapshot {
        connected: true,
        enabled: true,
        pending: None,
        grant: Some(AssistGrant {
            id: "ask-7".into(),
            rights: AssistRights {
                log: true,
                suggest: false,
            },
            client: "Helper".into(),
            reason: "It stutters".into(),
            remaining_seconds: 3000,
        }),
        activity: vec![
            call("live", true, 20),
            call("settings", false, 1),
            call("logs", true, 1),
            call("doctor", true, 1),
            call("request", true, 1),
        ],
    });
    f.settle();
    assert!(shows(&f, "“Helper” has access for 50 more min."));
    assert!(
        shows(&f, "Read so far: stream measurements (21×), the log"),
        "{:?}",
        f.drawn
    );

    for (button, right, on) in [
        ("Stop it reading the log", AssistRight::Log, false),
        ("Let it suggest settings", AssistRight::Suggest, true),
    ] {
        let click = AssistClick::Right("ask-7".into(), right, on);
        assert!(
            click_text(&mut f, button)
                .iter()
                .any(|c| matches!(c, Command::Assist(sent) if *sent == click)),
            "{button}"
        );
    }

    f.l.assist.proposals = vec![Proposal {
        id: "change-3".into(),
        state: State::Waiting,
        device: None,
        changes: vec![Change {
            setting: "fps",
            label: "Frame rate".into(),
            from: Some("0".into()),
            to: Some("60".into()),
            from_words: "Automatic".into(),
            to_words: "60".into(),
        }],
        reason: "Less to decode".into(),
        asked_ms: 0,
    }];
    f.settle();
    assert!(shows(&f, "Suggested: Frame rate: Automatic → 60"));
    let commands = click_text(&mut f, "Decline");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Assist(AssistClick::Decline(id)) if id == "change-3"))
    );
    assert_eq!(f.l.settings.fps, 0, "drawing or declining changes nothing");
}

/// The renderer changes with the launcher open (`apply_renderer_choice`), the display output only at
/// the start: each row says which.
#[cfg(target_os = "linux")]
#[test]
fn the_renderer_and_display_rows_say_when_they_apply() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    for (row, from, when) in [
        (
            "Renderer",
            "OpenGL cannot play",
            "Applies once nothing is streaming.",
        ),
        (
            "Display output",
            "Choose desktop window",
            "Applies on next launch.",
        ),
    ] {
        point_at(&mut f, row);
        assert!(
            f.drawn
                .iter()
                .any(|text| text.starts_with(from) && text.ends_with(when)),
            "{row}: {:?}",
            f.drawn
        );
    }
}

#[test]
fn work_shortcut_routing_row_appears_under_mouse_and_keyboard() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Mouse & keyboard");
    assert!(shows(&f, "Second desktop shortcut routing"), "{:?}", f.drawn);
    assert!(
        setting_keys(&f).contains(&"work_shortcut_mode"),
        "{:?}",
        setting_keys(&f)
    );
}

/// "Customized only" on the page as it is: clicks its line under the search field.
fn click_customized(f: &mut Frames) {
    click_text(f, "Customized only");
}

#[test]
fn customized_only_keeps_one_control_center_button_after_reset() {
    use nightjar_policy::stream_menu::{Hotkey, NO_TILE};
    let mut f = fresh_settings(1280.0);
    f.l.settings = Settings::default();
    f.l.settings
        .stream_menu_buttons
        .insert(Hotkey::X, NO_TILE.into());
    f.settle();
    click_customized(&mut f);
    f.settle();
    assert_eq!(setting_keys(&f), ["stream_menu_buttons"]);
    assert!(shows(&f, "X in the Control Center"));
    click_text(&mut f, "Reset");
    assert!(f.l.settings.stream_menu_buttons.is_empty());
    assert_eq!(setting_keys(&f), ["stream_menu_buttons"]);
    assert!(shows(&f, "X in the Control Center"));
}

#[test]
fn customized_only_includes_configured_artwork_sources() {
    let mut f = fresh_settings(1280.0);
    f.l.settings = Settings::default();
    f.l.game_info_keys.steamgriddb = "sample-artwork-key".into();
    f.l.game_info_keys.igdb_client_id = "id".into();
    f.settle();
    click_customized(&mut f);
    assert!(shows(&f, "SteamGridDB API key"));
    assert!(!shows(&f, "sample-artwork-key"));
    assert!(shows(&f, "IGDB client ID"));
    assert!(!shows(&f, "IGDB client secret"));
}

/// The switch lists what was changed from its default, from every section and out of every fold,
/// and nothing else. A row set back to its default stays until the switch is turned on again.
#[test]
fn customized_only_lists_the_changed_settings_of_every_section() {
    for width in [1280.0, 800.0] {
        let mut f = fresh_settings(width);
        // Frame Warp sits behind its section's fold.
        f.l.settings = Settings {
            fps: 120,
            frame_warp: true,
            microphone: true,
            ..Settings::default()
        };
        f.settle();
        click_customized(&mut f);
        assert_eq!(
            setting_keys(&f),
            ["fps", "frame_warp", "microphone"],
            "at {width}"
        );
        assert!(
            shows(&f, "Customized settings") && shows(&f, "Video") && shows(&f, "Audio"),
            "at {width}: {:?}",
            f.drawn
        );
        assert_eq!(fold_words(&f), None, "at {width}: the list has no fold");
        let found = f.l.settings_view.found;
        assert_eq!(found.iter().sum::<usize>(), 3, "at {width}: {found:?}");

        // Reset leaves the row where it is: only turning the switch on again takes it out.
        click_text(&mut f, "Reset");
        assert_eq!(f.l.settings.fps, 0, "at {width}");
        assert_eq!(setting_keys(&f), ["fps", "frame_warp", "microphone"]);
        click_customized(&mut f);
        assert!(!f.l.settings_view.customized_only && !shows(&f, "Customized settings"));
        click_customized(&mut f);
        assert_eq!(setting_keys(&f), ["frame_warp", "microphone"], "at {width}");

        // Escape turns it off and stays in Settings.
        f.press(Key::Escape);
        assert!(!f.l.settings_view.customized_only, "at {width}");
        assert_eq!(f.l.screen, Screen::Settings, "at {width}");
    }
}

/// With everything at its default the page says so, on the Controller section too, whose studio
/// belongs to its own page.
#[test]
fn customized_only_says_when_nothing_is_changed() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Controller";
    f.settle();
    click_customized(&mut f);
    assert!(setting_keys(&f).is_empty(), "{:?}", setting_keys(&f));
    assert!(
        shows(&f, "All settings are at their defaults")
            && shows(&f, "Settings you change from their defaults appear here."),
        "{:?}",
        f.drawn
    );
    // A section's entry ends the list, as it ends a search.
    click_text(&mut f, "Audio");
    assert!(!f.l.settings_view.customized_only && f.l.settings_view.section == "Audio");
    assert!(shows(&f, "Audio channels"), "{:?}", f.drawn);
}

/// A search looks only among the changed settings while the switch is on.
#[test]
fn customized_only_narrows_a_search() {
    let mut f = settings_with(Settings {
        microphone: true,
        fps: 120,
        ..Settings::default()
    });
    click_customized(&mut f);
    f.l.settings_view.query = "microphone".into();
    f.settle();
    assert_eq!(setting_keys(&f), ["microphone"]);
    f.l.settings_view.query = "resolution".into();
    f.settle();
    assert!(shows(&f, "No settings match “resolution”"), "{:?}", f.drawn);
    // Escape clears the search first, then the switch.
    f.press(Key::Escape);
    assert!(f.l.settings_view.query.is_empty() && f.l.settings_view.customized_only);
    assert_eq!(setting_keys(&f), ["fps", "microphone"]);
    f.press(Key::Escape);
    assert!(!f.l.settings_view.customized_only);
}

/// The Recommended choices write other sections' settings, so what they changed is listed there
/// once; the choice itself is not listed beside it.
#[test]
fn customized_only_lists_what_recommended_changed_once() {
    let mut f = settings_with(Settings {
        hdr: true,
        ..Settings::default()
    });
    f.l.settings_view.section = "Quick settings";
    f.settle();
    click_customized(&mut f);
    assert_eq!(setting_keys(&f), ["hdr"], "{:?}", f.drawn);
}

/// A PC's page lists what the PC sets, not what the main settings changed.
#[test]
fn customized_only_on_a_pc_lists_what_it_sets() {
    let mut f = settings_with(Settings {
        microphone: true,
        ..Settings::default()
    });
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    click_customized(&mut f);
    assert!(setting_keys(&f).is_empty(), "{:?}", setting_keys(&f));
    assert!(
        shows(&f, "Settings you change here appear in this list."),
        "{:?}",
        f.drawn
    );
    // Another page starts without the switch.
    f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    assert!(!f.l.settings_view.customized_only);
    click_customized(&mut f);
    assert_eq!(setting_keys(&f), ["fps"]);
}
