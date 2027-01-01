//! Top-bar destinations, header layout, and Home hero/shelf tests.

use super::*;

/// A PC that cannot play yet offers what would let it, in the place and the colour of Play.
#[test]
fn a_games_page_on_an_asleep_or_unpaired_pc_offers_the_way_back() {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    assert!(shows(&f, "Desk \u{b7} Offline"), "{:?}", f.drawn);
    assert!(!shows(&f, "Play"), "{:?}", f.drawn);
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Refresh(h) | Command::Wake(h) if *h == pc))
    );
}

/// The PC says a game's store has an update to finish: its page says so beside a Play that still
/// works, and Update now asks the store without starting anything.
#[test]
fn a_games_page_says_its_update_waits_and_asks_the_store_for_it() {
    use rubylight_native_api::library::{GameUpdate, UpdateState};
    let mut f = home_with_games(2);
    let set = |f: &mut Frames, state, total, done| {
        Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[0].update =
            Some(GameUpdate {
                state,
                bytes_total: total,
                bytes_done: done,
            });
    };
    let pc = f.hosts.list[0].id;
    set(&mut f, UpdateState::Updating, Some(1000), Some(400));
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(shows(&f, "Updating, 40 % \u{b7} Desk"), "{:?}", f.drawn);
    assert!(!shows(&f, "Update now"), "it runs already: {:?}", f.drawn);

    set(&mut f, UpdateState::Waiting, None, None);
    f.settle();
    assert!(shows(&f, "Update waiting \u{b7} Desk"), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Update now"),
        "a PC that does not take the request: {:?}",
        f.drawn
    );

    let native: nightjar_policy::http::NativeCapabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"PC","version":"8","unique_id":"pc"},"features":["library","library.updates"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    )
    .unwrap();
    let info = f.hosts.list[0].info.as_mut().unwrap();
    info.capabilities = nightjar_policy::http::HostCapabilities::from_server_info_xml(
        include_str!("../../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"),
    )
    .unwrap()
    .with_native(&native);
    f.settle();
    let place = |f: &Frames, words: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == words)
            .map(|p| p.1.center())
            .unwrap_or_else(|| panic!("{words} is shown: {:?}", f.drawn))
    };
    let at = place(&f, "Update now");
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::UpdateGame { host, app: 1000 } if *host == pc))
    );
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Launch { .. })),
        "no stream starts"
    );
    // Away, the saved list's update is old news.
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    assert!(!shows(&f, "Update now"), "{:?}", f.drawn);
}

/// Android's game page: a game the PC lists as not installed has Play off and says why, and a
/// copy on another PC that is not installed says so under "Also on".
#[test]
fn a_game_the_pc_has_not_installed_cannot_be_played_from_its_page() {
    let mut f = home_with_games(2);
    Arc::make_mut(
        f.hosts.list[0]
            .native
            .library
            .as_mut()
            .expect("the library"),
    )
    .games[0]
        .installed = Some(false);
    // Game 01 runs: Play could not close it, so nothing says it would.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[1].running = true;
    // A second PC with the same game, not installed there either.
    let mut hosts = Hosts::without_discovery(
        vec![record("Desk", true, true), record("Den", true, false)],
        Arc::new(|| {}),
    );
    for host in &mut hosts.list {
        host.reach = Reach::Online;
        host.native.library = f.hosts.list[0].native.library.clone();
    }
    hosts.list[0].info = f.hosts.list[0].info.clone();
    hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.hosts = hosts;
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(shows(&f, "Not installed \u{b7} Desk"), "{:?}", f.drawn);
    assert!(
        shows(&f, "Den, not installed"),
        "Also on marks it: {:?}",
        f.drawn
    );
    let closes = "Game 01 is running. Playing this game quits it.";
    assert!(!shows(&f, closes), "{:?}", f.drawn);
    assert!(
        f.ctx.memory(|m| m.focused()).is_some(),
        "something has focus for the D-pad"
    );
    let play = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Play")
        .map(|p| p.1)
        .expect("Play is shown");
    let commands = f.click_at(play.center(), egui::PointerButton::Primary);
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Launch { .. })),
        "Play is off"
    );
    // Installed, the same page plays it.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[0].installed = Some(true);
    f.settle();
    assert!(!shows(&f, "Not installed \u{b7} Desk"), "{:?}", f.drawn);
    assert!(shows(&f, closes), "{:?}", f.drawn);
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[1].running = false;
    f.settle();
    let play = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Play")
        .map(|p| p.1)
        .expect("Play is shown");
    let commands = f.click_at(play.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Launch { app: 1000, .. })),
        "Play starts it"
    );
}

#[test]
fn a_games_page_names_its_store_when_the_pc_sends_only_the_key() {
    use rubylight_native_api::library::Store;
    let mut f = home_with_games(1);
    let store = |source: &str, name: &str| {
        Some(Store {
            source: source.into(),
            id: "1".into(),
            name: name.into(),
        })
    };
    Arc::make_mut(
        f.hosts.list[0]
            .native
            .library
            .as_mut()
            .expect("the library"),
    )
    .games[0]
        .store = store("microsoft", "");
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(shows(&f, "Xbox"), "the key's known name: {:?}", f.drawn);
    // The PC's own name wins.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[0].store =
        store("microsoft", "Microsoft Store");
    f.settle();
    assert!(
        shows(&f, "Microsoft Store") && !shows(&f, "Xbox"),
        "{:?}",
        f.drawn
    );
}

/// Settings is a top-level page like Home and PCs: no Back in its header. Its sub-pages keep theirs.
#[test]
fn settings_has_no_back_but_its_sub_pages_do() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    f.l.go(Screen::Settings);
    f.settle();
    let below_bar = |f: &Frames, name: &str| {
        f.placed
            .iter()
            .any(|(t, r, _)| t == name && r.center().y > 60.0 && r.center().y < 140.0)
    };
    assert!(
        shows(&f, "Settings") && !below_bar(&f, "Settings") && back_rect(&f).is_none(),
        "{:?}",
        f.drawn
    );
    f.l.open(Screen::Profiles);
    f.settle();
    assert!(back_rect(&f).is_some(), "Back is there on a sub-page");
}

