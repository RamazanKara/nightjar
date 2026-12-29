//! Unit tests for `nightjar_policy::console` covering merging, hidden items, recents,
//! favourites, Home filtering/sorting/grouping, and classic app matching.

use super::filters::project_home;
use super::*;
use crate::http::native_api::library::{Artwork, Game, Library, Store};
use crate::http::native_api::session::{Action, ActionId, Owner, Session, SessionApp, State};
use crate::http::{GameExtra, HostCapabilities, parse_app_list};
use std::collections::BTreeMap;

fn game(
    install_id: &str,
    app_id: u32,
    title: &str,
    game_id: Option<&str>,
    store: Option<(&str, &str)>,
    installed: Option<bool>,
    running: bool,
) -> Game {
    Game {
        install_id: install_id.into(),
        app_id,
        title: title.into(),
        game_id: game_id.map(str::to_owned),
        store: store.map(|(src, name)| Store {
            source: src.into(),
            id: "1".into(),
            name: name.into(),
        }),
        installed,
        running,
        artwork: Artwork {
            cover: Some(format!("/c/{install_id}")),
            hero: None,
            version: "v1".into(),
        },
        last_played: None,
        playtime_minutes: None,
        collections: Vec::new(),
        update: None,
    }
}

fn source<'a>(id: u64, uid: &'a str, name: &'a str, online: bool, lib: &'a Library) -> Source<'a> {
    Source {
        id,
        unique_id: uid,
        name,
        online,
        paired: true,
        library: Some(lib),
        classic: false,
        last_played: None,
        playtime_minutes: None,
        collections: None,
        session: None,
        host_control: false,
        resume_only: false,
    }
}

#[test]
#[ignore = "release benchmark, run explicitly with --ignored --nocapture"]
fn library_merge_benchmark() {
    use std::time::{Duration, Instant};

    let lib = Library {
        revision: "r1".into(),
        games: (1..=5000)
            .map(|i| {
                // Shuffle titles deterministically so the sort sees unsorted input.
                game(
                    &format!("uuid-{i}"),
                    i,
                    &format!("Game {:06} from a collection", i * 149 % 5000),
                    Some(&format!("steam:{i}")),
                    Some(("steam", "Steam")),
                    Some(i % 4 != 0),
                    false,
                )
            })
            .collect(),
    };
    let collections = lib
        .games
        .iter()
        .map(|g| {
            (
                g.install_id.clone(),
                vec![format!("Shelf {}", g.app_id % 16), "Favourite Games".into()],
            )
        })
        .collect();
    let mut pc = source(1, "pc-a", "Living room", true, &lib);
    pc.collections = Some(&collections);
    let hidden: Vec<_> = lib
        .games
        .iter()
        .step_by(10)
        .map(|g| Favourite {
            host: pc.unique_id.into(),
            install_id: g.install_id.clone(),
            app_id: g.app_id,
            title: String::new(),
        })
        .collect();
    let mut times = [Duration::ZERO; 11];
    for elapsed in &mut times {
        let start = Instant::now();
        let (shown, away) = split_hidden(merge_library(&[pc]), &[pc], &hidden);
        *elapsed = start.elapsed();
        assert_eq!(away.len(), hidden.len());
        assert_eq!(shown.len() + away.len(), lib.games.len());
    }
    times.sort_unstable();
    println!(
        "Merge {} games and hide {}, median {:?}",
        lib.games.len(),
        hidden.len(),
        times[times.len() / 2]
    );
}

#[test]
fn an_update_line_says_what_is_left_and_who_can_start_it() {
    use crate::http::native_api::library::{GameUpdate, UpdateState};
    let line = |state, total, done| {
        UpdateLine::of(&GameUpdate {
            state,
            bytes_total: total,
            bytes_done: done,
        })
    };
    let waiting = |bytes| Some(UpdateLine::Waiting { bytes });
    let updating = |percent| Some(UpdateLine::Updating { percent });
    assert_eq!(line(UpdateState::Waiting, None, None), waiting(None));
    assert_eq!(line(UpdateState::Waiting, Some(0), None), waiting(None));
    assert_eq!(
        line(UpdateState::Waiting, Some(12), Some(2)),
        waiting(Some(10))
    );
    assert_eq!(line(UpdateState::Updating, None, None), updating(None));
    assert_eq!(
        line(UpdateState::Updating, Some(1000), Some(409)),
        updating(Some(40))
    );
    // Nearly there is not there; all of it is here and the store unpacks it.
    assert_eq!(
        line(UpdateState::Updating, Some(1000), Some(999)),
        updating(Some(99))
    );
    for done in [1000, 5000] {
        assert_eq!(
            line(UpdateState::Updating, Some(1000), Some(done)),
            updating(None)
        );
    }
    assert_eq!(
        line(UpdateState::Updating, Some(u64::MAX), Some(u64::MAX / 2)),
        updating(Some(49))
    );
    assert_eq!(
        line(UpdateState::Paused, Some(100), None),
        Some(UpdateLine::Paused { percent: Some(0) })
    );
    assert_eq!(line(UpdateState::Unknown, Some(100), None), None);
    assert!(UpdateLine::Waiting { bytes: None }.can_start());
    assert!(UpdateLine::Paused { percent: None }.can_start());
    assert!(!UpdateLine::Updating { percent: None }.can_start());
}

