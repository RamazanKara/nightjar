//! Controller input navigation, pairing/invite links, and PIN lock tests.

use super::*;

/// A PC's card shows the cover of the game it runs; with none, or away, its own mark.
#[test]
fn a_pc_card_shows_the_running_games_cover() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![nightjar_policy::http::App {
            name: "Racing Game".into(),
            ..game(7)
        }],
    );
    let texture = cover_texture(&f, "racing");
    Arc::make_mut(&mut f.hosts.list[0].art).insert(7, Art::Ready(texture.clone()));
    let shows_cover = |f: &Frames| {
        meshes_drawn(f)
            .iter()
            .any(|(m, _)| m.texture_id == texture.id())
    };
    f.l.recents = vec![crate::config::Recent {
        host: "Den".into(),
        install_id: String::new(),
        app_id: 7,
        title: "Racing Game".into(),
        at: 1,
    }];
    f.settle();
    assert!(!shows_cover(&f), "nothing runs there");
    f.hosts.list[0].info = Some(answer(true, 7));
    f.settle();
    assert!(shows_cover(&f), "the game it runs");
    assert_eq!(super::pcs::card_game(&f.hosts.list[0]), Some(7));
    f.hosts.list[0].info = Some(answer(true, 9));
    assert_eq!(
        super::pcs::card_game(&f.hosts.list[0]),
        Some(9),
        "one its list does not name yet"
    );
    f.hosts.list[0].reach = Reach::Offline;
    assert_eq!(super::pcs::card_game(&f.hosts.list[0]), None, "away");
}

#[test]
fn a_pcs_own_wake_addresses_are_checked_before_they_are_kept() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::WakeAddresses {
        host: id,
        text: "the 2.5 Gb adapter".into(),
        invalid: false,
    };
    f.settle();
    let commands = click_text(&mut f, "Save");
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::WakeAddresses { .. })),
        "nothing is kept"
    );
    assert!(
        matches!(f.l.dialog, Dialog::WakeAddresses { invalid: true, .. }),
        "the dialog stays open"
    );
    f.settle();
    assert!(
        shows(&f, "Enter up to 8 MAC addresses, such as 00:11:22:33:44:55"),
        "{:?}",
        f.drawn
    );

    let Dialog::WakeAddresses { text, .. } = &mut f.l.dialog else {
        panic!("the wake addresses dialog")
    };
    *text = "0A-00-27-00-00-05\n".into();
    let commands = click_text(&mut f, "Save");
    let macs = commands.iter().find_map(|c| match c {
        Command::WakeAddresses { host, macs } if *host == id => Some(macs.clone()),
        _ => None,
    });
    assert_eq!(macs, Some(vec!["0a:00:27:00:00:05".to_owned()]));
    assert!(!f.hosts.list[0].record.can_wake());
    assert!(
        f.hosts
            .set_own_wake_macs(id, vec!["0a:00:27:00:00:05".into()])
    );
    assert!(
        f.hosts.list[0].record.can_wake(),
        "a PC with only the user's own address can be woken"
    );
}

// --- Artwork and game info (SteamGridDB, IGDB) --------------------------------------------------