/// The way back stands under the bar and says where it leads; it goes away with the page, while the bar
/// stays the same.
#[test]
fn the_way_back_names_the_page_above_and_scrolls_with_its_page() {
    let mut f = home_with_games(70);
    f.l.open(Screen::AllGames);
    f.settle();
    let rest = back_rect(&f).expect("the way back on All games");
    assert_eq!(rest.top(), frame::bar_end(&f.ctx), "right under the bar");
    let words = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Games" && rest.contains(r.center()));
    assert!(words.is_some(), "it says where it leads: {:?}", f.placed);
    let bar = |f: &Frames| {
        ["top-search-button", "top-pc", "top-power"].map(|id| {
            f.ctx
                .read_response(Id::unique(id))
                .expect("in the bar")
                .rect
        })
    };
    let still = bar(&f);
    f.scroll_to_end();
    assert!(back_rect(&f).is_none_or(|r| r.bottom() < 0.0));
    assert_eq!(bar(&f), still);
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
}

/// Under a short list of PCs: the search goes on, and How to connect opens the pairing guide.
#[test]
fn a_short_pc_list_says_the_search_goes_on_and_links_how_to_connect() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    f.hosts.discovering = true;
    f.l.go(Screen::Hosts);
    f.settle();
    assert!(
        shows(&f, "Looking for other PCs on this network"),
        "{:?}",
        f.drawn
    );
    assert!(!shows(&f, "Search again"), "{:?}", f.drawn);
    let link = f
        .placed
        .iter()
        .find(|(t, ..)| t == "How to connect")
        .map(|p| p.1)
        .expect("the link");
    f.click_at(link.center(), egui::PointerButton::Primary);
    let commands = f.settle();
    let opened = |c: &Command| matches!(c, Command::OpenGuide("pairing.md"));
    let mut commands = commands;
    if !commands.iter().any(opened) {
        commands = f.click_at(link.center(), egui::PointerButton::Primary);
    }
    assert!(
        commands.iter().any(opened),
        "a click opens the pairing guide"
    );
}

/// The pairing PIN is what the dialog is for: large, bold digits in the amber accent.
#[test]
fn the_pairing_pin_is_large_and_bold_in_its_slots() {
    fn digits(shape: &egui::Shape, out: &mut Vec<(String, egui::FontId, Color32)>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| digits(s, out)),
            egui::Shape::Text(t) => {
                if let Some(section) = t.galley.job.sections.first() {
                    out.push((
                        t.galley.text().to_owned(),
                        section.format.font_id.clone(),
                        t.fallback_color,
                    ));
                }
            }
            _ => {}
        }
    }
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::Pairing {
        host: id,
        pin: "4071".into(),
    };
    // Past the dialog's fade-in.
    for _ in 0..4 {
        f.settle();
    }
    let mut texts = Vec::new();
    f.shapes.iter().for_each(|c| digits(&c.shape, &mut texts));
    let pin: Vec<_> = texts
        .iter()
        .filter(|(t, ..)| t.len() == 1 && "4071".contains(t.as_str()))
        .collect();
    assert_eq!(pin.len(), 4, "{texts:?}");
    let digit = |d: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == d)
            .map(|p| p.1.center().x)
            .expect("the digit")
    };
    let middle = (digit("4") + digit("1")) / 2.0;
    assert!(
        (middle - f.size.x / 2.0).abs() < 2.0,
        "the PIN is centred in the panel: {middle}"
    );
    assert!(
        pin.iter().all(|(_, font, color)| font.size >= 36.0
            && *font == bold(font.size)
            && *color == Color32::from(ON_SURFACE)),
        "{pin:?}"
    );
}

/// The card of a PC to pair says only that, whole: no "Games not loaded yet" cut short after it.
#[test]
fn the_card_of_a_pc_to_pair_fits_its_state() {
    use rubylight_native_api::library::{Artwork, Game, Library};
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(true, false);
    l.identity_ready = true;
    let hosts = Hosts::without_discovery(
        vec![
            record("Desk", true, true),
            HostRecord {
                address: "192.0.2.12".into(),
                ..record("Studio", false, false)
            },
        ],
        Arc::new(|| {}),
    );
    let mut f = Frames::over(ctx, l, hosts);
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].info = Some(answer(true, 0));
    let game = Game {
        install_id: "install-0".into(),
        app_id: 1000,
        title: "Game 00".into(),
        game_id: None,
        store: None,
        installed: Some(true),
        running: false,
        artwork: Artwork {
            cover: None,
            hero: None,
            version: String::new(),
        },
        last_played: None,
        playtime_minutes: None,
        collections: Vec::new(),
        update: None,
    };
    f.hosts.list[0].native.library = Some(Arc::new(Library {
        revision: "r1".into(),
        games: vec![game],
    }));
    f.hosts.list[1].reach = Reach::Online;
    f.hosts.list[1].info = Some(answer(false, 0));
    f.l.go(Screen::Hosts);
    f.settle();
    assert!(
        shows(&f, "Studio") && shows(&f, "Not paired"),
        "{:?}",
        f.drawn
    );
    assert!(
        !f.drawn.iter().any(|t| t.contains("Games not")),
        "{:?}",
        f.drawn
    );
}