#[test]
fn only_an_online_pc_with_the_game_installed_has_an_update_to_show() {
    use crate::http::native_api::library::{GameUpdate, UpdateState};
    let library = |installed, running| {
        let mut one = game(
            "a",
            1,
            "Dota 2",
            Some("steam:570"),
            None,
            installed,
            running,
        );
        one.update = Some(GameUpdate {
            state: UpdateState::Waiting,
            bytes_total: Some(12),
            bytes_done: None,
        });
        Library {
            revision: "r".into(),
            games: vec![one],
        }
    };
    let waiting = Some(UpdateLine::Waiting { bytes: Some(12) });
    let line =
        |lib: &Library, online| merge_library(&[source(1, "pc", "PC", online, lib)])[0].update();
    let there = library(Some(true), false);
    assert_eq!(line(&there, true), waiting);
    assert_eq!(line(&there, false), None, "a saved list is old news");
    assert_eq!(line(&library(None, false), true), waiting);
    assert_eq!(line(&library(Some(false), false), true), None);
    assert_eq!(line(&library(Some(true), true), true), None, "it runs");

    // Android reads the copy as JSON.
    let entries = merge_library(&[source(1, "pc", "PC", true, &there)]);
    let json = serde_json::to_value(&entries[0].copies[0]).unwrap();
    assert_eq!(
        json["update"],
        serde_json::json!({"kind": "waiting", "bytes": 12})
    );
}

#[test]
fn hidden_device_only_offers_resume_and_keeps_other_copies() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game("i1", 1, "Running", None, None, None, true),
            game("i2", 2, "Shared", Some("same"), None, None, false),
        ],
    };
    let mut hidden = source(1, "a", "PC", true, &lib);
    let star = favourite_for(&[hidden], 1, 2).unwrap();
    hidden.resume_only = true;
    assert!(merge_library(&[hidden]).is_empty());
    assert!(favourite_games(&[hidden], std::slice::from_ref(&star)).is_empty());
    assert_eq!(continue_playing(&[hidden])[0].app_id, 1);
    let other = source(2, "b", "PC", true, &lib);
    assert!(
        merge_library(&[hidden, other])
            .iter()
            .all(|e| e.best().host == 2)
    );
    hidden.resume_only = false;
    assert_eq!(favourite_games(&[hidden], &[star]).len(), 1);
}

#[test]
fn merges_by_game_id_and_keeps_manual_apps_separate() {
    let lib_a = Library {
        revision: "r1".into(),
        games: vec![
            game(
                "i1",
                1,
                "Portal",
                Some("steam:400"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game("m1", 2, "Notepad", None, None, None, false),
        ],
    };
    let lib_b = Library {
        revision: "r2".into(),
        games: vec![
            game(
                "i9",
                9,
                "Portal",
                Some("steam:400"),
                Some(("steam", "Steam")),
                Some(false),
                false,
            ),
            game("m1", 2, "Notepad", None, None, None, false),
        ],
    };
    let s1 = source(1, "pc-a", "A", true, &lib_a);
    let s2 = source(2, "pc-b", "B", true, &lib_b);
    let merged = merge_library(&[s1, s2]);
    assert_eq!(merged.len(), 3);
    let portal = merged.iter().find(|e| e.title == "Portal").unwrap();
    assert_eq!(portal.copies.len(), 2);
    assert!(portal.installed());
    assert_eq!(portal.best().host_uid, "pc-a");
}

#[test]
fn merge_rich_preserves_unadded_and_extra_art() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![game(
            "",
            0,
            "Celeste",
            Some("gog:c"),
            Some(("gog", "GOG")),
            Some(true),
            false,
        )],
    };
    let extra = vec![GameExtra {
        added: false,
        launchable: Some(false),
        hero: Some("/hero".into()),
        logo: Some("/logo".into()),
        landscape: None,
    }];
    let rich = RichSource {
        source: source(1, "pc-a", "A", true, &lib),
        extra: Some(&extra),
    };
    let merged = merge_rich_library(&[rich]);
    assert_eq!(merged.len(), 1);
    assert!(!merged[0].added());
    assert_eq!(merged[0].best().launchable, Some(false));
    assert_eq!(merged[0].best().hero_path.as_deref(), Some("/hero"));
}

#[test]
fn hidden_split_and_tracker_and_reconcile_work_end_to_end() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game(
                "uuid-a",
                101,
                "Portal",
                Some("steam:400"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "uuid-b",
                202,
                "Hades",
                Some("epic:h"),
                Some(("epic", "Epic")),
                Some(true),
                false,
            ),
        ],
    };
    let mut src = source(1, "pc-1", "Living Room", true, &lib);
    let src_copy = src;
    let keys = hide_keys(&[src_copy], 1, 101);
    assert_eq!(keys.len(), 1);
    let mut tracker = HiddenTracker::following(Vec::new());
    assert!(tracker.changed(&keys));
    assert!(!tracker.changed(&keys));

    let merged = merge_library(&[src]);
    let (shown, hidden) = split_hidden(merged, &[src], &keys);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Hades");
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].title, "Portal");

    src.paired = true;
    let stale_fav = Favourite {
        host: "pc-1".into(),
        install_id: "uuid-a".into(),
        app_id: 99,
        title: "Old Title".into(),
    };
    let repaired = reconcile_starred(&[stale_fav], &[src]).unwrap();
    assert_eq!(repaired[0].app_id, 101);
    assert_eq!(repaired[0].title, "Portal");
}

