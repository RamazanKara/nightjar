//! Game detail page profiles, PC cards, and art rows.

use super::*;

/// A library record alone gives a useful page. Looking at it, even several times, can only read
/// the cache. Only the button asks the store for this specific numeric id.
#[test]
fn game_info_uses_the_pc_first_and_never_asks_steam_until_pressed() {
    use crate::hosts_model::StoreLookup;
    let mut f = home_with_games(2);
    let pc = &mut f.hosts.list[0];
    pc.apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        uuid: "install-1".into(),
        ..game(1001)
    }]));
    let game = &mut Arc::make_mut(pc.native.library.as_mut().unwrap()).games[1];
    game.playtime_minutes = Some(120);
    game.last_played = Some(home::unix_now());
    game.collections = vec!["Family favourites".into()];
    f.hosts.store_lookup = StoreLookup::Ready;
    f.l.go(Screen::Game {
        host: pc.id,
        app: 1001,
    });
    let commands = f.settle();
    assert!(commands.iter().any(|c| matches!(
        c,
        Command::StoreFacts {
            id: 1,
            fetch: false
        }
    )));
    assert!(!commands.iter().any(|c| matches!(
        c,
        Command::StoreFacts { fetch: true, .. } | Command::WantFacts(_)
    )));
    for words in [
        "Played today",
        "Family favourites",
        "Get game info from Steam",
        "This sends the game’s ID to Steam.",
    ] {
        assert!(shows(&f, words), "{words} in {:?}", f.drawn);
    }
    assert!(
        f.drawn.iter().any(|s| s.contains("2 h played")),
        "{:?}",
        f.drawn
    );
    let key = facts_key(&f, "Game 01");
    Arc::make_mut(&mut f.hosts.facts_asked).insert(key.clone());
    f.settle();
    assert!(matches!(
        click_text(&mut f, "Get game info from Steam").as_slice(),
        [Command::StoreFacts { id: 1, fetch: true }]
    ));
    f.hosts.store_lookup = StoreLookup::Failed(1);
    let failed = f.settle();
    assert!(
        failed
            .iter()
            .all(|c| !matches!(c, Command::StoreFacts { .. }))
    );
    assert!(shows(&f, "Steam couldn’t load this game’s info."));
    // A configured but unavailable account must not take away the one-press fallback.
    struct Account;
    impl crate::hosts::FactsSource for Account {
        fn offers_facts(&self) -> bool {
            true
        }
        fn cached(&self, _: &str) -> Option<nightjar_policy::game_info::cache::Facts> {
            None
        }
    }
    f.hosts.set_facts_source(Some(Arc::new(Account)));
    f.hosts.store_lookup = StoreLookup::Ready;
    f.settle();
    assert!(shows(&f, "Get game info from Steam"));
    f.hosts.put_facts(&key, game_facts(&["Racing"], &[], 0));
    assert!(
        !f.settle()
            .iter()
            .any(|c| matches!(c, Command::StoreFacts { .. }))
    );
    assert!(matches!(
        click_text(&mut f, "Get game info from Steam").as_slice(),
        [Command::StoreFacts { id: 1, fetch: true }]
    ));
    let mut facts = game_facts(&["Racing"], &[], 0);
    facts.steam_id = Some(1);
    facts.summary = Some("Into the trees.".into());
    f.hosts.put_facts(&key, facts);
    f.settle();
    assert!(shows(&f, "Into the trees.") && !shows(&f, "IGDB.com"));
    assert!(!shows(&f, "Get game info from Steam"));
    // Steam's info is no dead end: with an account IGDB can be asked again.
    assert!(matches!(
        click_text(&mut f, "Get game info from IGDB").as_slice(),
        [Command::IgdbFacts(game)] if game.steam == Some(1)
    ));
    Arc::make_mut(&mut f.hosts.facts)
        .get_mut(&key)
        .unwrap()
        .filled = true;
    f.settle();
    assert!(shows(&f, "Steam · IGDB.com"));
}

/// A wrong key left a game that is not on Steam without a word and without a way to ask again.
#[test]
fn a_game_igdb_gave_nothing_for_can_be_asked_again_and_says_why_it_failed() {
    use crate::hosts_model::IgdbLookup;
    struct Account;
    impl crate::hosts::FactsSource for Account {
        fn offers_facts(&self) -> bool {
            true
        }
        fn cached(&self, _: &str) -> Option<nightjar_policy::game_info::cache::Facts> {
            None
        }
    }
    let mut f = game_page_with_profiles(&[]);
    let Screen::Game { app, .. } = f.l.screen else {
        panic!("no game page")
    };
    let game = f.hosts.list[0]
        .native
        .library
        .as_ref()
        .unwrap()
        .games
        .iter()
        .find(|g| g.app_id == app)
        .unwrap();
    let key = nightjar_policy::game_info::names::key(&game.title, None);
    f.settle();
    assert!(!shows(&f, "Get game info from IGDB"), "without an account");
    f.hosts.set_facts_source(Some(Arc::new(Account)));
    f.settle();
    assert!(!shows(&f, "Get game info from IGDB"), "still looking");
    Arc::make_mut(&mut f.hosts.facts_asked).insert(key.clone());
    Arc::make_mut(&mut f.hosts.igdb_missing).insert(key.clone());
    f.settle();
    assert!(matches!(
        click_text(&mut f, "Get game info from IGDB").as_slice(),
        [Command::IgdbFacts(game)] if game.steam.is_none()
    ));
    for (refused, words) in [
        (true, "IGDB did not accept your client ID or secret."),
        (false, "IGDB couldn’t load this game’s info."),
    ] {
        f.hosts.igdb_lookup = IgdbLookup::Failed {
            key: key.clone(),
            refused,
        };
        f.settle();
        assert!(shows(&f, words) && shows(&f, "Try again"));
    }
}