/// The first run is the scan, what is happening in one line, one action and the way to help; Home
/// sends it there.
#[test]
fn the_first_run_is_one_line_and_add_pc_from_home_too() {
    for screen in [Screen::Home, Screen::Hosts] {
        let mut f = first_run_frames(Vec::new());
        f.l.go(screen);
        f.settle();
        assert_eq!(f.l.screen, Screen::Hosts, "{:?}", f.drawn);
        assert!(shows(&f, "Searching for PCs\u{2026}"), "{:?}", f.drawn);
        let adds = f.placed.iter().filter(|(t, ..)| t == "Add PC").count();
        assert_eq!(adds, 1, "the page's, not the bar's as well: {:?}", f.drawn);
        assert!(
            shows(&f, "How to connect")
                && !f.drawn.iter().any(|t| t.to_lowercase().contains("host")),
            "{:?}",
            f.drawn
        );
        let add = f
            .placed
            .iter()
            .find(|(t, ..)| t == "Add PC")
            .map(|p| p.1)
            .expect("Add PC");
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|i| f.ctx.read_response(i))
            .expect("Add PC has focus")
            .rect;
        assert!(focused.contains(add.center()), "{focused:?}");
        f.press(Key::Enter);
        assert!(!matches!(f.l.dialog, Dialog::None), "Enter opens Add PC");
    }
}

/// Nightjar alone shows nothing: whoever finds no PC learns what the PC needs and where it is, in
/// every language, and not in the words of another program.
#[test]
fn the_first_step_names_the_apps_a_pc_can_run() {
    use crate::strings::{Lang, with_lang};
    for lang in Lang::all() {
        with_lang(lang, || {
            let step = tr(PAIRING_STEPS[0].1);
            for name in [
                "rubylight.de",
                "Apollo",
                "Rubylight",
                "Sunshine",
                "Vibepollo",
            ] {
                assert!(step.contains(name), "{lang:?}: {step}");
            }
            assert!(!step.contains("Moonlight"), "{lang:?}: {step}");
        });
    }
}

#[test]
fn live_discovery_offers_guidance_and_another_search_after_ten_seconds() {
    let mut f = first_run_frames(Vec::new());
    f.l.go(Screen::Hosts);
    f.settle();
    assert!(shows(&f, "Searching for PCs…"));
    // The way to a first PC stands there from the start, and stays when the search has settled.
    let steps = |f: &Frames| {
        [
            GET_THE_APP,
            "Connect the PC and this device to the same router, by cable or Wi-Fi.",
            "Your PC appears here by itself.",
        ]
        .iter()
        .enumerate()
        .all(|(n, step)| shows(f, step) && shows(f, &(n + 1).to_string()))
    };
    assert!(steps(&f), "{:?}", f.drawn);
    let started = std::time::Instant::now() - std::time::Duration::from_secs(11);
    f.ctx
        .data_mut(|d| d.insert_temp(Id::unique("first-run-search-since"), Some(started)));
    f.settle();
    assert!(!shows(&f, "Searching for PCs…") && shows(&f, "Search again"));
    assert!(shows(&f, "No PC found yet") && steps(&f), "{:?}", f.drawn);
    assert_eq!(
        shows(&f, "Open system settings"),
        cfg!(target_os = "macos"),
        "where a permission may be missing"
    );
    assert!(shows(&f, "Add PC") && shows(&f, "How to connect"));
    // Search again starts the page's own clock over too, and leaves the focus on Add PC.
    let again = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Search again")
        .map(|p| p.1)
        .expect("Search again");
    let commands = f.click_at(again.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(c, Command::SearchAgain)));
    f.settle();
    assert!(shows(&f, "Searching for PCs…") && !shows(&f, "Search again"));
    assert!(focus_shows(&f, "Add PC"));
    f.hosts.discovering = false;
    f.settle();
    assert!(shows(&f, "Search again"));
    f.hosts.discovering = true;
    f.settle();
    assert!(shows(&f, "Searching for PCs…"));
}

/// Without a network no search can find a PC: the page says so at once, in place of the step that
/// asks for the same router, and Search again is not the only way out.
#[test]
fn a_device_on_no_network_hears_of_it_at_once() {
    let router = "Connect the PC and this device to the same router, by cable or Wi-Fi.";
    let offline = "This device isn’t on a network. Connect it to the same router as the PC, by cable or Wi-Fi.";
    let mobile =
        "This device is on mobile data only. Connect it to the Wi-Fi of the router your PC uses.";
    for discovering in [true, false] {
        let mut f = first_run_frames(Vec::new());
        f.hosts.discovering = discovering;
        f.l.network.offline = true;
        f.l.go(Screen::Hosts);
        f.settle();
        assert!(
            shows(&f, "No PC found yet") && shows(&f, offline) && !shows(&f, router),
            "{:?}",
            f.drawn
        );
        let mut inks = Vec::new();
        for clipped in &f.shapes {
            galley_inks(&clipped.shape, offline, &mut inks);
        }
        assert_eq!(inks, [*crate::theme::WARN]);
        f.l.network.offline = false;
        f.hosts.discovering = true;
        f.settle();
        assert!(shows(&f, router) && !shows(&f, offline), "{:?}", f.drawn);
    }
    // Mobile data alone keeps a phone from its PC; a computer may have it beside its own network.
    // No permission helps there, also once the search has found nothing for a while.
    for phone in [true, false] {
        let mut f = first_run_frames(Vec::new());
        f.l.ios = phone;
        f.l.network.cellular = true;
        f.l.go(Screen::Hosts);
        f.settle();
        let started = std::time::Instant::now() - std::time::Duration::from_secs(11);
        f.ctx
            .data_mut(|d| d.insert_temp(Id::unique("first-run-search-since"), Some(started)));
        f.settle();
        assert!(shows(&f, "Search again"), "{:?}", f.drawn);
        assert_eq!(
            (shows(&f, mobile), shows(&f, router)),
            (phone, !phone),
            "{:?}",
            f.drawn
        );
        assert_eq!(
            shows(&f, "Open system settings"),
            crate::device::HAS_APP_SETTINGS && !phone,
            "{:?}",
            f.drawn
        );
    }
}