#[test]
fn saved_games_keep_first_matches_and_only_repair_favourites_by_install_id() {
    let lib = Library {
        revision: "r1".into(),
        games: [
            ("", 7, "Bare"),
            ("A", 8, "First"),
            ("a", 9, "Second"),
            ("B", 0, "Renamed"),
            ("c", 2, ""),
            ("d", 3, "Added"),
            ("", 3, "Later"),
        ]
        .into_iter()
        .map(|(id, app, name)| game(id, app, name, None, None, None, false))
        .collect(),
    };
    let src = source(1, "pc", "PC", true, &lib);
    let saved = |id: &str, app_id| Favourite {
        host: "pc".into(),
        install_id: id.into(),
        app_id,
        title: "Saved".into(),
    };
    let keys = [
        saved("a", 7),
        saved("A", 15),
        saved("b", 20),
        saved("c", 30),
        saved("", 8),
        saved("d", 3),
        saved("other", 8),
    ];
    let repaired = reconcile_starred(&keys, &[src]).unwrap();
    let values: Vec<_> = repaired
        .iter()
        .map(|f| (f.app_id, f.title.as_str()))
        .collect();
    assert_eq!(
        values,
        [
            (8, "First"),
            (8, "First"),
            (20, "Renamed"),
            (2, "Saved"),
            (8, "Saved"),
            (3, "Added"),
            (8, "Saved")
        ]
    );
    assert_eq!(reconcile_starred(&repaired, &[src]), None);
    let listings = build_hidden_listings(&keys, &[src]);
    let names: Vec<_> = listings[0].games.iter().map(|g| g.title.as_str()).collect();
    assert_eq!(
        names,
        [
            "Added", "Bare", "First", "First", "Renamed", "Saved", "Saved"
        ]
    );
    let missing = Source {
        library: None,
        ..src
    };
    assert_eq!(reconcile_starred(&keys, &[missing, src]), None);
    assert!(
        build_hidden_listings(&keys, &[missing, src])[0]
            .games
            .iter()
            .all(|g| g.title == "Saved")
    );
}

#[test]
fn starred_rows_follow_the_first_paired_pc_and_keep_distinct_installs() {
    let mut lib = Library {
        revision: "r1".into(),
        games: vec![
            game("a", 9, "First", None, None, None, false),
            game("b", 9, "Second", None, None, None, false),
            game("", 0, "No app number", None, None, None, false),
            game("c", 2, "Uninstalled", None, None, Some(false), false),
        ],
    };
    lib.games
        .extend((10..=100).map(|i| game(&i.to_string(), i, "Game", None, None, None, false)));
    let paired = source(1, "pc", "PC", true, &lib);
    let unpaired = Source {
        id: 2,
        paired: false,
        library: None,
        ..paired
    };
    let offline = Source {
        id: 3,
        unique_id: "away",
        online: false,
        library: None,
        ..paired
    };
    let sources = [unpaired, paired, offline];
    let saved = |id: &str, app_id| Favourite {
        host: "pc".into(),
        install_id: id.into(),
        app_id,
        title: "Saved".into(),
    };
    let mut keys = vec![
        saved("A", 1),
        saved("b", 9),
        saved("", 9),
        saved("a", 7),
        saved("c", 2),
        saved("", 0),
        Favourite {
            host: "away".into(),
            ..saved("a", 9)
        },
    ];
    let first = favourite_games(&sources, &keys);
    let labels: Vec<_> = first
        .iter()
        .map(|s| (s.host, s.app_id, s.title.as_str()))
        .collect();
    assert_eq!(labels, [(1, 9, "First"), (1, 9, "Second"), (3, 9, "Saved")]);
    assert_eq!(favourite_games(&sources, &keys[..4]), first[..2]);

    keys.extend((10..=100).map(|i| saved(&i.to_string(), i)));
    let hidden = [saved("a", 9), saved("20", 30), saved("", 40)];
    for selected in [&keys[..7], &keys[..]] {
        let all = favourite_games(&sources, selected);
        assert_eq!(projections::favourites_shown(&sources, selected, &[]), all);
        let expected: Vec<_> = all
            .into_iter()
            .filter(|s| not_hidden(&sources, s.host, s.app_id, &hidden))
            .collect();
        assert_eq!(
            projections::favourites_shown(&sources, selected, &hidden),
            expected
        );
    }
}