/// Without facts (no IGDB keys) All games has no Genre or Length chip; with some, both come, and
/// each narrows the grid with the source chips.
#[test]
fn all_games_offers_genre_and_length_only_once_games_have_facts() {
    let mut f = store_mix();
    f.l.go(Screen::AllGames);
    f.settle();
    assert!(!shows(&f, "Genre") && !shows(&f, "Length"), "{:?}", f.drawn);
    let (fortnite, diablo) = (facts_key(&f, "Fortnite"), facts_key(&f, "Diablo IV"));
    f.hosts
        .put_facts(&fortnite, game_facts(&["Shooter"], &[], 10));
    f.hosts.put_facts(
        &diablo,
        game_facts(&["Role-playing (RPG)"], &["Fantasy"], 60),
    );
    f.settle();
    assert!(shows(&f, "Genre") && shows(&f, "Length"), "{:?}", f.drawn);
    f.l.genre_filter = Some("Role-playing (RPG)".into());
    f.settle();
    assert!(
        shows(&f, "Diablo IV") && !shows(&f, "Fortnite") && !shows(&f, "Steam 00"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Role-playing (RPG)"),
        "the chip names the genre chosen"
    );
    f.l.genre_filter = None;
    f.l.length_filter = Some(nightjar_policy::game_info::library::Length::Medium);
    f.settle();
    assert!(
        shows(&f, "Fortnite") && !shows(&f, "Diablo IV"),
        "{:?}",
        f.drawn
    );
    assert!(shows(&f, "5 to 15 hours"));
    // With the Epic chip too: Fortnite is Epic's, so it stays; Battle.net's chip leaves nothing.
    f.l.library_filter = console::LibraryFilter::Store("battlenet".into());
    f.settle();
    assert!(shows(&f, "No games match this filter."), "{:?}", f.drawn);
    // A genre no game has any more goes back to any.
    f.l.library_filter = console::LibraryFilter::All;
    f.l.length_filter = None;
    f.l.genre_filter = Some("Racing".into());
    f.settle();
    assert_eq!(f.l.genre_filter, None);
}

/// The game page writes the genres, themes and time to beat IGDB has for the game, and nothing
/// without them.
#[test]
fn the_game_page_shows_the_facts_of_its_game() {
    let mut f = store_mix();
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1012,
    });
    f.settle();
    assert!(
        !f.drawn
            .iter()
            .any(|t| t.starts_with("Genres") || t.starts_with("Time to beat")),
        "{:?}",
        f.drawn
    );
    let key = facts_key(&f, "Fortnite");
    f.hosts.put_facts(
        &key,
        game_facts(&["Shooter", "Battle royale"], &["Action"], 12),
    );
    f.settle();
    assert!(shows(&f, "About"), "{:?}", f.drawn);
    assert!(
        shows(&f, "Genres") && shows(&f, "Shooter, Battle royale"),
        "{:?}",
        f.drawn
    );
    assert!(shows(&f, "Themes") && shows(&f, "Action"), "{:?}", f.drawn);
    assert!(
        [
            "Time to beat",
            "Story",
            "9 h",
            "Story + extras",
            "12 h",
            "Everything",
            "24 h"
        ]
        .iter()
        .all(|words| shows(&f, words)),
        "{:?}",
        f.drawn
    );
    let at = |f: &Frames, words: &str| {
        let found = f.placed.iter().find(|(text, ..)| text == words);
        found.unwrap_or_else(|| panic!("{words:?}")).1
    };
    let times = [
        ("Story", "9 h"),
        ("Story + extras", "12 h"),
        ("Everything", "24 h"),
    ];
    // One line where there is room for it, each time right behind its name.
    let mut end = 0.0;
    for (name, value) in times {
        let (name, value) = (at(&f, name), at(&f, value));
        assert_eq!(name.top(), at(&f, "Story").top());
        assert!(name.left() > end && value.left() > name.right());
        assert!(value.left() - name.right() < 12.0);
        end = value.right();
    }
    // Under each other where there is not, with the hours in line.
    f.size = egui::vec2(320.0, 700.0);
    f.settle();
    f.settle();
    let (first, last) = (at(&f, "9 h"), at(&f, "24 h"));
    assert!(last.top() > first.bottom(), "{first:?} {last:?}");
    for (name, value) in times {
        let (name, value) = (at(&f, name), at(&f, value));
        assert!(value.left() > name.right() && value.right() <= f.size.x);
        assert!((value.right() - first.right()).abs() < 0.6, "{value:?}");
    }
}