/// A phone or tablet reads the code the PC shows: that is its first button, and Add PC stays beside it.
#[test]
fn a_device_with_a_camera_scans_the_pcs_code_first() {
    for size in [vec2(390.0, 844.0), vec2(1024.0, 768.0)] {
        let mut f = first_run_frames(Vec::new());
        f.l.ios = true;
        f.size = size;
        f.l.go(Screen::Hosts);
        f.settle();
        assert!(
            shows(&f, "Add PC") && focus_shows(&f, "Scan QR code"),
            "{:?}",
            f.drawn
        );
        let commands = f.press(Key::Enter);
        assert!(commands.iter().any(|c| matches!(c, Command::ScanQr)));
        f.hosts = Hosts::without_discovery(vec![record("Den", false, false)], Arc::new(|| {}));
        f.hosts.list[0].reach = Reach::Online;
        f.settle();
        assert!(
            !shows(&f, "Scan QR code") && shows(&f, "Pair"),
            "{:?}",
            f.drawn
        );
    }
}

/// A stopped search offers Search again alongside Add PC.
#[test]
fn a_first_run_that_cannot_search_says_so() {
    let mut f = first_run_frames(Vec::new());
    f.hosts.discovering = false;
    f.l.go(Screen::Hosts);
    f.settle();
    let words = if cfg!(target_os = "macos") {
        "Can\u{2019}t search this network for PCs. On macOS, allow Nightjar in System Settings \u{203a} Privacy & Security \u{203a} Local Network, then search again \u{2014} or use Add PC."
    } else {
        "Can\u{2019}t search this network for PCs"
    };
    assert!(
        shows(&f, words) && !shows(&f, "Searching for PCs\u{2026}"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(
            &f,
            "Not seen on this network? Check both devices are on the same network, or add the PC by address."
        ),
        "{:?}",
        f.drawn
    );
    assert!(shows(&f, "Add PC"), "{:?}", f.drawn);
    let mut inks = Vec::new();
    for clipped in &f.shapes {
        galley_inks(&clipped.shape, words, &mut inks);
    }
    assert!(
        !inks.is_empty() && inks.iter().all(|ink| *ink != *ERROR),
        "{inks:?}"
    );
    let again = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Search again")
        .map(|p| p.1)
        .expect("Search again");
    let commands = f.click_at(again.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(c, Command::SearchAgain)));
    // A search that runs has nothing to try again.
    f.hosts.discovering = true;
    f.settle();
    assert!(!shows(&f, "Search again"), "{:?}", f.drawn);
}

/// A short PC list with no search running says so and offers it again, as the first run does.
#[test]
fn a_short_pc_list_with_no_search_offers_search_again() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    f.hosts.discovering = false;
    f.l.go(Screen::Hosts);
    f.settle();
    assert!(
        !shows(&f, "Looking for other PCs on this network"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Can’t search this network for PCs"),
        "{:?}",
        f.drawn
    );
    assert_eq!(
        f.drawn.iter().filter(|t| *t == "·").count(),
        2,
        "expected muted separators around Search again and How to connect: {:?}",
        f.drawn
    );
    let again = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Search again")
        .map(|p| p.1)
        .expect("Search again");
    let commands = f.click_at(again.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(c, Command::SearchAgain)));
}

/// A found PC arrives as a card with Pair, the page's one ruby action, under its name; Pair takes
/// the focus, Add PC steps down, and more PCs than a first run has make the page a list.
#[test]
fn a_found_pc_rises_in_with_pair_and_add_pc_steps_down() {
    let mut f = first_run_frames(Vec::new());
    f.l.go(Screen::Hosts);
    f.settle();
    let add_ink = |f: &Frames| {
        let mut inks = Vec::new();
        for clipped in &f.shapes {
            galley_inks(&clipped.shape, "Add PC", &mut inks);
        }
        inks
    };
    assert_eq!(add_ink(&f), [glass::on_play()], "Add PC is the ruby action");
    let mut found =
        Hosts::without_discovery(vec![record("Game Room", false, false)], Arc::new(|| {}));
    found.discovering = true;
    found.list[0].reach = Reach::Online;
    f.hosts = found;
    let name = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, r, _)| t == "Game Room" && r.top() > 72.0)
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{:?}", f.drawn))
    };
    f.frame(Vec::new());
    f.frame(Vec::new());
    let rising = name(&f);
    f.settle();
    let settled = name(&f);
    assert!(
        rising.top() > settled.top(),
        "it rises: {rising:?} to {settled:?}"
    );
    let at = |f: &Frames, text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
    };
    let (pair, line, add) = (
        at(&f, "Pair"),
        at(&f, "Searching for PCs\u{2026}"),
        at(&f, "Add PC"),
    );
    assert!(
        settled.bottom() <= pair.top(),
        "Pair under the name: {settled:?} {pair:?}"
    );
    assert!(
        add.bottom() <= line.top() && line.bottom() <= settled.top(),
        "Add PC, then what the search does over what it found: {add:?} {line:?} {settled:?}"
    );
    assert!(
        !add_ink(&f).contains(&glass::on_play()),
        "Add PC stepped down"
    );
    assert!(shows(&f, "Choose your PC"), "{:?}", f.drawn);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|i| f.ctx.read_response(i))
        .expect("Pair has focus")
        .rect;
    assert!(focused.contains(pair.center()), "{focused:?}");
    let commands = f.press(Key::Enter);
    let id = f.hosts.list[0].id;
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == id))
    );
    // Paired, it is the ordinary list.
    let mut paired =
        Hosts::without_discovery(vec![record("Game Room", true, false)], Arc::new(|| {}));
    paired.discovering = true;
    paired.list[0].reach = Reach::Online;
    f.hosts = paired;
    f.settle();
    assert!(!shows(&f, "Searching for PCs\u{2026}"), "{:?}", f.drawn);
}