#[test]
fn a_game_without_a_known_store_id_never_offers_a_title_search() {
    let mut f = game_page_with_profiles(&[]);
    f.hosts.store_lookup = crate::hosts_model::StoreLookup::Ready;
    let commands = f.settle();
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::StoreFacts { .. }))
    );
    assert!(!shows(&f, "Get game info from Steam"));
}

/// A PC's one action says what the screen and the line say, and does it.
#[test]
fn a_pc_offers_the_one_action_its_state_calls_for() {
    let action_of = |f: &Frames| f.l.pc_action(&f.hosts.list[0]);
    let line_of = |f: &Frames| crate::ui::pcs::pc_line_of(&f.hosts.list[0]);
    use crate::ui::pcs::{PcAction, PcLine};
    let click_action = |f: &mut Frames| {
        let at = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .expect("the action has focus")
            .rect
            .center();
        f.click_at(at, egui::PointerButton::Primary)
    };
    // Up and paired, idle: Open, a green "Online", and no made-up latency.
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![game(7)],
    );
    assert_eq!(action_of(&f), PcAction::Open);
    assert_eq!(line_of(&f), PcLine::Online);
    assert!(
        shows(&f, "Open") && shows(&f, "Online") && !f.drawn.iter().any(|t| t.ends_with(" ms")),
        "{:?}",
        f.drawn
    );
    let id = f.hosts.list[0].id;
    assert!(
        click_action(&mut f)
            .iter()
            .any(|c| matches!(c, Command::OpenApps(h) if *h == id))
    );

    // Running a game of its known list: Resume starts it again, the line names the game.
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 7)),
        vec![game(7)],
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(7)]));
    f.settle();
    assert_eq!(action_of(&f), PcAction::Resume(7));
    assert!(matches!(line_of(&f), PcLine::Running(_)));
    assert!(shows(&f, "Resume"), "{:?}", f.drawn);
    let commands = click_action(&mut f);
    assert!(commands.iter().any(|c| matches!(
        c,
        Command::Launch {
            app: 7,
            resume: true,
            ..
        }
    )));

    // Running but the list is not known: it asks for it, and offers what still works.
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 7)),
        Vec::new(),
    );
    f.hosts.list[0].apps = Apps::NotLoaded;
    let commands = f.settle();
    assert_eq!(action_of(&f), PcAction::Open);
    assert!(commands.iter().any(|c| matches!(c, Command::LoadApps(_))));

    // Asleep with a saved address: Wake up, as its options say. Without one: Try again, which checks again.
    let mut f = Frames::new(
        HostRecord {
            mac: Some("00:1a:2b:3c:4d:5e".into()),
            ..record("Den", true, true)
        },
        Reach::Offline,
    );
    assert_eq!(
        (action_of(&f), line_of(&f)),
        (PcAction::Wake, PcLine::Offline)
    );
    assert!(
        shows(&f, "Wake up") && shows(&f, "Offline"),
        "{:?}",
        f.drawn
    );
    assert!(
        click_action(&mut f)
            .iter()
            .any(|c| matches!(c, Command::Wake(_)))
    );
    f.l.profiles.entries = vec![crate::config::Profile::new(
        1,
        "Quiet",
        serde_json::from_str(r#"{"wake_on_lan":false}"#).unwrap(),
    )];
    f.l.profiles.active = Some(1);
    f.settle();
    assert_eq!(action_of(&f), PcAction::TryAgain);
    assert!(shows(&f, "Try again") && !shows(&f, "Wake up"));
    assert!(matches!(
        click_action(&mut f).as_slice(),
        [Command::Refresh(_)]
    ));
    f.hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"wake_on_lan":true}"#).unwrap());
    f.settle();
    assert_eq!(action_of(&f), PcAction::Wake);
    assert!(matches!(
        click_action(&mut f).as_slice(),
        [Command::Wake(_)]
    ));
    let mut f = Frames::new(
        HostRecord {
            mac: None,
            ..record("Den", true, true)
        },
        Reach::Offline,
    );
    assert_eq!(action_of(&f), PcAction::TryAgain);
    assert!(
        click_action(&mut f)
            .iter()
            .any(|c| matches!(c, Command::Refresh(_)))
    );

    // Up and not paired: Pair, and the lock says why. Alone it is the first run's card, which says
    // where the PC is too.
    let mut f = Frames::new(record("Den", false, false), Reach::Online);
    assert_eq!(
        (action_of(&f), line_of(&f)),
        (PcAction::Pair, PcLine::NotPaired)
    );
    assert!(shows(&f, "Not paired \u{b7} 192.0.2.7"), "{:?}", f.drawn);
    assert!(
        click_action(&mut f)
            .iter()
            .any(|c| matches!(c, Command::Pair(_)))
    );
}