#[test]
fn indexed_hidden_games_agree_with_individual_lookups() {
    let lib = Library {
        revision: "r1".into(),
        games: [
            ("a", 1),
            ("b", 2),
            ("B", 3),
            ("c", 2),
            ("C", 2),
            ("", 4),
            ("Ä", 0),
        ]
        .into_iter()
        .map(|(id, app)| game(id, app, id, None, None, None, false))
        .collect(),
    };
    let mut src = source(1, "pc", "PC", true, &lib);
    let ids = ["", "A", "B", "c", "stale", "Ä", "ä"];
    let saved = |host: &str, id: &str, app_id| Favourite {
        host: host.into(),
        install_id: id.into(),
        app_id,
        title: String::new(),
    };
    for library in [Some(&lib), None] {
        src.library = library;
        for id in ids {
            for app in 0..=4 {
                let mut keys = vec![saved("other", "a", 1), saved("pc", id, app)];
                for extra in [None, Some(saved("pc", "", app)), Some(saved("pc", "b", 2))] {
                    keys.extend(extra);
                    let lookup = hidden::HiddenGames::new(&src, &keys);
                    for probe in ids {
                        for number in 0..=4 {
                            assert_eq!(
                                lookup.contains(probe, number),
                                is_hidden(&src, probe, number, &keys),
                                "checking {probe:?}/{number} with {keys:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn hidden_split_preserves_copy_order_and_drops_empty_entries() {
    let lib = Library {
        revision: "r".into(),
        games: vec![game("a", 1, "A", Some("game"), None, None, false)],
    };
    let sources = [
        source(1, "first", "First", true, &lib),
        source(2, "second", "Second", true, &lib),
        source(3, "third", "Third", true, &lib),
    ];
    let mut entries = merge_library(&sources);
    entries.push(Entry {
        key: String::new(),
        title: String::new(),
        copies: Vec::new(),
    });
    let hidden = [Favourite {
        host: "second".into(),
        install_id: "A".into(),
        app_id: 1,
        title: "A".into(),
    }];
    for hosts in [&sources[..], &sources[..1]] {
        let (shown, away) = split_hidden(entries.clone(), hosts, &hidden);
        assert_eq!((shown.len(), away.len()), (1, 1));
        assert_eq!(
            shown[0].copies.iter().map(|c| c.host).collect::<Vec<_>>(),
            [1, 3]
        );
        assert_eq!(away[0].copies, entries[0].copies[1..2]);
        assert_eq!(shown[0].key, away[0].key);
        assert_eq!(shown[0].title, away[0].title);
    }
    assert_eq!(
        split_hidden(entries, &sources, &[]),
        (merge_library(&sources), vec![])
    );
}

#[test]
fn hidden_games_follow_install_ids_without_hiding_reused_app_numbers() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game("first", 101, "Alpha", None, None, Some(true), false),
            game("second", 202, "Beta", None, None, Some(true), false),
            game("SECOND", 303, "Gamma", None, None, Some(true), false),
        ],
    };
    let src = source(1, "pc-1", "Desk", true, &lib);
    let saved = |install: &str, app_id| Favourite {
        host: "pc-1".into(),
        install_id: install.into(),
        app_id,
        title: String::new(),
    };
    let keys = [saved("FIRST", 101)];
    assert!(is_hidden(&src, "classic-uuid", 101, &keys));
    assert!(is_hidden(&src, "first", 404, &keys));
    assert!(!is_hidden(&src, "second", 101, &keys));
    assert!(!is_hidden(
        &src,
        "classic-uuid",
        404,
        &[saved("first", 404)]
    ));
    assert!(!is_hidden(&src, "second", 202, &[saved("second", 202)]));
    assert!(!is_hidden(&src, "", 0, &[saved("", 0)]));
    assert!(!is_hidden(&src, "first", 101, &[]));
}

#[test]
fn ambiguous_install_id_hides_only_targeted_app_id() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game(
                "dup-id",
                101,
                "Alpha",
                Some("steam:1"),
                None,
                Some(true),
                false,
            ),
            game(
                "dup-id",
                202,
                "Beta",
                Some("steam:2"),
                None,
                Some(true),
                false,
            ),
            game("dup-manual", 303, "Manual A", None, None, Some(true), false),
            game("dup-manual", 404, "Manual B", None, None, Some(true), false),
        ],
    };
    let src = source(1, "pc-1", "Desk", true, &lib);
    let keys = hide_keys(&[src], 1, 101);
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].install_id, "");
    assert_eq!(keys[0].app_id, 101);
    assert!(is_hidden(&src, "dup-id", 101, &keys));
    assert!(!is_hidden(&src, "dup-id", 202, &keys));

    let manual_keys = hide_keys(&[src], 1, 303);
    assert_eq!(manual_keys.len(), 1);
    assert_eq!(manual_keys[0].install_id, "");
    assert_eq!(manual_keys[0].app_id, 303);
    assert!(is_hidden(&src, "dup-manual", 303, &manual_keys));
    assert!(!is_hidden(&src, "dup-manual", 404, &manual_keys));

    let keys_by_id = hide_keys_by_id(&[src], "pc-1", 202);
    assert_eq!(keys_by_id.len(), 1);
    assert_eq!(keys_by_id[0].install_id, "");
    assert!(is_hidden(&src, "dup-id", 202, &keys_by_id));
    assert!(!is_hidden(&src, "dup-id", 101, &keys_by_id));
}

#[test]
fn home_projection_filters_searches_and_sorts() {
    let mut g1 = game(
        "i1",
        1,
        "Alpha",
        Some("steam:1"),
        Some(("steam", "Steam")),
        Some(true),
        false,
    );
    g1.last_played = Some(100);
    let mut g2 = game(
        "i2",
        2,
        "Zeta",
        Some("epic:2"),
        Some(("epic", "Epic Games")),
        Some(false),
        false,
    );
    g2.last_played = Some(500);
    let lib = Library {
        revision: "r1".into(),
        games: vec![g1, g2],
    };
    let mut times = BTreeMap::new();
    times.insert("i1".into(), 100);
    times.insert("i2".into(), 500);
    let mut src = source(1, "pc-1", "Desk", true, &lib);
    src.last_played = Some(&times);
    let merged = merge_library(&[src]);
    let proj = project_home(
        &merged,
        &[],
        &[src],
        &[],
        &LibraryFilter::All,
        "ze",
        Sort {
            by: HomeSort::LastPlayed,
            order: HomeOrder::Descending,
        },
    );
    assert_eq!(proj.cards.len(), 1);
    assert_eq!(proj.cards[0].title, "Zeta");
    assert!(proj.chips.iter().any(|c| c.key == "filter:installed"));
}