/// First-run Help is usable offline. Only its explicit guide action opens a browser.
#[test]
fn the_first_run_links_how_to_connect_in_both_states() {
    let link = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "How to connect")
            .map(|p| p.1)
    };
    let add = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "Add PC")
            .map(|p| p.1)
            .expect("Add PC")
    };
    let opens = |commands: &[Command]| {
        commands
            .iter()
            .any(|c| matches!(c, Command::OpenGuide("pairing.md")))
    };
    for found in [false, true] {
        for size in [vec2(1280.0, 800.0), vec2(853.0, 480.0)] {
            let mut f = first_run_frames(if found {
                vec![record("Game Room", false, false)]
            } else {
                Vec::new()
            });
            if found {
                f.hosts.list[0].reach = Reach::Online;
            }
            f.size = size;
            f.l.go(Screen::Hosts);
            f.settle();
            assert_eq!(shows(&f, "Pair"), found, "{:?}", f.drawn);
            let mut tabbed = false;
            // Past the bar's own seven at most.
            for _ in 0..14 {
                f.press(Key::Tab);
                let focus = f
                    .ctx
                    .memory(|m| m.focused())
                    .and_then(|i| f.ctx.read_response(i));
                let on_link =
                    link(&f).filter(|at| focus.is_some_and(|r| r.rect.contains(at.center())));
                if let Some(at) = on_link {
                    let under = add(&f);
                    assert!(
                        at.left() >= under.right() || at.top() >= under.bottom(),
                        "{at:?} after {under:?}"
                    );
                    assert!(
                        at.bottom() <= size.y && at.right() <= size.x,
                        "{at:?} in {size:?}"
                    );
                    assert!(
                        !opens(&f.press(Key::Enter)),
                        "instructions stay in Nightjar"
                    );
                    assert!(matches!(f.l.dialog, Dialog::PairingHelp));
                    for (title, body) in [PAIRING_STEPS[0], PAIRING_STEPS[1], PC_MISSING] {
                        assert!(
                            shows(&f, title) && shows(&f, body),
                            "{title}: {:?}",
                            f.drawn
                        );
                    }
                    assert!(opens(&click_in_dialog(&mut f, "Pairing guide")));
                    f.press(Key::Escape);
                    assert!(f.no_dialog());
                    assert_eq!(
                        f.ctx.memory(|m| m.focused()),
                        Some(Id::unique("first-run-help"))
                    );
                    tabbed = true;
                    break;
                }
            }
            assert!(tabbed, "Tab reaches it, found {found}");
        }
    }
}

/// A saved PC is on Home from the first frame, before it has answered: the first run never flashes on a start.
#[test]
fn a_saved_pc_that_has_not_answered_yet_is_not_the_first_run() {
    let mut f = first_run_frames(vec![record("Desk", true, false)]);
    f.l.go(Screen::Home);
    f.settle();
    assert_eq!(f.l.screen, Screen::Home);
    assert!(!shows(&f, "Searching for PCs\u{2026}"), "{:?}", f.drawn);
}

/// A saved PC that answers as offline with no library saved is still its card on Home, with Wake in its options.
#[test]
fn an_offline_pc_with_nothing_saved_is_a_card_not_the_first_run() {
    let mut f = Frames::new(record("Den", true, true), Reach::Offline);
    f.l.go(Screen::Home);
    f.settle();
    assert_eq!(f.l.screen, Screen::Home);
    assert!(shows(&f, "PCs") && shows(&f, "Den"), "{:?}", f.drawn);
    assert!(host_options(&f.hosts.list[0]).contains(&HostOption::Wake));
}

/// A settings row stays a readable width on a wide window instead of stretching across it.
#[test]
fn rows_keep_a_readable_width_on_a_wide_window() {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0))),
        ..Default::default()
    };
    let (label, description) = ("Label", "Description");
    let mut span = 0.0;
    let mut output = ctx.run_ui(input, |ui| {
        let left = ui.max_rect().left();
        span = row(ui, label, description, |ui| ui.button("x"))
            .rect
            .right()
            - left;
    });
    output.textures_delta.clear();
    assert!(
        span <= SETTINGS_W && span > SETTINGS_W - 60.0,
        "the row's control ends at {span}"
    );
}

/// Where the system has a place for one, a game's page makes a shortcut to exactly that game.
#[test]
fn a_games_page_makes_its_shortcut_only_where_there_is_a_place_for_one() {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(!shows(&f, "Create shortcut"), "{:?}", f.drawn);
    f.l.game_shortcuts = true;
    f.settle();
    let row = f
        .placed
        .iter()
        .rfind(|(text, ..)| text == "Create shortcut")
        .map(|placed| placed.1)
        .expect("the row is there");
    let commands = f.click_at(row.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(
        |c| matches!(c, Command::CreateShortcut { host, app } if *host == pc && app.uuid == "install-0")
    ));
}

/// Copy link is on the page and in the game's menu where links work, and names exactly that game.
#[test]
fn a_games_page_and_menu_copy_its_link_only_where_links_work() {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    assert!(!shows(&f, "Copy link"), "{:?}", f.drawn);
    f.l.play_links = true;
    f.settle();
    let place = |f: &Frames| {
        f.placed
            .iter()
            .rfind(|(text, ..)| text == "Copy link")
            .map(|placed| placed.1.center())
            .expect("the row is there")
    };
    let copied = |commands: &[Command]| {
        commands
            .iter()
            .any(|c| matches!(c, Command::CopyPlayLink(game) if game.app_id == 1000))
    };
    let row = place(&f);
    assert!(copied(&f.click_at(row, egui::PointerButton::Primary)));

    f.l.dialog = Dialog::GameMenu {
        host: pc,
        game: GameTarget::Library {
            app: 1000,
            favourite: false,
        },
    };
    f.settle();
    let entry = place(&f);
    assert!(copied(&f.click_at(entry, egui::PointerButton::Primary)));
    assert!(f.no_dialog(), "the menu closes behind the choice");
}