/// The menu gives the next step, the details carry the diagnostic, and a new check hides it.
#[test]
fn an_offline_pc_says_why_and_try_again_shows_checking() {
    let refused = "The PC refused the connection. Is its streaming app running?";
    let mut f = Frames::new(
        HostRecord {
            mac: None,
            ..record("Den", true, true)
        },
        Reach::Offline,
    );
    f.hosts.list[0].error = Some(refused.into());
    f.settle();
    assert!(shows(&f, "Offline"), "{:?}", f.drawn);
    f.press(Key::F2);
    assert!(f.options_open());
    assert!(shows(
        &f,
        "Check that the PC is awake, connected and running its streaming app."
    ));
    assert!(!shows(&f, refused));
    f.select_pc_option(HostOption::Details);
    assert!(shows(&f, refused));
    f.press(Key::Escape);
    f.hosts.list[0].checking = true;
    f.settle();
    assert!(
        shows(&f, "Checking…") && !shows(&f, "Offline"),
        "{:?}",
        f.drawn
    );
    assert!(
        crate::ui::pcs::offline_guidance(&f.hosts.list[0]).is_none(),
        "no old reason while it checks"
    );
}

/// The sheet of PCs ends in the way to one more.
#[test]
fn the_sheet_of_pcs_adds_one_more() {
    let (mut f, _) = three_pcs();
    f.click_at(capsule_at(&f, "Den"), egui::PointerButton::Primary);
    let add = f
        .placed
        .iter()
        .rfind(|(t, ..)| t == "Add PC")
        .map(|p| p.1)
        .expect("its last row");
    let commands = f.click_at(add.center(), egui::PointerButton::Primary);
    assert!(
        !commands.iter().any(|c| matches!(
            c,
            Command::OpenApps(_) | Command::Launch { .. } | Command::Pair(_) | Command::Refresh(_)
        )),
        "no PC is opened for it"
    );
    assert!(matches!(f.l.dialog, Dialog::AddHost { .. }));
}

/// The rest of the card still does what selecting a PC always did.
#[test]
fn selecting_a_pcs_card_opens_it_and_a_right_click_offers_its_menu() {
    let mut f = Frames::new(record("Den", true, true), Reach::Online);
    let card = pc_card_rect(&f);
    let commands = f.click_at(
        card.right_top() + vec2(-20.0, 20.0),
        egui::PointerButton::Primary,
    );
    assert!(commands.iter().any(|c| matches!(c, Command::OpenApps(_))));
    let mut f = Frames::new(record("Den", true, true), Reach::Online);
    let card = pc_card_rect(&f);
    f.click_at(
        card.right_top() + vec2(-20.0, 20.0),
        egui::PointerButton::Secondary,
    );
    assert!(f.options_open(), "its menu");
}

/// Tab meets each card's action, then its More. The card itself takes no focus.
#[test]
fn paired_card_exposes_settings_between_the_action_and_more() {
    let mut f = Frames::new(record("Den", true, true), Reach::Online);
    let (action, more) = f.card_and_dots();
    let card = pc_card_rect(&f);
    assert!(
        card.contains_rect(action) && card.contains_rect(more),
        "{action:?} {more:?} in {card:?}"
    );
    assert!(
        (action.left() - card.left() - 20.0).abs() < 0.5
            && (card.right() - more.right() - 6.0).abs() < 0.5,
        "{action:?} {more:?} in {card:?}"
    );
    assert_eq!((more.width(), more.height()), (48.0, 48.0));
    f.press(Key::Tab);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .unwrap();
    let id = f.hosts.list[0].id;
    assert!(focused.rect.left() > action.right() && focused.rect.right() < more.left());
    assert_eq!(focused.rect.size(), vec2(48.0, 48.0));
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd, Command::HostSettings(pc) if *pc == id))
    );
    assert!(
        !commands
            .iter()
            .any(|cmd| matches!(cmd, Command::Launch { .. }))
    );
    f.press(Key::Tab);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .unwrap();
    assert_eq!(focused.rect, more, "More comes after settings");
}

/// The ring of a focused action ends before the card beside it, so no neighbour cuts it.
#[test]
fn a_focused_actions_ring_keeps_clear_of_the_next_card() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.go(Screen::Hosts);
    let mut second = record("Attic", true, true);
    second.address = "192.0.2.77".into();
    second.unique_id = "attic".into();
    let hosts = Hosts::without_discovery(vec![record("Den", true, true), second], Arc::new(|| {}));
    let mut f = Frames::over(ctx, l, hosts);
    f.settle();
    let den = f.hosts.list[0].id;
    let next = Id::unique(("pc-card", f.hosts.list[1].id));
    let next = f.ctx.read_response(next).expect("the next card").rect;
    for control in ["action", "options"] {
        let id = Id::unique(("pc-action", den));
        let id = if control == "action" {
            id
        } else {
            id.with(control)
        };
        f.ctx.memory_mut(|m| m.request_focus(id));
        f.settle();
        let rings = meshes_holding(&f.shapes, shade::FOCUS_RING_COLOR.get());
        assert!(!rings.is_empty(), "{control} has a ring");
        assert!(
            rings.iter().all(|ring| !ring.intersects(next)),
            "{control}: {rings:?} beside {next:?}"
        );
    }
}