/// No keys: no lookups are asked for. With IGDB's keys, opening All games asks for each game's
/// facts once.
#[test]
fn facts_are_asked_for_only_with_igdb_keys_and_once() {
    struct OfferedFacts;
    impl crate::hosts::FactsSource for OfferedFacts {
        fn offers_facts(&self) -> bool {
            true
        }
        fn cached(&self, _: &str) -> Option<nightjar_policy::game_info::cache::Facts> {
            None
        }
    }
    let mut f = store_mix();
    f.l.go(Screen::AllGames);
    let commands = f.frame(Vec::new());
    assert!(!commands.iter().any(|c| matches!(c, Command::WantFacts(_))));
    let dir = std::env::temp_dir().join(format!("nightjar-ui-facts-{}", std::process::id()));
    f.hosts.set_facts_source(Some(Arc::new(OfferedFacts)));
    let commands = f.frame(Vec::new());
    let asked: Vec<_> = commands
        .iter()
        .filter_map(|c| {
            if let Command::WantFacts(games) = c {
                Some(games.len())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(asked, [19], "every game once");
    for command in commands {
        if let Command::WantFacts(games) = command {
            f.hosts.want_facts(games);
        }
    }
    let commands = f.frame(Vec::new());
    assert!(
        !commands.iter().any(|c| matches!(c, Command::WantFacts(_))),
        "not again"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The stage asks for a game's wide art when its PC or an art service has it: once from a PC that is
/// away, not again for what is known to be missing, and never when nobody has any.
#[test]
fn wide_art_is_asked_for_only_where_somebody_has_it() {
    let app = 1000u32;
    let page = || {
        let mut f = home_with_games(1);
        let host = f.hosts.list[0].id;
        f.l.go(Screen::Game { host, app });
        (f, host)
    };
    let asked = |f: &mut Frames, pc: u64| {
        f.frame(Vec::new())
            .iter()
            .filter(|c| matches!(c, Command::RequestHeroArt { host, app: of, .. } if *host == pc && *of == app as i32))
            .count()
    };

    let (mut f, pc) = page();
    assert_eq!(asked(&mut f, pc), 0, "nobody has any");

    // Away: one look at what this device kept.
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    library.games[0].artwork.hero = Some("/hero/0".into());
    let version = library.games[0].artwork.version.clone();
    f.hosts.list[0].reach = Reach::Offline;
    assert_eq!(asked(&mut f, pc), 1, "one look at the disk");
    f.hosts.list[0].begin_hero_art(app as i32, &version);
    Arc::make_mut(&mut f.hosts.list[0].hero_art).insert(app as i32, Art::Missing);
    assert_eq!(asked(&mut f, pc), 0, "and no more while the PC is away");

    let (mut f, pc) = page();
    f.hosts.set_facts_source(Some(Arc::new(OfferedArt)));
    assert_eq!(asked(&mut f, pc), 1, "the art service has some");
}

/// The pages that show SteamGridDB's and IGDB's part: All games with the Genre and Length chips,
/// a game page with its facts, and Settings → Advanced with the keys' rows.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn game_info_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let mut f = store_mix();
    f.size = vec2(1280.0, 800.0);
    f.native_ppp = 1.5;
    for (title, genres, themes, hours) in [
        ("Fortnite", &["Shooter"][..], &["Action"][..], 10),
        (
            "Diablo IV",
            &["Role-playing (RPG)", "Hack and slash/Beat 'em up"][..],
            &["Fantasy"][..],
            30,
        ),
        (
            "Halo Infinite",
            &["Shooter"][..],
            &["Science fiction"][..],
            12,
        ),
        (
            "Forza Horizon 5",
            &["Racing", "Sport"][..],
            &["Open world"][..],
            60,
        ),
        ("Steam 00", &["Puzzle"][..], &[][..], 4),
    ] {
        let key = facts_key(&f, title);
        f.hosts.put_facts(&key, game_facts(genres, themes, hours));
    }
    f.l.go(Screen::AllGames);
    f.settle();
    f.shoot(&dir, "all-games-facts-desktop");
    f.l.genre_filter = Some("Shooter".into());
    f.l.length_filter = Some(nightjar_policy::game_info::library::Length::Medium);
    f.settle();
    f.shoot(&dir, "all-games-filtered-desktop");
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1014,
    });
    f.settle();
    f.shoot(&dir, "game-facts-desktop");
    f.l.go(Screen::Settings);
    f.l.settings_view.section = "Expert";
    f.l.game_info_keys.steamgriddb = "0123456789abcdef".into();
    f.settle();
    f.shoot(&dir, "settings-advanced-game-info-desktop");
}

/// A pairing key that cannot be read never arrives: the first-run page says why instead of the
/// creating line, and offers no search that cannot start.
#[test]
fn the_first_run_says_why_a_pairing_key_cannot_be_read() {
    let reason = format!(
        "{} (identity.json: is a directory)",
        crate::strings::PAIRING_KEY_UNREADABLE
    );
    let mut f = first_run_frames(Vec::new());
    f.l.identity_ready = false;
    f.l.identity_error = Some(reason.clone());
    f.l.go(Screen::Hosts);
    f.settle();
    assert!(shows(&f, &reason), "{:?}", f.drawn);
    assert!(
        !f.drawn
            .iter()
            .any(|t| t.starts_with("Creating this device")),
        "{:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Search again"),
        "no search can start without a key: {:?}",
        f.drawn
    );
}

// --- Text fields with a controller ---------------------------------------------------------------

/// A page with one of the dialogs that type with the on-screen keys, a controller in the hand.
fn typing_with_a_pad(dialog: Dialog) -> Frames {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.screen_keyboard = false;
    f.l.ask(dialog);
    f.settle();
    f
}

#[test]
fn a_controller_writes_both_fields_of_a_shortcut_and_a_new_one_starts_at_the_name() {
    let new = || Dialog::Shortcut {
        steps: Default::default(),
        id: None,
        name: String::new(),
        chord: String::new(),
        combo: None,
        error: None,
    };
    let mut f = typing_with_a_pad(new());
    pad_press(&mut f, Key::Enter);
    // Up from the keys is the chord's field; A there goes on to the keys that type into it.
    pad_press(&mut f, Key::ArrowUp);
    pad_press(&mut f, Key::Enter);
    pad_press(&mut f, Key::ArrowRight);
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(&f.l.dialog, Dialog::Shortcut { name, chord, .. } if name == "1" && chord == "2"),
        "{:?}",
        f.drawn
    );
    // Up again passes the chord on to the name, rather than staying at its caret.
    pad_press(&mut f, Key::ArrowUp);
    pad_press(&mut f, Key::ArrowUp);
    pad_press(&mut f, Key::Enter);
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(&f.l.dialog, Dialog::Shortcut { name, chord, .. } if name == "11" && chord == "2"),
        "{:?}",
        f.drawn
    );
    // The next one starts at its name, even left with the chord's field chosen.
    pad_press(&mut f, Key::ArrowUp);
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());
    f.l.ask(new());
    f.settle();
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(&f.l.dialog, Dialog::Shortcut { name, chord, .. } if name == "1" && chord.is_empty())
    );
}