/// The game page's quit on leave switch, now a row like every setting, still sends the choice.
#[test]
fn the_quit_on_leave_switch_sends_the_choice() {
    let mut f = home_with_games(1);
    f.ctx.enable_accesskit();
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    click_text(&mut f, "Stream settings");
    let bounds = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| {
            n.label()
                .is_some_and(|l| l.starts_with("Quit game when I leave"))
        })
        .and_then(|(_, n)| n.bounds())
        .expect("the switch has the row's name");
    let at = Pos2::new(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetQuitOnLeave { enabled: true, .. })),
        "a click turns it on"
    );
}

#[test]
fn a_pairing_that_was_cancelled_never_shows_an_error() {
    let mut f = Frames::new(record("PC", false, false), Reach::Online);
    let id = f.hosts.list[0].id;
    let waiting = |f: &mut Frames| {
        f.l.dialog = Dialog::Pairing {
            host: id,
            pin: "1234".into(),
        };
        f.l.focus_dialog = true;
        f.settle();
    };
    waiting(&mut f);
    let commands = f.press(Key::Escape);
    assert!(
        commands.iter().any(|c| matches!(c, Command::CancelPair)),
        "Escape cancels the request"
    );
    assert!(
        !f.l.pairing_finished(id, Err(crate::hosts::PAIR_NETWORK.into())),
        "the late failure"
    );
    assert!(f.no_dialog(), "is not shown");
    assert!(
        !f.l.pairing_finished(id, Ok(())),
        "and a late success does not open the library"
    );
    assert!(f.no_dialog());
    // A pairing the user still waits for does report both.
    waiting(&mut f);
    assert!(!f.l.pairing_finished(id, Err(crate::hosts::PAIR_PIN_WRONG.into())));
    assert!(matches!(
        f.l.dialog,
        Dialog::PairError {
            one_time: false,
            ..
        }
    ));
    waiting(&mut f);
    assert!(f.l.pairing_finished(id, Ok(())));
    assert!(f.no_dialog());
    // Another PC's answer is not this dialog's.
    waiting(&mut f);
    assert!(!f.l.pairing_finished(id + 1, Err(crate::hosts::PAIR_NETWORK.into())));
    assert!(matches!(f.l.dialog, Dialog::Pairing { .. }));
}

#[test]
fn a_failed_pairing_offers_to_try_again() {
    let mut f = Frames::new(record("PC", false, false), Reach::Online);
    let id = f.hosts.list[0].id;
    f.l.pair_failed(id, crate::hosts::PAIR_PIN_WRONG, false);
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == id)),
        "Try again pairs again"
    );
    f.l.pair_failed(id, crate::hosts::PAIR_OTP_PIN_WRONG, true);
    f.settle();
    f.press(Key::Enter);
    assert!(
        matches!(f.l.dialog, Dialog::Otp { .. }),
        "a one-time PIN failure goes back to the PIN form"
    );
}

#[test]
fn add_pc_takes_a_pasted_pairing_link_or_one_from_the_clipboard() {
    let mut f = Frames::new(record("PC", false, false), Reach::Online);
    // A link that reads: Add PC keeps one that does not.
    let link = format!(
        "rubylight://pair?v=1&host=192.168.1.2&port=47989&otp=4821&fp={}",
        "00".repeat(32)
    );
    f.l.dialog = Dialog::AddHost {
        text: link.clone(),
        error: None,
    };
    f.l.focus_dialog = true;
    f.settle();
    let add = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == tr("Add"))
        .map(|(_, rect, _)| rect.center())
        .expect("Add is drawn");
    let commands = f.click_at(add, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::AddHost(text) if *text == link)),
        "the link goes to Add PC as typed"
    );
    assert!(f.no_dialog());

    f.l.dialog = Dialog::AddHost {
        text: String::new(),
        error: None,
    };
    f.settle();
    let paste = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == tr("Paste link"))
        .map(|(_, rect, _)| rect.center())
        .expect("Paste link is drawn");
    let commands = f.click_at(paste, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::AddFromClipboard)),
        "Paste link reads the clipboard"
    );
    assert!(f.no_dialog());
}

#[test]
fn a_tv_offers_no_paste_link_it_could_not_read() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    for tv in [false, true] {
        f.l.tv = tv;
        f.l.ask(Dialog::AddHost {
            text: String::new(),
            error: None,
        });
        f.settle();
        assert!(shows(&f, "Cancel"));
        assert_eq!(shows(&f, "Paste link"), !tv);
        f.press(Key::Escape);
    }
}

/// The camera opens over Add PC, which keeps what was typed and says why a code was not taken.
#[test]
fn only_an_iphone_offers_to_scan_a_code_and_add_pc_stays_behind_the_camera() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    for ios in [false, true] {
        f.l.ios = ios;
        f.l.ask(Dialog::AddHost {
            text: "192.168.6".into(),
            error: None,
        });
        f.settle();
        assert_eq!(shows(&f, "Scan QR code"), ios, "{:?}", f.drawn);
        if ios {
            let commands = click_in_dialog(&mut f, "Scan QR code");
            assert!(commands.iter().any(|c| matches!(c, Command::ScanQr)));
            f.l.no_code_scanned(crate::hosts::NOT_A_PAIRING_CODE);
            f.settle();
            assert!(shows(&f, crate::hosts::NOT_A_PAIRING_CODE));
            assert!(
                matches!(&f.l.dialog, Dialog::AddHost { text, .. } if text == "192.168.6"),
                "what was typed stays"
            );
        }
        f.press(Key::Escape);
    }
    f.l.dialog = Dialog::None;
    f.l.no_code_scanned(crate::hosts::NO_CAMERA);
    assert!(matches!(f.l.dialog, Dialog::Message { .. }));
}

#[test]
fn a_scanned_code_is_taken_for_a_link_only() {
    use crate::hosts::{CODE_INVALID, NOT_A_PAIRING_CODE, scanned_code_refusal};
    let link = format!(
        "rubylight://pair?v=1&host=192.168.1.2&port=47989&otp=4821&fp={}",
        "00".repeat(32)
    );
    assert_eq!(scanned_code_refusal(&link), None);
    assert_eq!(
        scanned_code_refusal("rubylight://pair?v=1"),
        Some(CODE_INVALID)
    );
    for other in [
        "gaming-pc",
        "192.168.1.2",
        "WIFI:S:home;T:WPA;;",
        "https://example.com/a",
    ] {
        assert_eq!(
            scanned_code_refusal(other),
            Some(NOT_A_PAIRING_CODE),
            "{other}"
        );
    }
}