/// Add PC stands in the PCs page's head, under the bar, and Ctrl+K opens the search from there too.
#[test]
fn ctrl_k_searches_from_pcs_and_add_pc_opens_its_dialog() {
    let mut f = Frames::new(record("Den", true, true), Reach::Online);
    let add = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Add PC")
        .map(|p| p.1)
        .expect("Add PC");
    let bar = frame::page_top(&f.ctx);
    assert!(
        add.top() >= bar && add.bottom() < pc_card_rect(&f).top(),
        "between the bar and the cards: {add:?}"
    );
    f.click_at(add.center(), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::AddHost { .. }));
    f.press(Key::Escape);
    f.frame(vec![egui::Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    f.settle();
    assert_eq!(f.l.screen, Screen::AllGames);
    assert!(f.l.search_open);
}

/// A PC's page asked for every cover of its list each pass, on screen or not and without a
/// version, while Home and All games asked for the same covers at the library's: each page had the
/// other's cover fetched again.
#[test]
fn a_pcs_page_asks_for_the_covers_on_screen_at_the_version_every_page_asks_with() {
    use rubylight_native_api::library::{Artwork, Game, Library};
    let apps: Vec<_> = (1..=150)
        .map(|id| nightjar_policy::http::App {
            name: format!("App {id}"),
            art_version: id.to_string(),
            ..game(id)
        })
        .collect();
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        apps,
    );
    f.size = vec2(1280.0, 800.0);
    let id = f.hosts.list[0].id;
    let games = (1..=3u32)
        .map(|n| Game {
            install_id: format!("install-{n}"),
            app_id: n,
            title: format!("App {n}"),
            game_id: Some(format!("steam:{n}")),
            store: None,
            installed: Some(true),
            running: false,
            artwork: Artwork {
                cover: Some(format!("/cover/{n}")),
                hero: None,
                version: format!("cover-{n}"),
            },
            last_played: None,
            playtime_minutes: None,
            collections: Vec::new(),
            update: None,
        })
        .collect();
    f.hosts.list[0].native.library = Some(Arc::new(Library {
        revision: "r1".into(),
        games,
    }));
    let covers = |commands: Vec<Command>| -> std::collections::BTreeMap<i32, String> {
        let asked = commands.into_iter().filter_map(|c| match c {
            Command::RequestArt { host, app, version } if host == id => Some((app, version)),
            _ => None,
        });
        asked.collect()
    };
    let asked = |f: &mut Frames, screen: Screen| {
        f.l.go(screen);
        f.settle();
        covers(f.frame(Vec::new()))
    };

    let mut page = asked(&mut f, Screen::Apps(id));
    assert_eq!(
        page[&1], "cover-1",
        "the library's version of a game it lists"
    );
    assert_eq!(page[&4], "4", "the app list's of an app it leaves out");
    assert!(
        page.len() < 100 && !page.contains_key(&150),
        "only the covers on screen: {:?}",
        page.keys()
    );
    // The page names the running game in its head and shows no cover for it there, so one far down the
    // list is still nobody's to ask for. Its PC's card on the PCs page shows it.
    f.hosts.list[0].info = Some(answer(true, 150));
    page.extend(covers(f.frame(Vec::new())));
    assert!(!page.contains_key(&150), "{:?}", page.keys());
    let on_card = asked(&mut f, Screen::Hosts);
    assert_eq!(on_card.get(&150).map(String::as_str), Some("150"));
    page.extend(on_card);

    let elsewhere = [
        asked(&mut f, Screen::AllGames),
        asked(&mut f, Screen::Home),
        asked(&mut f, Screen::Hosts),
    ];
    assert!(
        elsewhere[0].contains_key(&1) && elsewhere[2].contains_key(&150),
        "{elsewhere:?}"
    );
    for (app, version) in elsewhere.iter().flatten() {
        assert_eq!(page.get(app), Some(version), "app {app}");
    }

    // The covers the PC's page loaded are asked for again by no page.
    let pc = &mut f.hosts.list[0];
    for (app, version) in &page {
        assert_eq!(pc.begin_art(*app, version).as_ref(), Some(version));
    }
    for screen in [
        Screen::Apps(id),
        Screen::AllGames,
        Screen::Home,
        Screen::Hosts,
    ] {
        let again = asked(&mut f, screen);
        assert!(again.keys().all(|app| !page.contains_key(app)), "{again:?}");
    }
}

/// Nothing of Back is clipped to its own square: that once showed as a dark box around the disc.
#[test]
fn backs_shadow_and_halo_leave_its_square() {
    let mut f = store_mix();
    f.l.go(Screen::AllGames);
    f.settle();
    let back = f.ctx.read_response(Id::unique("back")).expect("Back").rect;
    assert!(
        f.shapes.iter().all(|s| s.clip_rect != back),
        "clipped to {back:?}"
    );
}