#[test]
fn a_game_only_the_library_marks_running_is_another_devices() {
    // Desktop left running by a laptop: the library marks it running for every device, and
    // serverinfo names it only to the laptop.
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game("d", 7, "Desktop", None, None, None, true),
            game("p", 10, "Portal", None, None, Some(true), false),
        ],
    };
    let src = source(1, "pc-1", "Desk", true, &lib);
    assert!(runs_for_another_device(&src, 7, Some(None)));
    // Serverinfo names it to this device, not read yet, or another game is asked about.
    assert!(!runs_for_another_device(&src, 7, Some(Some(7))));
    assert!(!runs_for_another_device(&src, 7, None));
    assert!(!runs_for_another_device(&src, 10, Some(None)));
    // A PC that is away keeps an old library, and a session of the game here is this device's.
    assert!(!runs_for_another_device(
        &source(1, "pc-1", "Desk", false, &lib),
        7,
        Some(None)
    ));
    let session = Session {
        revision: 1,
        state: State::Suspended,
        owner: Owner::You,
        app: None,
        game_running: true,
        since_unix_ms: None,
        suspended_until_unix_ms: None,
        launcher: None,
        launch_step: None,
        radeon_profile: None,
        microphone_busy: false,
        playing_on: None,
        moved_to: None,
        owns_game: true,
        press_failed: false,
        actions: Vec::new(),
    };
    let mut own = source(1, "pc-1", "Desk", true, &lib);
    own.session = Some(&session);
    assert!(!runs_for_another_device(&own, 7, Some(None)));
}

#[test]
fn a_confirmed_quit_of_another_devices_game_goes_ahead() {
    assert_eq!(recheck_quit(None, None, true), Running::Same);
    // Nothing runs any more, or the game the prompt named has gone: nothing to quit.
    assert_eq!(recheck_quit(None, None, false), Running::Gone);
    assert_eq!(recheck_quit(Some(7), None, true), Running::Gone);
    assert_eq!(recheck_quit(Some(7), Some(8), true), Running::Changed);
    assert_eq!(recheck_quit(Some(7), Some(7), false), Running::Same);
}

#[test]
fn detail_identifies_other_device_and_classic_app_matching() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![game("u1", 10, "Portal", None, None, Some(true), false)],
    };
    let session = Session {
        revision: 1,
        state: State::Streaming,
        owner: Owner::OtherDevice,
        app: Some(SessionApp {
            install_id: "u1".into(),
            app_id: 10,
            title: "Portal".into(),
        }),
        game_running: true,
        since_unix_ms: None,
        suspended_until_unix_ms: None,
        launcher: None,
        launch_step: None,
        radeon_profile: None,
        microphone_busy: false,
        playing_on: None,
        moved_to: None,
        owns_game: false,
        press_failed: false,
        actions: vec![Action {
            id: ActionId::CloseGame,
            allowed: true,
            reason: None,
        }],
    };
    let mut src = source(1, "pc-1", "Desk", true, &lib);
    src.session = Some(&session);
    src.host_control = true;
    let d = detail(&src, 10, true);
    assert_eq!(d.state, GameState::Running);
    assert!(d.held_by_other);
    assert_eq!(d.end, EndAction::CloseGame);
    assert!(!d.can_start);

    assert_eq!(classic_app(&[(77, "U1")], "u1", 999), Some(77));
    assert_eq!(classic_app(&[(77, "")], "", 77), Some(77));

    let mut cols: BTreeMap<String, Vec<String>> = BTreeMap::new();
    cols.insert("u1".into(), vec!["Co-op".into()]);
    assert_eq!(cols["u1"][0], "Co-op");
}