#[test]
fn an_address_typed_before_paste_link_is_kept_when_there_is_no_link() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    let paste = |f: &mut Frames, typed: &str| {
        f.l.ask(Dialog::AddHost {
            text: typed.into(),
            error: None,
        });
        f.settle();
        let commands = click_in_dialog(f, tr("Paste link"));
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, Command::AddFromClipboard))
        );
        f.l.no_link_pasted("No pairing link to paste", "Copy a link first.");
        f.settle();
    };
    paste(&mut f, "gaming-pc.local");
    assert!(
        matches!(&f.l.dialog, Dialog::AddHost { text, error: Some(e) } if text == "gaming-pc.local" && e == "Copy a link first.")
    );
    f.press(Key::Escape);
    paste(&mut f, "");
    assert!(matches!(f.l.dialog, Dialog::Message { .. }));
}

#[test]
fn add_pc_keeps_an_address_that_does_not_read_with_its_reason() {
    let mut f = Frames::new(record("PC", false, false), Reach::Online);
    for (typed, why) in [
        ("den:notaport", crate::hosts::PORT_INVALID),
        ("desk:0", crate::hosts::PORT_INVALID),
        ("[::1]:65536", crate::hosts::PORT_INVALID),
        ("[]:1", crate::hosts::ADDRESS_INVALID),
        ("rubylight://pair?v=1", crate::hosts::LINK_INVALID),
    ] {
        f.l.dialog = Dialog::AddHost {
            text: typed.into(),
            error: None,
        };
        f.l.focus_dialog = true;
        f.settle();
        let add = f
            .placed
            .iter()
            .rev()
            .find(|(t, ..)| t == tr("Add"))
            .map(|(_, rect, _)| rect.center())
            .expect("Add is drawn");
        let commands = f.click_at(add, egui::PointerButton::Primary);
        assert!(
            !commands.iter().any(|c| matches!(c, Command::AddHost(_))),
            "{typed}: nothing is added"
        );
        f.settle();
        assert!(
            matches!(&f.l.dialog, Dialog::AddHost { text, error: Some(e) } if text == typed && e == tr(why)),
            "{typed}: the dialog stays with the words and the reason"
        );
        assert!(
            shows(&f, tr(why)),
            "{typed}: the reason is drawn: {:?}",
            f.drawn
        );
    }
}

/// Screenshots of the main pages in both palettes, painted on the CPU from made-up PCs (no
/// network): `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop page_screenshots -- --ignored`.
#[test]
fn a_pc_that_is_up_reads_green_and_amber_never_stands_for_a_state() {
    crate::theme::own_palette();
    let records = vec![
        record("Up", true, true),
        record("Playing", true, true),
        record("Down", true, true),
        record("New", false, false),
        record("Unsure", true, true),
    ];
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    hosts.list[0].reach = Reach::Online;
    hosts.list[0].info = Some(answer(true, 0));
    hosts.list[1].reach = Reach::Online;
    hosts.list[1].info = Some(answer(true, 7));
    hosts.list[2].reach = Reach::Offline;
    hosts.list[3].reach = Reach::Online;
    hosts.list[3].info = Some(answer(false, 0));
    hosts.list[4].reach = Reach::Unknown;
    let looks: Vec<_> = hosts.list.iter().map(host_status).collect();
    for (host, (words, color, ring)) in hosts.list.iter().zip(&looks) {
        assert!(
            !words.is_empty(),
            "{}: a state is always a word",
            host.record.name
        );
        assert_ne!(
            **color, *MOON,
            "{}: amber is the action, not a state",
            host.record.name
        );
        assert_ne!(
            **ring, *MOON,
            "{}: amber is the action, not a state",
            host.record.name
        );
    }
    assert_eq!(
        [*looks[0].1, *looks[1].1],
        [*OK, *OK],
        "up and paired, playing or not, is green"
    );
    assert_eq!(*looks[2].1, *OUTLINE, "offline is quiet");
    assert_eq!(
        *looks[3].1, *ON_SURFACE_VARIANT,
        "not paired is secondary status"
    );
    assert_ne!(
        *looks[4].2, *OK,
        "a PC still being checked is not shown as up"
    );
}

#[test]
fn a_running_cover_wears_a_green_dot_and_no_amber() {
    crate::theme::own_palette();
    let mut out = Vec::new();
    running_dot(
        &mut out,
        Rect::from_min_size(Pos2::ZERO, vec2(160.0, 240.0)),
        true,
    );
    let fills: Vec<Color32> = out
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Circle(c) => Some(c.fill),
            _ => None,
        })
        .collect();
    assert!(fills.contains(&*OK), "a green dot: {fills:?}");
    assert!(!fills.contains(&*MOON), "and no amber: {fills:?}");
}

#[test]
fn primary_and_quiet_buttons_take_the_control_height() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut heights = [0.0; 2];
    for n in 0..2 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            time: Some(f64::from(n)),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            heights = [
                primary_button(ui, "Play").rect.height(),
                quiet_button(ui, "Cancel").rect.height(),
            ];
        });
        output.textures_delta.clear();
    }
    assert_eq!(heights, [CONTROL_HEIGHT; 2]);
}