#[test]
fn an_app_grid_fills_its_rows_and_names_its_covers() {
    let mut f = app_grid(15, 0);
    let id = f.hosts.list[0].id;
    for app in 2..=15 {
        let art = demo_art(&f.ctx, app as usize);
        Arc::make_mut(&mut f.hosts.get_mut(id).unwrap().art).insert(app, art);
    }
    Arc::make_mut(&mut f.hosts.get_mut(id).unwrap().art).insert(1, Art::Missing);
    f.settle();
    let (margin, right) = frame::margins(&f.ctx);
    let room = f.size.x - margin - right;
    let least = f.l.grid_cover(&f.ctx);
    let grid = crate::ui::covers::CoverGrid::of(frame::Form::Desktop, room, least);
    assert_eq!(grid.columns, 7);
    // Every cover has its name under it, one with art as much as one without.
    for name in ["App 1", "App 2"] {
        assert!(shows(&f, name), "{name}: {:?}", f.drawn);
    }
    let first = focused_rect(&f);
    let words = crate::ui::covers::Caption::name(grid.width).height();
    let height = cover_height(grid.width) + words;
    assert_eq!(
        first.size(),
        vec2(grid.width, height),
        "the art and its name"
    );
    assert_eq!(first.left(), margin, "at the margin");
    f.press(Key::ArrowRight);
    let second = focused_rect(&f);
    // egui puts a rectangle on its own grid of 1/32 points.
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;
    assert!(
        near(second.left() - first.right(), grid.gap),
        "the columns' gap: {first:?} {second:?}"
    );
    assert_eq!(second.top(), first.top());
    for _ in 0..5 {
        f.press(Key::ArrowRight);
    }
    let last = focused_rect(&f);
    assert!(
        last.top() == first.top()
            && near(last.left(), first.left() + 6.0 * (grid.width + grid.gap)),
        "seven to a row: {first:?} {last:?}"
    );
    assert!(
        f.size.x - right - last.right() < grid.columns as f32,
        "the row runs from margin to margin: {last:?}"
    );
    f.press(Key::ArrowDown);
    for _ in 0..6 {
        f.press(Key::ArrowLeft);
    }
    let below = focused_rect(&f);
    assert_eq!(below.left(), first.left(), "the next row starts under it");
    assert!(
        near(below.top() - first.bottom(), grid.row_gap),
        "the rows' gap: {first:?} {below:?}"
    );
}

#[test]
fn a_cover_without_its_art_yet_holds_its_name() {
    let f = app_grid(3, 0);
    assert!(!f.hosts.list[0].art.contains_key(&2));
    assert!(
        shows(&f, "App 2"),
        "the placeholder names it: {:?}",
        f.drawn
    );
}

#[test]
fn a_running_app_offers_resume_and_quit_game_beside_its_name() {
    let mut f = app_grid(5, 3);
    let name = "App 3";
    assert_eq!(
        f.drawn.iter().filter(|t| **t == name).count(),
        2,
        "beside the buttons and under its cover: {:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Resume") && shows(&f, "Quit game"),
        "{:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "PC settings"),
        "PC settings stay in the PC's menu: {:?}",
        f.drawn
    );
    let at = |f: &Frames, word: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == word)
            .map(|p| p.1)
            .unwrap()
    };
    let (resume, quit) = (at(&f, "Resume"), at(&f, "Quit game"));
    assert!(resume.right() < quit.left(), "{resume:?} {quit:?}");
    let id = f.hosts.list[0].id;
    let tool = |key| f.ctx.read_response(Id::unique((key, id))).unwrap().rect;
    let (refresh, view) = (tool("apps-refresh"), tool("apps-view"));
    assert!(quit.right() < refresh.left() && refresh.right() < view.left());
    assert!((quit.center().y - refresh.center().y).abs() < 2.0 && 1280.0 - view.right() < 60.0);
    // The row does not grow for them: what runs does not move the grid.
    let top = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .expect("the running cover has focus")
        .rect
        .top();
    let idle = app_grid(5, 0);
    let idle_top = idle
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| idle.ctx.read_response(i))
        .unwrap()
        .rect
        .top();
    assert_eq!(top, idle_top);
    // Resume starts it again; Quit game asks first.
    let commands = f.click_at(resume.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(
        c,
        Command::Launch {
            app: 3,
            resume: true,
            ..
        }
    )));
    let quit = at(&f, "Quit game");
    f.click_at(quit.center(), egui::PointerButton::Primary);
    assert!(matches!(
        f.l.dialog,
        Dialog::ConfirmQuit { start: None, .. }
    ));
}

#[test]
fn a_narrow_window_puts_the_running_game_under_the_title() {
    let mut f = app_grid(5, 3);
    for (width, beside) in [(1280.0, true), (560.0, false)] {
        f.size = vec2(width, 700.0);
        f.settle();
        f.settle();
        let cover = focused_rect(&f);
        let head = |words: &str| {
            visible(&f)
                .into_iter()
                .filter(|(_, r)| r.top() >= frame::page_top(&f.ctx) && r.bottom() < cover.top())
                .find(|(t, _)| t == words)
                .unwrap_or_else(|| panic!("{words} at {width}: {:?}", visible(&f)))
                .1
        };
        let (title, name, resume) = (head("Den"), head("App 3"), head("Resume"));
        head("Quit game");
        assert_eq!(name.top() < title.bottom(), beside, "{name:?} {title:?}");
        assert_eq!(
            resume.top() < title.bottom(),
            beside,
            "{resume:?} {title:?}"
        );
    }
}

#[test]
fn a_running_app_the_list_does_not_know_can_be_resumed_too() {
    let mut f = app_grid(5, 99);
    f.settle();
    assert!(
        shows(&f, "Resume") && shows(&f, "Quit game") && shows(&f, "The running app"),
        "{:?}",
        f.drawn
    );
    let resume = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Resume")
        .map(|p| p.1)
        .expect("Resume");
    let commands = f.click_at(resume.center(), egui::PointerButton::Primary);
    assert!(
        commands.iter().any(|c| matches!(
            c,
            Command::Launch {
                app: 99,
                resume: true,
                ..
            }
        )),
        "the game itself, not a control tile"
    );
}