#[test]
fn filtering_cached_titles_before_sorting_preserves_the_order_and_counts() {
    let lib = Library {
        revision: "saved".into(),
        games: vec![
            game(
                "i1",
                1,
                "ÄBC",
                Some("steam:1"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "i2",
                2,
                "äbc",
                Some("epic:2"),
                Some(("epic", "Epic")),
                Some(false),
                false,
            ),
            game("i3", 3, "Gone", None, None, None, false),
            game("i4", 4, "Arcade", None, None, None, false),
            game("i5", 5, "Alias", None, None, None, false),
        ],
    };
    let sources = [source(1, "pc", "PC", true, &lib)];
    let mut entries = merge_library(&sources);
    for (i, entry) in entries.iter_mut().enumerate() {
        let copy = &mut entry.copies[0];
        copy.added = entry.title != "Alias";
        copy.last_played = (i % 2 == 0).then_some(123);
        copy.playtime_minutes = (i % 3 == 0).then_some(17);
        if i % 2 == 0 {
            copy.collections = vec![" Coop ".into(), "cOOP".into(), "  ".into()];
        }
    }
    let titles: Vec<_> = entries.iter().map(|e| e.title.to_lowercase()).collect();
    let mut chips = library_filters(&entries);
    let played = Played {
        sources: &sources,
        recents: &[],
    };
    let matches = |e: &&Entry| e.title != "Gone";
    filters::recount_filters(&mut chips, entries.iter().filter(matches), 0);
    for chip in chips {
        for by in HomeSort::ALL {
            for order in HomeOrder::ALL {
                let sort = Sort { by, order };
                let expected: Vec<_> = filtered(&entries, &chip.filter, sort, played)
                    .into_iter()
                    .filter(matches)
                    .map(|e| &e.key)
                    .collect();
                let indices =
                    filters::filtered_indices(&entries, &chip.filter, sort, played, |i| {
                        (titles[i] != "gone").then_some(titles[i].as_str())
                    });
                assert_eq!(chip.count, expected.len());
                assert_eq!(
                    indices.iter().map(|&i| &entries[i].key).collect::<Vec<_>>(),
                    expected
                );
            }
        }
    }
}

#[test]
fn library_memo_invalidates_when_source_metadata_or_session_changes() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![game(
            "u1",
            10,
            "Portal",
            Some("steam:400"),
            Some(("steam", "Steam")),
            Some(true),
            false,
        )],
    };
    let memo = LibraryMemo::default();
    let src = source(1, "pc-1", "Desk", true, &lib);
    let first = memo.get(&[src], &[]);
    assert_eq!(memo.merges(), 1);
    assert_eq!(first.shown()[0].best().host_name, "Desk");
    assert!(!first.shown()[0].running());

    // Identical inputs hit the cache without re-merging.
    let hit = memo.get(&[src], &[]);
    assert_eq!(memo.merges(), 1);
    assert!(std::ptr::eq(first.all(), first.shown()));
    assert!(std::ptr::eq(first.shown(), hit.shown()));

    // Renaming the PC must invalidate the memo.
    let mut renamed = src;
    renamed.name = "Living Room";
    let merged_renamed = memo.get(&[renamed], &[]);
    assert_eq!(memo.merges(), 2);
    assert_eq!(merged_renamed.shown()[0].best().host_name, "Living Room");

    // Updating playtime or collections must invalidate the memo.
    let mut playtime = BTreeMap::new();
    playtime.insert("u1".into(), 120);
    let mut with_playtime = renamed;
    with_playtime.playtime_minutes = Some(&playtime);
    let merged_pt = memo.get(&[with_playtime], &[]);
    assert_eq!(memo.merges(), 3);
    assert_eq!(merged_pt.shown()[0].playtime_minutes(), Some(120));

    let mut cols = BTreeMap::new();
    cols.insert("u1".into(), vec!["Favorites".into()]);
    let mut with_cols = with_playtime;
    with_cols.collections = Some(&cols);
    let merged_cols = memo.get(&[with_cols], &[]);
    assert_eq!(memo.merges(), 4);
    assert_eq!(merged_cols.shown()[0].collections(), vec!["Favorites"]);

    // Starting a session on the PC must invalidate the memo even when Library is unchanged.
    let session = Session {
        revision: 1,
        state: State::Streaming,
        owner: Owner::OtherDevice,
        app: Some(SessionApp {
            install_id: "u1".into(),
            app_id: 10,
            title: "Portal".into(),
        }),
        game_running: true,
        since_unix_ms: None,
        suspended_until_unix_ms: None,
        launcher: None,
        launch_step: None,
        radeon_profile: None,
        microphone_busy: false,
        playing_on: None,
        moved_to: None,
        owns_game: true,
        press_failed: false,
        actions: Vec::new(),
    };
    let mut with_session = with_cols;
    with_session.session = Some(&session);
    let merged_running = memo.get(&[with_session], &[]);
    assert_eq!(memo.merges(), 5);
    assert!(merged_running.shown()[0].running());
}

#[test]
fn zero_installed_chips_distinct_install_ids_and_newer_recents_follow_policy() {
    let lib_uninstalled = Library {
        revision: "r1".into(),
        games: vec![game("id-old", 42, "Old", None, None, Some(false), false)],
    };
    let mut lp = BTreeMap::new();
    lp.insert("id-old".into(), 100u64);
    let mut s1 = source(1, "pc-1", "PC", true, &lib_uninstalled);
    s1.last_played = Some(&lp);
    let entries = merge_library(&[s1]);

    // DA-L2: when nothing is installed, emit only NotInstalled (never Installed (0)).
    let chips = library_filters(&entries);
    assert!(chips.iter().all(|c| c.filter != LibraryFilter::Installed));
    assert!(
        chips
            .iter()
            .any(|c| c.filter == LibraryFilter::NotInstalled && c.count == 1)
    );

    // DA-L3: distinct non-empty install_ids must not match by app_id fallback.
    let lib_both = Library {
        revision: "r2".into(),
        games: vec![game("id-new", 42, "New", None, None, Some(true), false)],
    };
    let s2 = source(1, "pc-1", "PC", true, &lib_both);
    let starred = favourite_games(
        &[s2],
        &[Favourite {
            host: "pc-1".into(),
            install_id: "id-other".into(),
            app_id: 42,
            title: "Other".into(),
        }],
    );
    assert!(starred.is_empty());

    // DA-L4: last_played prefers newer local recent timestamp over stale store timestamp.
    let recents = vec![Recent {
        host: "pc-1".into(),
        install_id: "id-old".into(),
        app_id: 42,
        title: "Old".into(),
        at: 250,
    }];
    assert_eq!(last_played(&entries[0], &[s1], &recents), Some(250));
    let recent = |id: &str, host: &str, at| Recent {
        install_id: id.into(),
        host: host.into(),
        at,
        ..recents[0].clone()
    };
    let history = [
        recent("ID-OLD", "pc-1", 50),
        recent("new", "pc-1", 500),
        recent("id-old", "other", 400),
        recent("", "pc-1", 150),
    ];
    assert_eq!(last_played(&entries[0], &[s1], &history[..3]), Some(100));
    assert_eq!(last_played(&entries[0], &[], &history), Some(150));
    let moved = Source {
        unique_id: "other",
        ..s1
    };
    assert_eq!(last_played(&entries[0], &[moved], &history), Some(400));
}