#[test]
fn a_controller_gets_back_out_of_a_dialogs_text_field() {
    for dialog in [
        Dialog::Rename {
            host: 1,
            text: "Studio".into(),
        },
        Dialog::WakeAddresses {
            host: 1,
            text: "00:11:22:33:44:55".into(),
            invalid: false,
        },
        Dialog::ProfileName {
            id: None,
            name: "Travel".into(),
            settings: Overrides::default(),
            error: None,
        },
    ] {
        let mut f = typing_with_a_pad(dialog);
        pad_press(&mut f, Key::ArrowUp);
        assert!(f.ctx.text_edit_focused(), "Up reaches the field");
        pad_press(&mut f, Key::ArrowDown);
        assert!(!f.ctx.text_edit_focused(), "Down leaves it again");
        assert!(f.ctx.memory(|m| m.focused()).is_some() && !f.no_dialog());
    }
}

#[test]
fn a_refused_profile_name_keeps_the_keyboard_in_its_field() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    f.l.ask(Dialog::ProfileName {
        id: None,
        name: " ".into(),
        settings: Overrides::default(),
        error: None,
    });
    f.settle();
    f.press(Key::Enter);
    assert!(matches!(
        &f.l.dialog,
        Dialog::ProfileName { error: Some(_), .. }
    ));
    assert!(f.ctx.text_edit_focused(), "typing goes on");
}

// --- Focus after a dialog ------------------------------------------------------------------------

#[test]
fn a_changed_hotkey_gives_the_focus_back_to_its_own_row() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    f.l.go(Screen::StreamHotkeys);
    f.settle();
    let first = f.ctx.memory(|m| m.focused()).expect("the first Change");
    f.press(Key::ArrowDown);
    f.press(Key::ArrowDown);
    let third = f.ctx.memory(|m| m.focused()).expect("the third Change");
    assert_ne!(first, third);
    f.press(Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::StreamHotkey { .. }));
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(third));
}

#[test]
fn a_kept_shortcut_gives_the_focus_back_and_a_deleted_one_passes_it_on() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    for name in ["One", "Two"] {
        crate::shortcuts::save(&mut f.l.shortcuts, None, name, "CTRL + A").expect("it is valid");
    }
    let id = f.l.shortcuts.data[1].id.clone();
    f.l.go(Screen::Shortcuts);
    f.settle();
    let new = f.ctx.memory(|m| m.focused()).expect("New shortcut");
    let key = format!("shortcut-more:{id}");
    f.l.restore_key = Some(key.clone());
    f.settle();
    let more = f.ctx.memory(|m| m.focused()).expect("the \"…\" button");
    assert_eq!(f.l.focused_key.as_deref(), Some(key.as_str()));
    // Escape closes the menu alone.
    f.press(Key::Enter);
    assert!(
        shows(&f, "Move up") && !shows(&f, "Move down"),
        "{:?}",
        f.drawn
    );
    f.press(Key::Escape);
    assert!(f.l.screen == Screen::Shortcuts && !shows(&f, "Move up"));
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(more));
    let choose_delete = |f: &mut Frames| {
        f.press(Key::Enter);
        f.press(Key::ArrowDown);
        f.press(Key::Enter);
    };
    choose_delete(&mut f);
    assert!(matches!(f.l.dialog, Dialog::DeleteShortcut { .. }));
    // Cancel has the focus.
    f.press(Key::Enter);
    assert!(f.no_dialog() && f.l.shortcuts.data.len() == 2);
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(more));
    choose_delete(&mut f);
    click_in_dialog(&mut f, "Delete");
    f.settle();
    assert!(f.no_dialog() && f.l.shortcuts.data.len() == 1);
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(new),
        "the row has gone: the page's first button"
    );
}