#[test]
fn the_pc_capsule_speaks_of_the_pc_whose_page_it_is() {
    let mut other = record("Attic", true, true);
    other.address = "192.0.2.77".into();
    other.unique_id = "attic".into();
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.go(Screen::Hosts);
    let mut hosts =
        Hosts::without_discovery(vec![record("Den", true, true), other], Arc::new(|| {}));
    for host in &mut hosts.list {
        host.reach = Reach::Online;
        host.apps = Apps::Loaded(Arc::new(vec![game(1)]));
    }
    let attic = hosts.list[1].id;
    let mut f = Frames::over(ctx, l, hosts);
    f.l.go(Screen::Apps(attic));
    f.settle();
    let in_bar =
        |f: &Frames, word: &str| f.placed.iter().any(|(t, r, _)| t == word && r.top() < 68.0);
    assert!(in_bar(&f, "Attic") && !in_bar(&f, "Den"), "{:?}", f.placed);
}

#[test]
fn the_capsule_opens_the_pcs_with_two_or_more() {
    let (mut f, [den, ..]) = three_pcs();
    f.click_at(capsule_at(&f, "Den"), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::PcSheet { current } if current == den));
    for word in [
        "Den",
        "Online",
        "Attic",
        "Not paired",
        "Cellar",
        "Offline",
        "Add PC",
    ] {
        assert!(shows(&f, word), "{word}: {:?}", f.drawn);
    }
    assert_eq!(
        focused_row(&f),
        None,
        "opened by the pointer, no row wears the ring"
    );
    f.press(Key::ArrowDown);
    assert_eq!(
        focused_row(&f).as_deref(),
        Some("Den"),
        "the first key starts on the first row"
    );
}

#[test]
fn the_capsule_of_the_only_pc_opens_its_options() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        Vec::new(),
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(1)]));
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    f.settle();
    f.click_at(capsule_at(&f, "Den"), egui::PointerButton::Primary);
    assert!(f.options_open());
}

#[test]
fn the_capsules_options_stay_on_their_keys_and_the_right_button() {
    let (mut f, [den, ..]) = three_pcs();
    focus_capsule(&mut f);
    for key in [Key::F, Key::F2] {
        f.press(key);
        assert!(
            matches!(f.l.dialog, Dialog::HostOptions { host } if host == den),
            "{key:?}"
        );
        f.press(Key::Escape);
        assert!(f.no_dialog());
        f.settle();
    }
    f.click_at(capsule_at(&f, "Den"), egui::PointerButton::Secondary);
    assert!(matches!(f.l.dialog, Dialog::HostOptions { host } if host == den));
}

#[test]
fn keys_walk_the_pcs_from_the_first_row_and_back_to_the_capsule() {
    let (mut f, [den, ..]) = three_pcs();
    f.ctx.enable_accesskit();
    focus_capsule(&mut f);
    f.press(Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::PcSheet { current } if current == den));
    assert_eq!(
        focused_row(&f).as_deref(),
        Some("Den"),
        "by keys the ring starts on the first row"
    );
    f.press(Key::ArrowDown);
    assert_eq!(focused_row(&f).as_deref(), Some("Attic"));
    let tree = f.access.as_ref().expect("AccessKit is on");
    // The capsule above says the same of the PC ("Den, Online"); the sheet's row is the one with a mark.
    let marked = |label: &str| {
        let rows: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(label))
            .collect();
        assert!(!rows.is_empty(), "{label}");
        rows.iter().find_map(|(_, n)| n.toggled())
    };
    assert_eq!(
        marked("Den, Online"),
        Some(egui::accesskit::Toggled::True),
        "the mark is read out too"
    );
    assert_eq!(
        marked("Attic, Not paired"),
        Some(egui::accesskit::Toggled::False)
    );
    f.press(Key::Escape);
    f.settle();
    assert!(f.no_dialog());
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("top-pc")),
        "the focus goes back to the capsule"
    );
}

/// A focused row's ring was cut thin at the list's top and its glow ended in a line across the panel.
#[test]
fn a_menu_rows_focus_ring_ends_before_the_list_cuts_it() {
    let (mut f, _) = three_pcs();
    for key in [Key::Enter, Key::F2] {
        focus_capsule(&mut f);
        f.press(key);
        f.settle();
        assert!(!f.no_dialog(), "{key:?} opens a list");
        let row = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .expect("the first row has the focus")
            .rect;
        let (ring, clip) = meshes_drawn(&f)
            .iter()
            .find(|(mesh, _)| {
                mesh.vertices
                    .iter()
                    .any(|v| v.color == shade::FOCUS_RING_COLOR.get())
                    && mesh.calc_bounds().contains_rect(row)
            })
            .map(|(mesh, clip)| (mesh.calc_bounds(), *clip))
            .expect("the focused row has a crisp ring");
        assert!(
            ring.contains_rect(row) && row.expand(1.0).contains_rect(ring),
            "{ring:?} stands at the edge of {row:?}: rows touch"
        );
        assert!(
            clip.expand(0.6).contains_rect(ring),
            "{ring:?} is cut by {clip:?}"
        );
        f.press(Key::Escape);
        f.settle();
    }
}