#[test]
fn a_switched_off_primary_button_is_grey_not_faded_amber() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut fills = Vec::new();
    for enabled in [true, false] {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.add_enabled_ui(enabled, |ui| primary_button(ui, "Play"));
        });
        output.textures_delta.clear();
        // Amber whatever the fade: red well above blue (the surfaces are blue-black).
        let is_amber = |c: Color32| f32::from(c.r()) > 1.6 * f32::from(c.b()) + 10.0;
        let painted: Vec<Color32> = output
            .shapes
            .iter()
            .flat_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) => mesh
                    .vertices
                    .iter()
                    .map(|v| v.color)
                    .filter(|c| c.a() > 0)
                    .collect(),
                _ => Vec::new(),
            })
            .collect();
        let amber = painted.iter().any(|&c| is_amber(c));
        fills.push((enabled, amber, painted));
    }
    assert!(fills[0].1, "an enabled Play is amber: {:?}", fills[0].2);
    assert!(
        !fills[1].1 && !fills[1].2.is_empty(),
        "a switched-off Play is drawn, but not in amber: {:?}",
        fills[1].2
    );
}

#[test]
fn a_long_pc_name_ends_in_an_ellipsis_inside_the_card_and_the_tooltip_shows_it_whole() {
    for zoomed in [false, true] {
        let full = "The Very Long Name Of The Living Room Gaming PC Under The Television Beside The Bookshelf And The Old Record Player";
        let mut f = Frames::new(record(full, true, true), Reach::Online);
        if zoomed {
            fit_150(&mut f);
            f.size = vec2(720.0 / 1.5, 480.0 / 1.5);
        }
        f.settle();
        let card = pc_card_rect(&f);
        assert!(
            card.right() <= f.size.x,
            "{zoomed}: the card {card:?} fits the window"
        );
        let (line, rect) = visible(&f)
            .into_iter()
            .find(|(t, _)| t.starts_with("The Very"))
            .expect("the name is drawn");
        assert!(
            line.ends_with('\u{2026}'),
            "{zoomed}: the name is cut: {line}"
        );
        assert!(
            rect.right() <= card.right() + 0.5,
            "{zoomed}: {line} ends at {} in a card ending at {}",
            rect.right(),
            card.right()
        );
        // Up to the card's top, away from its action and More.
        let over = pos2(card.left() + 8.0, card.top() + 8.0);
        f.frame(vec![egui::Event::PointerMoved(over)]);
        for _ in 0..30 {
            f.frame(Vec::new());
        }
        assert!(
            visible(&f).iter().any(|(t, _)| t.starts_with(full)),
            "{zoomed}: the tooltip shows it whole: {:?}",
            visible(&f)
        );
    }
}

#[test]
fn a_short_pc_name_is_drawn_whole_with_no_tooltip() {
    let mut f = Frames::new(record("Den", true, true), Reach::Online);
    let card = pc_card_rect(&f);
    hover_card(&mut f, card);
    let shown = visible(&f);
    assert!(shown.iter().any(|(t, _)| t == "Den"), "{shown:?}");
    assert!(
        !shown.iter().any(|(t, _)| t.starts_with("Den, ")),
        "no tooltip: {shown:?}"
    );
}

/// A phone's bar has no place for Help, so its page has a name and a way back, to where it was opened.
#[test]
fn a_phones_help_leads_back() {
    let mut f = home_with_games(4);
    f.size = vec2(393.0, 852.0);
    f.l.go(Screen::Settings);
    f.settle();
    f.l.open(Screen::Help);
    f.settle();
    assert!(shows(&f, "Help"), "{:?}", f.drawn);
    let back = f
        .ctx
        .read_response(Id::unique("back"))
        .expect("the way back")
        .rect;
    f.click_at(back.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.screen, Screen::Settings);
    // A wide window's bar marks Help and leads on from there.
    f.size = vec2(1280.0, 800.0);
    f.l.open(Screen::Help);
    f.settle();
    assert!(f.ctx.read_response(Id::unique("back")).is_none());
}

#[test]
fn tv_first_shelf_names_and_running_status_clear_the_button_hints() {
    use crate::input_source::InputSource;
    for (size, scale) in [
        (vec2(1280.0, 720.0), 1.0),
        (vec2(960.0, 540.0), 2.0),
        (vec2(960.0, 540.0), 4.0),
    ] {
        let mut f = demo_frames(size);
        f.native_ppp = scale;
        f.l.tv = true;
        let mut previous = None;
        for input in [
            InputSource::Remote,
            InputSource::Pad(crate::glyphs::Style::Xbox),
        ] {
            f.l.input_source = input;
            f.settle();
            let limit = f
                .ctx
                .read_response(Id::unique("hint-plate"))
                .expect("TV hints")
                .rect
                .top();
            let heading = f
                .placed
                .iter()
                .find(|(s, ..)| s == "Recently played")
                .unwrap()
                .1;
            let mut row = Vec::new();
            for name in [
                "Racing Game",
                "Open World",
                "Ocean Explorer",
                "Space Sim",
                "Brightwater",
                "Tidebreaker",
                "Wild Meridian",
                "Running",
            ] {
                let (_, rect, clip) = f
                    .placed
                    .iter()
                    .find(|(text, rect, _)| text == name && rect.top() > heading.bottom())
                    .unwrap_or_else(|| panic!("missing {name}: {:?}", f.drawn));
                assert!(
                    rect.bottom() <= limit && rect.bottom() <= clip.bottom(),
                    "{size:?}@{scale} {input:?}: {name} {rect:?} reaches hints at {limit}"
                );
                row.push(*rect);
            }
            if let Some(remote) = previous.replace(row.clone()) {
                assert_eq!(remote, row, "changing controllers must not move the shelf");
            }
        }
    }
}

/// A collection named in another script loads that script's face, though every title is in English.
#[test]
fn a_collections_name_brings_the_face_for_its_script() {
    let mut f = home_with_games(1);
    f.settle();
    assert_eq!(f.l.title_scripts.1, crate::theme::ScriptSet::default());
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    library.games[0].collections = vec!["R\u{661f}".into()];
    library.revision.push('2');
    f.settle();
    assert_eq!(
        f.l.title_scripts.1,
        crate::theme::scripts_for_text("\u{661f}")
    );
}