#[test]
fn classic_apps_without_art_version_retain_covers_and_preserve_cache_busting() {
    let xml = "<?xml version=\"1.0\"?><root status_code=\"200\">\
        <App><AppTitle>Sunshine Game</AppTitle><ID>101</ID></App>\
        <App><AppTitle>Versioned Game</AppTitle><ID>202</ID><ArtVersion>v42</ArtVersion></App>\
        <App><AppTitle>Invalid Id</AppTitle><ID>0</ID><ArtVersion>v99</ArtVersion></App>\
        <App><AppTitle>Negative Id</AppTitle><ID>-1</ID><ArtVersion>v99</ArtVersion></App>\
        </root>";
    let parsed = parse_app_list(xml, &HostCapabilities::UNKNOWN).unwrap();
    let classic = ClassicApps::of(&parsed);
    let lib = classic_library(&classic, None);

    assert_eq!(lib.games.len(), 4);
    assert_eq!(lib.games[0].artwork.cover.as_deref(), Some("101"));
    assert_eq!(lib.games[0].artwork.version, "");
    assert_eq!(lib.games[1].artwork.cover.as_deref(), Some("202"));
    assert_eq!(lib.games[1].artwork.version, "v42");
    assert_eq!(lib.games[2].artwork.cover, None);
    assert_eq!(lib.games[2].artwork.version, "v99");
    assert_eq!(lib.games[3].artwork.cover, None);
    assert_eq!(lib.games[3].artwork.version, "v99");

    let mut src = source(1, "sunshine-1", "Sunshine PC", true, &lib);
    src.classic = true;
    let merged = merge_library(&[src]);
    assert_eq!(merged.len(), 4);

    let sunshine = merged.iter().find(|e| e.title == "Sunshine Game").unwrap();
    assert!(sunshine.best().has_cover);
    assert!(sunshine.cover().is_some());

    let versioned = merged.iter().find(|e| e.title == "Versioned Game").unwrap();
    assert!(versioned.best().has_cover);
    assert!(versioned.cover().is_some());

    let zero_id = merged.iter().find(|e| e.title == "Invalid Id").unwrap();
    assert!(!zero_id.best().has_cover);
    assert!(zero_id.cover().is_none());

    let negative_id = merged.iter().find(|e| e.title == "Negative Id").unwrap();
    assert!(!negative_id.best().has_cover);
    assert!(negative_id.cover().is_none());
}

#[test]
fn multi_host_entry_cover_prefers_online_classic_sunshine_without_art_version() {
    let xml = "<?xml version=\"1.0\"?><root status_code=\"200\">\
        <App><AppTitle>Sunshine Game</AppTitle><ID>101</ID></App>\
        </root>";
    let parsed = parse_app_list(xml, &HostCapabilities::UNKNOWN).unwrap();
    let classic = ClassicApps::of(&parsed);
    let mut sunshine_lib = classic_library(&classic, None);
    assert_eq!(sunshine_lib.games[0].artwork.version, "");
    sunshine_lib.games[0].game_id = Some("steam:101".into());

    let mut sunshine_src = source(1, "sunshine-online", "Sunshine PC", true, &sunshine_lib);
    sunshine_src.classic = true;

    // Companion offline copy that has a cover, plus online copy without a cover.
    let offline_with_cover = Library {
        revision: "r-off".into(),
        games: vec![game(
            "off-101",
            101,
            "Sunshine Game",
            Some("steam:101"),
            Some(("steam", "Steam")),
            Some(true),
            false,
        )],
    };
    let offline_src = source(2, "pc-offline", "Offline PC", false, &offline_with_cover);

    let mut coverless_game = game(
        "nocover-101",
        101,
        "Sunshine Game",
        Some("steam:101"),
        Some(("steam", "Steam")),
        Some(true),
        false,
    );
    coverless_game.artwork.cover = None;
    let online_coverless = Library {
        revision: "r-nocover".into(),
        games: vec![coverless_game],
    };
    let coverless_src = source(3, "pc-nocover", "No Cover PC", true, &online_coverless);

    let merged = merge_library(&[offline_src, coverless_src, sunshine_src]);
    assert_eq!(merged.len(), 1);
    let entry = &merged[0];
    assert_eq!(entry.copies.len(), 3);
    let selected = entry
        .cover()
        .expect("online Sunshine copy without ArtVersion must be selected");
    assert_eq!(selected.host_uid, "sunshine-online");
    assert!(selected.has_cover);
    assert!(selected.online);
}