/// Selecting a paired PC in the switcher opens its page, even when it could wake up.
#[test]
fn picking_a_pc_opens_its_library_or_pairs_without_waking_or_launching() {
    for (name, want) in [("Den", 0), ("Attic", 1), ("Cellar", 2)] {
        let (mut f, ids) = three_pcs();
        f.click_at(capsule_at(&f, "Den"), egui::PointerButton::Primary);
        // The sheet draws last: the page behind it may name the PC too.
        let row = f
            .placed
            .iter()
            .rev()
            .find(|(t, ..)| t == name)
            .expect("its row")
            .1
            .center();
        let commands = f.click_at(row, egui::PointerButton::Primary);
        assert!(f.no_dialog(), "{name}: the sheet closes");
        let id = ids[want];
        let did = commands.iter().any(|c| match want {
            1 => matches!(c, Command::Pair(h) if *h == id),
            _ => matches!(c, Command::OpenApps(h) if *h == id),
        });
        assert!(did, "{name} did something else");
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, Command::Wake(_) | Command::Launch { .. }))
        );
    }
}

/// An empty list offers instructions and a stable Refresh. No Desktop tile is invented.
#[test]
fn a_pc_with_no_apps_shows_help_and_refresh() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        Vec::new(),
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    f.settle();
    assert!(
        shows(&f, "No apps shared yet") && shows(&f, "Refresh"),
        "{:?}",
        f.drawn
    );
    assert!(!shows(&f, "Desktop"), "no tile to fail: {:?}", f.drawn);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .expect("Refresh has focus")
        .rect;
    let at = |f: &Frames, text: &str| f.placed.iter().find(|(t, ..)| t == text).unwrap().1;
    assert!(focused.contains(at(&f, "Refresh").center()), "{focused:?}");
    assert!(at(&f, "No apps shared yet").bottom() < focused.top());
    let commands = f.frame(tap_key(Key::Enter).to_vec());
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Refresh(host) if *host == id))
    );
    assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
    // While the answer is on its way the page holds still: no covers' places for a list that had none.
    let line = at(&f, "No apps shared yet");
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    assert_eq!(at(&f, "No apps shared yet"), line);
    assert!(!shows(&f, "Loading the library\u{2026}"), "{:?}", f.drawn);
    // A list with a game in it lands as any.
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(7)]));
    f.settle();
    assert!(
        !shows(&f, "No apps shared yet") && shows(&f, "Game"),
        "{:?}",
        f.drawn
    );
    assert_eq!(f.drawn.iter().filter(|t| **t == "Refresh").count(), 1);
    assert!(
        f.ctx
            .read_response(Id::unique(("apps-refresh", id)))
            .unwrap()
            .rect
            .contains(at(&f, "Refresh").center())
    );
    // Failed, it says so out loud with the way to try again.
    f.hosts.list[0].apps = Apps::Failed("The PC did not answer".into());
    f.settle();
    assert!(
        shows(&f, "Library unavailable")
            && shows(&f, "The PC did not answer")
            && shows(&f, "Try again"),
        "{:?}",
        f.drawn
    );
}

/// A PC that lists a Desktop entry has an ordinary tile for it, which starts it.
#[test]
fn a_desktop_entry_the_pc_lists_is_a_normal_tile() {
    let desktop = nightjar_policy::http::App {
        name: "Desktop".into(),
        ..game(3)
    };
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![desktop],
    );
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    f.settle();
    assert!(
        shows(&f, "Desktop") && !shows(&f, "No apps shared yet"),
        "{:?}",
        f.drawn
    );
    assert_eq!(f.drawn.iter().filter(|t| **t == "Refresh").count(), 1);
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Launch { host, app: 3, resume: false } if *host == id))
    );
}

/// A cover's ⋮ takes the bottom right, clear of a logotype at the top or the bottom left and of the dot of
/// a running game at the bottom left.
#[test]
fn a_covers_dots_sit_clear_of_its_logotype_and_its_running_dot() {
    let cover = Rect::from_min_size(pos2(100.0, 100.0), vec2(160.0, 240.0));
    let dots = crate::ui::covers::dots_rect(cover);
    assert!(cover.contains_rect(dots), "{dots:?}");
    assert!(
        dots.top() > cover.center().y && dots.left() > cover.center().x,
        "{dots:?}"
    );
    assert!(
        cover.right() - dots.right() < 12.0,
        "in the corner: {dots:?}"
    );
    let mut shapes = Vec::new();
    crate::ui::covers::running_dot(&mut shapes, cover, true);
    let status = shapes
        .iter()
        .map(egui::Shape::visual_bounding_rect)
        .reduce(Rect::union)
        .expect("the dot");
    assert!(
        cover.contains_rect(status) && status.right() < dots.left() - 10.0,
        "away from the running dot: {status:?}"
    );
}