#[test]
fn a_screen_reader_hears_which_shortcut_and_hotkey_a_button_is_for() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    crate::shortcuts::save(&mut f.l.shortcuts, None, "Task manager", "CTRL + A")
        .expect("it is valid");
    let said = |f: &Frames, label: &str, row: &str| {
        f.access.as_ref().unwrap().nodes.iter().any(|(_, n)| {
            n.label() == Some(label) && n.description().is_some_and(|d| d.starts_with(row))
        })
    };
    f.l.go(Screen::Shortcuts);
    f.settle();
    for button in ["Edit", "More"] {
        assert!(said(&f, button, "Task manager"), "{button}");
    }
    // Its keys as caps, and to a screen reader with the row.
    assert!(shows(&f, "Ctrl") && shows(&f, "A"), "{:?}", f.drawn);
    assert!(said(&f, "Edit", "Task manager, Ctrl+A"));
    f.l.go(Screen::StreamHotkeys);
    f.settle();
    let row = tr(crate::shortcuts::Action::from_hotkey("overlay")
        .expect("a hotkey")
        .label());
    for button in ["Change", "More"] {
        assert!(said(&f, button, row), "{button}");
    }
}

#[test]
fn a_controller_reads_a_long_list_of_shortcuts_before_importing_it() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    let mut entries = crate::shortcuts::Shortcuts::default();
    entries.data = (1..=40)
        .map(|n| crate::shortcuts::Shortcut {
            steps: vec![],
            id: n.to_string(),
            name: format!("Shortcut {n}"),
            keys: vec!["F1".into()],
        })
        .collect();
    f.l.ask(Dialog::ImportShortcuts(entries));
    f.settle();
    assert!(shows(&f, "Shortcut 1 · F1") && !shows(&f, "Shortcut 40 · F1"));
    for _ in 0..20 {
        pad_press(&mut f, Key::ArrowDown);
    }
    assert!(shows(&f, "Shortcut 40 · F1"), "{:?}", f.drawn);
    for _ in 0..20 {
        pad_press(&mut f, Key::ArrowUp);
    }
    assert!(shows(&f, "Shortcut 1 · F1"), "{:?}", f.drawn);
}

#[test]
fn shortcut_steps_can_be_added_reordered_and_removed_in_the_dialog() {
    let mut f = Frames::new(record("Studio", true, false), Reach::Online);
    f.l.ask(Dialog::Shortcut {
        steps: Default::default(),
        id: None,
        name: "Paste".into(),
        chord: "CTRL + C".into(),
        combo: None,
        error: None,
    });
    f.settle();
    click_in_dialog(&mut f, "Add step");
    f.settle();
    let Dialog::Shortcut { chord, .. } = &mut f.l.dialog else {
        panic!("editor closed")
    };
    assert!(chord.is_empty());
    *chord = "CTRL + V".into();
    f.settle();
    click_in_dialog(&mut f, "Move up");
    f.settle();
    assert!(shows(&f, "Move down"));
    click_in_dialog(&mut f, "Remove step");
    f.settle();
    assert!(matches!(&f.l.dialog, Dialog::Shortcut {chord,..} if chord == "CTRL + C"));
    click_in_dialog(&mut f, "Save");
    f.settle();
    assert_eq!(f.l.shortcuts.data[0].keys, ["CTRL", "C"]);
    assert!(f.l.shortcuts.data[0].steps.is_empty());
}

#[test]
fn controller_opens_a_timing_keypad_and_back_keeps_the_shortcut_dialog() {
    let mut f = typing_with_a_pad(Dialog::Shortcut {
        steps: Default::default(),
        id: None,
        name: "Paste".into(),
        chord: "CTRL + V".into(),
        combo: None,
        error: None,
    });
    let field = Id::unique(("shortcut-duration", "Hold (ms)"));
    f.ctx.memory_mut(|m| m.request_focus(field));
    f.settle();
    pad_press(&mut f, Key::Enter);
    assert!(numpad::is_open(&f.ctx));
    pad_press(&mut f, Key::Escape);
    assert!(!numpad::is_open(&f.ctx));
    assert!(matches!(f.l.dialog, Dialog::Shortcut { .. }));
}