#[test]
fn host_order_preserves_copy_index_and_unadded_defaults_to_it() {
    let lib = Library {
        revision: "r1".into(),
        games: vec![
            game(
                "i1",
                1,
                "Zeta",
                Some("steam:1"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "i2",
                2,
                "Alpha",
                Some("steam:2"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "",
                0,
                "Best Fit",
                Some("gog:1"),
                Some(("gog", "GOG")),
                Some(true),
                false,
            ),
            game(
                "",
                0,
                "Alpha Fit",
                Some("gog:2"),
                Some(("gog", "GOG")),
                Some(true),
                false,
            ),
            game(
                "",
                0,
                "Third Fit",
                Some("gog:3"),
                Some(("gog", "GOG")),
                Some(true),
                false,
            ),
        ],
    };
    let extra = vec![
        GameExtra {
            added: true,
            ..Default::default()
        },
        GameExtra {
            added: true,
            ..Default::default()
        },
        GameExtra {
            added: false,
            ..Default::default()
        },
        GameExtra {
            added: false,
            ..Default::default()
        },
        GameExtra {
            added: false,
            ..Default::default()
        },
    ];
    let src = source(1, "pc-a", "A", true, &lib);
    let merged = merge_rich_library(&[RichSource {
        source: src,
        extra: Some(&extra),
    }]);

    // Host order preserves the original Copy.index even though merged entries are alphabetical.
    let by_host: Vec<&str> = filtered(
        &merged,
        &LibraryFilter::All,
        Sort {
            by: HomeSort::HostOrder,
            order: HomeOrder::Ascending,
        },
        Played::default(),
    )
    .into_iter()
    .map(|e| e.title.as_str())
    .collect();
    assert_eq!(by_host, ["Zeta", "Alpha"]);

    let by_host_desc: Vec<&str> = filtered(
        &merged,
        &LibraryFilter::All,
        Sort {
            by: HomeSort::HostOrder,
            order: HomeOrder::Descending,
        },
        Played::default(),
    )
    .into_iter()
    .map(|e| e.title.as_str())
    .collect();
    assert_eq!(by_host_desc, ["Alpha", "Zeta"]);

    // "Not added" defaults to HostOrder ascending under default Title A-Z and under LastPlayed.
    for sort in [
        Sort::default(),
        Sort {
            by: HomeSort::LastPlayed,
            order: HomeOrder::Descending,
        },
    ] {
        let unadded: Vec<&str> =
            filtered(&merged, &LibraryFilter::Unadded, sort, Played::default())
                .into_iter()
                .map(|e| e.title.as_str())
                .collect();
        assert_eq!(unadded, ["Best Fit", "Alpha Fit", "Third Fit"]);
    }

    // HostOrder descending flips "Not added".
    let unadded_desc: Vec<&str> = filtered(
        &merged,
        &LibraryFilter::Unadded,
        Sort {
            by: HomeSort::HostOrder,
            order: HomeOrder::Descending,
        },
        Played::default(),
    )
    .into_iter()
    .map(|e| e.title.as_str())
    .collect();
    assert_eq!(unadded_desc, ["Third Fit", "Alpha Fit", "Best Fit"]);

    // HomeSort wire round-trip and offered_sorts include HostOrder.
    assert_eq!(HomeSort::from_wire("host_order"), HomeSort::HostOrder);
    assert!(offered_sorts(&merged).contains(&HomeSort::HostOrder));
    let chips = library_filters(&merged);
    assert!(
        chips
            .iter()
            .any(|c| c.filter == LibraryFilter::Unadded && c.count == 3)
    );
}

#[test]
fn collections_group_and_filter_case_insensitively_with_unique_row_keys() {
    let lib_a = Library {
        revision: "r1".into(),
        games: vec![
            game(
                "i1",
                1,
                "Alpha",
                Some("steam:1"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "i2",
                2,
                "Beta",
                Some("steam:2"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
        ],
    };
    let lib_b = Library {
        revision: "r2".into(),
        games: vec![
            game(
                "i9",
                9,
                "Alpha",
                Some("steam:1"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
            game(
                "i3",
                3,
                "Gamma",
                Some("steam:3"),
                Some(("steam", "Steam")),
                Some(true),
                false,
            ),
        ],
    };
    let cols_a = BTreeMap::from([
        ("i1".into(), vec!["Co-Op".into(), "VR".into()]),
        ("i2".into(), vec!["vr".into()]),
    ]);
    let cols_b = BTreeMap::from([
        ("i9".into(), vec!["co-op".into()]),
        ("i3".into(), vec!["Co-op".into()]),
    ]);
    let mut s1 = source(1, "pc-a", "A", true, &lib_a);
    s1.collections = Some(&cols_a);
    let mut s2 = source(2, "pc-b", "B", true, &lib_b);
    s2.collections = Some(&cols_b);
    let merged = merge_library(&[s1, s2]);

    // Entry::collections deduplicates case variants across hosts on the same merged game.
    let alpha = merged.iter().find(|e| e.title == "Alpha").unwrap();
    assert_eq!(alpha.collections(), vec!["Co-Op", "VR"]);

    // home_rows groups case variants into one shelf keeping the first-seen display casing.
    let rows = home_rows(
        &merged,
        HomeGroup::Collection,
        Sort::default(),
        Played::default(),
    );
    let row_keys: Vec<String> = rows.iter().map(HomeRow::key).collect();
    let unique_keys: std::collections::BTreeSet<&str> =
        row_keys.iter().map(String::as_str).collect();
    assert_eq!(
        row_keys.len(),
        unique_keys.len(),
        "row keys must be unique: {row_keys:?}"
    );
    assert_eq!(row_keys, ["row:collection:co-op", "row:collection:vr"]);
    assert_eq!(
        rows[0].kind,
        RowKind::Collection {
            name: "Co-Op".into()
        }
    );
    assert_eq!(rows[0].games.len(), 2);
    assert_eq!(rows[1].kind, RowKind::Collection { name: "VR".into() });
    assert_eq!(rows[1].games.len(), 2);

    // Filter chips and LibraryFilter::matches also fold case cleanly.
    let chips = library_filters(&merged);
    let coop_chip = chips
        .iter()
        .find(|c| matches!(&c.filter, LibraryFilter::Collection(n) if n == "Co-Op"))
        .expect("single Co-Op chip");
    assert_eq!(coop_chip.count, 2);
    assert_eq!(
        filtered(
            &merged,
            &LibraryFilter::Collection("co-op".into()),
            Sort::default(),
            Played::default()
        )
        .len(),
        2
    );
}