/// Pointing at a cover shows its ⋮ in that corner, and pressing it opens the menu, on Home's shelves too.
#[test]
fn a_covers_dots_open_its_menu_on_homes_shelves() {
    let mut f = home_with_games(9);
    let host = f.hosts.list[0].record.unique_id.clone();
    f.l.favourites = vec![crate::config::Favourite {
        host,
        install_id: "install-3".into(),
        app_id: 1003,
        title: "Game 03".into(),
    }];
    f.settle();
    // Tab reaches the favourite's cover, first of the page's "Game 03"s; its rect holds its caption.
    // (Try again has the focus, Play being off; egui's arrows go by distance and pass a lone cover far left.)
    let mut cover = None;
    for _ in 0..12 {
        f.press(Key::Tab);
        f.settle();
        let rect = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|i| f.ctx.read_response(i))
            .map(|r| r.rect);
        cover = rect.filter(|r| {
            f.placed
                .iter()
                .any(|(t, tr, _)| t == "Game 03" && r.contains(tr.center()))
        });
        if cover.is_some() {
            break;
        }
    }
    let cover = cover.expect("Tab reaches the favourite");
    let foot = cover.top() + cover_height(cover.width());
    let at = pos2(cover.right() - 8.0 - 15.0, foot - 8.0 - 15.0);
    f.frame(vec![egui::Event::PointerMoved(at)]);
    f.settle();
    f.click_at(at, egui::PointerButton::Primary);
    assert!(
        matches!(f.l.dialog, Dialog::GameMenu { .. }),
        "the menu, not the game's page: {:?}, cover {cover:?}",
        f.l.screen
    );
}

#[test]
fn the_list_lands_where_its_places_were_held() {
    let mut f = app_grid(9, 0);
    let id = f.hosts.list[0].id;
    let landed = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .unwrap()
        .rect;
    // The slot holds the name too: its place is the cover's alone.
    let art = super::covers::cover_height(landed.width());
    let landed = landed.with_max_y(landed.top() + art);
    f.hosts.get_mut(id).unwrap().apps = Apps::Loading;
    f.settle();
    assert!(shows(&f, "Loading the library\u{2026}"), "{:?}", f.drawn);
    let held = meshes_holding(&f.shapes, design_tokens::COVER_PLACEHOLDER);
    assert!(
        held.iter()
            .any(|r| (r.center() - landed.center()).length() < 0.5
                && (r.width() - landed.width()).abs() <= 1.0),
        "{landed:?} among {held:?}"
    );
    assert!(held.len() >= 14, "two rows of seven: {held:?}");
}

/// While words narrow the games each platform option in the inverted popover counts what it would
/// show, and empty platforms drop out while All platforms and the chosen platform stay.
#[test]
fn chip_counts_follow_the_search_and_empty_chips_go() {
    let mut f = store_mix();
    f.l.go(Screen::AllGames);
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    let chips = |f: &Frames| -> Vec<String> {
        f.drawn
            .iter()
            .filter(|t| ["All platforms", "Steam", "Epic Games"].contains(&t.as_str()))
            .cloned()
            .collect()
    };
    let present = chips(&f);
    assert!(
        present.contains(&"All platforms".to_owned())
            && present.contains(&"Steam".to_owned())
            && present.contains(&"Epic Games".to_owned()),
        "{present:?}"
    );
    let total = f.hosts.list[0].native.library.as_ref().unwrap().games.len();
    assert!(shows(&f, &total.to_string()), "{:?}", f.drawn);
    f.l.library_query = "fort".into();
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    let narrowed = chips(&f);
    assert!(
        narrowed.contains(&"Epic Games".to_owned()) && !narrowed.contains(&"Steam".to_owned()),
        "Steam holds no Fortnite: {narrowed:?}"
    );
    assert!(
        !shows(&f, &total.to_string()) && f.drawn.iter().any(|t| t == "1"),
        "only Fortnite counts: {:?}",
        f.drawn
    );
    assert!(!shows(&f, "0"), "no option counts nothing: {:?}", f.drawn);
    // The chosen filter stays even when it holds nothing so focus/selection stays coherent.
    f.l.library_filter = console::LibraryFilter::Store("steam".into());
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    assert!(chips(&f).contains(&"Steam".to_owned()), "{:?}", f.drawn);
}

/// Covers on All games keep exact 2:3 height with room for the name alone under them, and a focused
/// cover's ring stays clear of the floating header controls above it.
#[test]
fn all_games_names_its_covers_and_keeps_the_ring_off_the_chips() {
    let mut f = store_mix();
    f.l.go(Screen::AllGames);
    f.settle();
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .expect("the first cover has focus");
    let slot = f.ctx.read_response(focused).expect("the cover").rect;
    assert_eq!(
        slot.height(),
        super::covers::cover_height(slot.width()) + super::covers::Caption { lines: 2 }.height(),
        "a 2:3 cover, its name and, as a game of its row is not installed, a line for that"
    );
    let shown: Rect = f
        .ctx
        .data(|d| d.get_temp(focused.with("shown")))
        .expect("the risen cover");
    let trigger = f
        .ctx
        .read_response(Id::unique("all-games-platform-popover"))
        .expect("the All platforms dropdown trigger")
        .rect;
    let ring = design_tokens::HC_FOCUS_RING_WIDTH + 3.0;
    assert!(
        shown.top() - ring >= trigger.bottom() + 4.0,
        "ring {} vs header {}",
        shown.top() - ring,
        trigger.bottom()
    );
}

/// The light on a placeholder comes in from above it and leaves below it whole.
#[test]
fn the_placeholders_light_runs_from_above_to_below() {
    assert!(super::covers::shimmer_middle(0.0) < -0.3);
    assert!(super::covers::shimmer_middle(1.0) > 1.3);
    assert!(super::covers::shimmer_middle(0.5) > 0.4 && super::covers::shimmer_middle(0.5) < 0.6);
}
