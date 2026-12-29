//! Top-bar PC switcher sheet and focus retention tests.

use super::*;

/// Ctrl K opens the search on All games; the words narrow it; Escape takes both away and gives the
/// focus back to what had it.
#[test]
fn the_search_filters_all_games_and_escape_goes_back() {
    let mut f = store_mix();
    let before = f.ctx.memory(|m| m.focused()).expect("focus on Home");
    f.frame(vec![egui::Event::Key {
        key: Key::K,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    f.settle();
    assert_eq!(f.l.screen, Screen::AllGames);
    assert!(f.ctx.text_edit_focused(), "the field has the keys");
    f.l.library_query = "fort".into();
    f.settle();
    assert!(
        shows(&f, "Fortnite") && !shows(&f, "Forza Horizon 5") && !shows(&f, "Diablo IV"),
        "{:?}",
        f.drawn
    );
    f.press(Key::Escape);
    assert_eq!(
        f.l.screen,
        Screen::Home,
        "a page opened for the search goes with it"
    );
    assert!(f.l.library_query.is_empty());
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(before),
        "the focus is back"
    );
}

/// Into a game and back: Back lands on the cover it left.
#[test]
fn back_from_a_game_restores_the_focus_on_home() {
    let mut f = store_mix();
    let shelf = (0..6).find_map(|_| {
        f.press(Key::ArrowDown);
        let on = f.l.focused_key.as_deref()?;
        (on.starts_with("row:") && on.contains(":game:")).then(|| f.ctx.memory(|m| m.focused()))?
    });
    let shelf = shelf.expect("a shelf's cover");
    f.press(Key::Enter);
    assert!(
        matches!(f.l.screen, Screen::Game { .. }),
        "{:?}",
        f.l.screen
    );
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(shelf));
}

/// A phone's Home or All games, scrolled down with nothing but a pointer, and a cover that shows whole there.
fn phone_scrolled(all_games: bool) -> (Frames, Rect) {
    let mut f = if all_games {
        home_with_games(40)
    } else {
        let stores = ["steam", "epic", "gog", "xbox", "ubisoft", "ea"];
        let names: Vec<(String, &str)> = (0..24)
            .map(|n| (format!("Game {n:02}"), stores[n / 4]))
            .collect();
        let games: Vec<_> = names.iter().map(|(n, s)| (n.as_str(), *s, true)).collect();
        home_with_stores(&games)
    };
    f.l.ios = true;
    f.size = vec2(390.0, 844.0);
    f.settle();
    if all_games {
        f.l.open(Screen::AllGames);
        f.settle();
    }
    f.scroll_to_end();
    assert!(f.l.page_scrolled > 400.0, "{}", f.l.page_scrolled);
    let clear = frame::bar_end(&f.ctx) + 260.0..=frame::page_rect(&f.ctx).bottom() - 60.0;
    let name = f
        .placed
        .iter()
        .find(|(t, r, _)| t.starts_with("Game ") && clear.contains(&r.center().y))
        .map(|p| p.1)
        .expect("a cover");
    (f, name)
}

fn touch(finger: u64, phase: egui::TouchPhase, pos: Pos2) -> egui::Event {
    egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(finger),
        phase,
        pos,
        force: None,
    }
}

/// One finger from `from` to `to` in a few steps.
fn swipe(f: &mut Frames, from: Pos2, to: Pos2) {
    f.frame(vec![touch(1, egui::TouchPhase::Start, from)]);
    for step in 1..=4 {
        let at = from.lerp(to, step as f32 / 4.0);
        f.frame(vec![touch(1, egui::TouchPhase::Move, at)]);
    }
    f.frame(vec![touch(1, egui::TouchPhase::End, to)]);
    f.settle();
}

/// A tap moves no focus, which stays on the stage at the top: Back still returns to the cover tapped,
/// with the page where it was.
#[test]
fn back_from_a_tapped_game_leaves_the_page_where_it_was() {
    for (all_games, swiped) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut f, cover) = phone_scrolled(all_games);
        let page = f.l.screen;
        let was = f.l.page_scrolled;
        f.click_at(cover.center(), egui::PointerButton::Primary);
        assert!(matches!(f.l.screen, Screen::Game { .. }));
        if swiped {
            swipe(&mut f, pos2(4.0, 500.0), pos2(200.0, 520.0));
        } else {
            let back = back_rect(&f).expect("Back").center();
            f.click_at(back, egui::PointerButton::Primary);
        }
        for _ in 0..10 {
            f.settle();
        }
        assert_eq!(f.l.screen, page, "swiped {swiped}");
        assert!(
            (f.l.page_scrolled - was).abs() < 1.0,
            "{page:?}, swiped {swiped}: {was} to {}",
            f.l.page_scrolled
        );
    }
}

/// Only a swipe in from the left edge goes back, and only on an iPhone or iPad.
#[test]
fn only_a_swipe_from_the_left_edge_goes_back() {
    let (mut f, cover) = phone_scrolled(false);
    f.click_at(cover.center(), egui::PointerButton::Primary);
    let game = f.l.screen;
    assert!(matches!(game, Screen::Game { .. }));
    for (what, from, to) in [
        ("from the middle", pos2(150.0, 500.0), pos2(350.0, 500.0)),
        ("too short", pos2(4.0, 500.0), pos2(40.0, 500.0)),
        ("a scroll", pos2(4.0, 700.0), pos2(80.0, 300.0)),
    ] {
        swipe(&mut f, from, to);
        assert_eq!(f.l.screen, game, "{what}");
    }
    let (from, to) = (pos2(4.0, 500.0), pos2(200.0, 500.0));
    f.frame(vec![touch(1, egui::TouchPhase::Start, from)]);
    f.frame(vec![touch(2, egui::TouchPhase::Start, pos2(200.0, 300.0))]);
    f.frame(vec![touch(1, egui::TouchPhase::End, to)]);
    f.frame(vec![touch(2, egui::TouchPhase::End, to)]);
    assert_eq!(f.l.screen, game, "two fingers");
    let middle = pos2(200.0, 300.0);
    f.frame(vec![touch(2, egui::TouchPhase::Start, middle)]);
    swipe(&mut f, from, to);
    assert_eq!(f.l.screen, game, "the middle finger landed first");
    f.frame(vec![touch(2, egui::TouchPhase::Cancel, middle)]);
    f.l.ios = false;
    swipe(&mut f, from, to);
    assert_eq!(f.l.screen, game, "not an iPhone");
    f.l.ios = true;
    swipe(&mut f, from, to);
    assert_eq!(f.l.screen, Screen::Home);
}

/// In a section of the settings the swipe goes to their list, and from a PC's list on to the page before.
#[test]
fn a_swipe_in_a_settings_section_goes_back_to_the_list() {
    let (mut f, _) = phone_scrolled(false);
    let host = f.hosts.list[0].id;
    let (from, to) = (pos2(4.0, 500.0), pos2(200.0, 500.0));
    for screen in [Screen::Settings, Screen::HostSettings(host)] {
        f.l.go(Screen::Home);
        f.settle();
        f.l.go(screen);
        f.settle();
        f.l.settings_view.page_open = true;
        f.settle();
        assert!(f.l.section_over_list(), "{screen:?}");
        swipe(&mut f, from, to);
        assert_eq!(f.l.screen, screen);
        assert!(!f.l.settings_view.page_open, "{screen:?}: the list");
        swipe(&mut f, from, to);
        let then = match screen {
            Screen::Settings => Screen::Settings,
            _ => Screen::Home,
        };
        assert_eq!(f.l.screen, then, "from the list");
    }

    f.l.go(Screen::Home);
    f.l.open(Screen::HostSettings(host));
    f.l.show_settings_section("Controller");
    f.l.settings_view.page_linked = true;
    f.settle();
    assert!(f.l.section_over_list());
    swipe(&mut f, from, to);
    assert_eq!(f.l.screen, Screen::Home, "a link skips the list");
}

/// Covers arriving change nothing's place: a cover's slot is the same with art, without, and while
/// it is on its way.
#[test]
fn covers_arriving_move_nothing() {
    let mut f = home_with_games(4);
    let place = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "PCs")
            .map(|p| p.1.top())
    };
    let heading = |f: &Frames| {
        f.placed
            .iter()
            .filter(|(t, ..)| t == "Desk")
            .map(|p| p.1.top())
            .fold(0.0, f32::max)
    };
    let loading = (place(&f), heading(&f));
    let texture = f.ctx.load_texture(
        "art",
        egui::ColorImage::new([3, 4], vec![Color32::GRAY; 12]),
        egui::TextureOptions::LINEAR,
    );
    let pc = &mut f.hosts.list[0];
    for g in &mut Arc::make_mut(pc.native.library.as_mut().expect("a library")).games {
        Arc::make_mut(&mut pc.art).insert(g.app_id as i32, Art::Ready(texture.clone()));
    }
    f.settle();
    assert_eq!((place(&f), heading(&f)), loading, "art");
    let pc = &mut f.hosts.list[0];
    for g in &mut Arc::make_mut(pc.native.library.as_mut().expect("a library")).games {
        Arc::make_mut(&mut pc.art).insert(g.app_id as i32, Art::Missing);
    }
    f.settle();
    assert_eq!((place(&f), heading(&f)), loading, "tiles");
}

/// Hide on a card's menu takes the game off Home on this device; All games has it under Hidden,
/// where the same menu brings it back.
#[test]
fn a_game_hides_from_home_and_shows_again_from_all_games() {
    let mut f = home_with_stores(&[("Alpha", "steam", true), ("Beta", "steam", true)]);
    let card = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Beta" && r.center().y > 80.0)
        .map(|p| p.1)
        .expect("Beta's card");
    f.click_at(card.center(), egui::PointerButton::Secondary);
    let hide = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Hide game")
        .map(|p| p.1)
        .expect("Hide game in the menu");
    let commands = f.click_at(hide.center(), egui::PointerButton::Primary);
    let Some(Command::SetHidden {
        games,
        hidden: true,
    }) = commands
        .into_iter()
        .find(|c| matches!(c, Command::SetHidden { .. }))
    else {
        panic!("no SetHidden");
    };
    assert_eq!(games.len(), 1);
    assert_eq!(
        (games[0].host.as_str(), games[0].install_id.as_str()),
        ("Desk", "install-1")
    );
    assert!(crate::config::set_hidden(
        &mut f.l.hidden_games,
        games,
        true
    ));
    f.settle();
    assert!(f.no_dialog());
    assert!(!shows(&f, "Beta") && shows(&f, "Alpha"), "{:?}", f.drawn);

    f.l.go(Screen::AllGames);
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    assert!(shows(&f, "Hidden"), "{:?}", f.drawn);
    assert!(!shows(&f, "Beta"), "only under Hidden: {:?}", f.drawn);
    f.l.library_popover = None;
    f.l.library_filter = crate::console::LibraryFilter::Hidden;
    f.settle();
    assert!(shows(&f, "Beta") && !shows(&f, "Alpha"), "{:?}", f.drawn);
    let card = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Beta" && r.center().y > 80.0)
        .map(|p| p.1)
        .expect("Beta's card");
    f.click_at(card.center(), egui::PointerButton::Secondary);
    let show = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Show game")
        .map(|p| p.1)
        .expect("Show game in the menu");
    let commands = f.click_at(show.center(), egui::PointerButton::Primary);
    let Some(Command::SetHidden {
        games,
        hidden: false,
    }) = commands
        .into_iter()
        .find(|c| matches!(c, Command::SetHidden { .. }))
    else {
        panic!("no SetHidden");
    };
    assert!(crate::config::set_hidden(
        &mut f.l.hidden_games,
        games,
        false
    ));
    f.settle();
    assert!(f.l.hidden_games.is_empty());
    assert_eq!(
        f.l.library_filter,
        crate::console::LibraryFilter::All,
        "the empty Hidden chip gives way"
    );
    assert!(shows(&f, "Beta"), "{:?}", f.drawn);
}

/// Home has a shelf per store, largest first, that runs off the window's edge; the apps of no store come
/// last as Other apps. A shelf's heading opens all of its games.
#[test]
fn home_has_a_shelf_per_store_whose_heading_opens_it() {
    let mut f = store_mix();
    f.size = vec2(1280.0, 2400.0);
    f.settle();
    let shelf = |f: &Frames, name: &str| {
        f.placed
            .iter()
            .find(|(t, r, _)| t == name && r.center().y > 80.0)
            .map(|p| p.1.top())
            .expect(name)
    };
    // Largest first, ties by key; Epic, Battle.net and Xbox have their rows as Steam does.
    let order =
        ["Steam", "Battle.net", "Epic Games", "Xbox", "Other apps"].map(|name| shelf(&f, name));
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "rows in order: {order:?}"
    );
    f.size = vec2(1280.0, 720.0);
    f.settle();
    assert!(
        !shows(&f, "Steam 11"),
        "the rest wait past the window's edge"
    );
    let heading = Id::unique("heading:row:store:steam");
    let heading = f.ctx.read_response(heading).expect("Steam's heading").rect;
    f.click_at(heading.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.screen, Screen::AllGames);
    assert_eq!(
        f.l.library_filter,
        console::LibraryFilter::Store("steam".into())
    );
    assert!(
        shows(&f, "Steam 11") && !shows(&f, "Fortnite"),
        "only Steam's games: {:?}",
        f.drawn
    );
    // Back returns to Home.
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
}

/// A screen reader hears whose games a shelf's heading opens, which destination is the current one,
/// and a subpage's Back apart from the destination of the same name.
#[test]
fn screen_readers_hear_a_shelfs_store_the_current_destination_and_where_back_leads() {
    fn node<'a>(f: &'a Frames, label: &str) -> Option<&'a egui::accesskit::Node> {
        f.access
            .as_ref()?
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(label))
    }
    use egui::accesskit::Toggled;
    let mut f = store_mix();
    f.ctx.enable_accesskit();
    f.settle();
    assert!(
        node(&f, "All Steam games, 12").is_some(),
        "the heading names its store"
    );
    assert_eq!(
        node(&f, "Games").and_then(|n| n.toggled()),
        Some(Toggled::True),
        "Games is the current destination"
    );
    assert_eq!(
        node(&f, "PCs").and_then(|n| n.toggled()),
        Some(Toggled::False)
    );
    // A PC's library from the PCs list: Back leads to PCs and says so.
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Hosts);
    f.l.open(Screen::Apps(id));
    f.settle();
    assert!(
        node(&f, "Back to PCs").is_some(),
        "Back is not a second \"PCs\""
    );
    assert_eq!(
        node(&f, "Games").and_then(|n| n.toggled()),
        Some(Toggled::True),
        "a PC's games belong to Games"
    );
}

/// All games: clean floating `All platforms` inverted popover offers everything, Installed, each
/// store, and Other apps; choosing an option filters the grid and marks uninstalled covers.
#[test]
fn all_games_filters_by_store_and_by_what_is_installed() {
    let mut f = store_mix();
    f.l.open(Screen::AllGames);
    f.settle();
    assert!(
        shows(&f, "Alan Wake 2") && shows(&f, "Not installed"),
        "All shows what is not installed, marked: {:?}",
        f.drawn
    );
    let open_popover = |f: &mut Frames| {
        let trigger = f
            .ctx
            .read_response(Id::unique("all-games-platform-popover"))
            .expect("All platforms trigger")
            .rect;
        f.click_at(trigger.center(), egui::PointerButton::Primary);
        f.settle();
    };
    open_popover(&mut f);
    for name in [
        "All platforms",
        "Installed",
        "Steam",
        "Epic Games",
        "Battle.net",
        "Xbox",
        "Other apps",
    ] {
        assert!(shows(&f, name), "popover lists {name}: {:?}", f.drawn);
    }
    // Dismiss before cycling choices via click.
    f.press(Key::Escape);
    f.settle();
    for (name, shown, hidden) in [
        ("Xbox", "Halo Infinite", "Fortnite"),
        ("Battle.net", "Diablo IV", "Steam 00"),
        ("Epic Games", "Fortnite", "Halo Infinite"),
        ("Other apps", "Desktop", "Diablo IV"),
        ("Installed", "Fortnite", "Alan Wake 2"),
    ] {
        open_popover(&mut f);
        let at = f
            .placed
            .iter()
            .rev()
            .find(|(t, ..)| t == name)
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{name} option in popover: {:?}", f.drawn));
        f.click_at(at.center(), egui::PointerButton::Primary);
        f.settle();
        assert!(
            shows(&f, shown) && !shows(&f, hidden),
            "{name}: shows {shown}, not {hidden}: {:?}",
            f.drawn
        );
    }
    assert_eq!(f.l.library_filter, console::LibraryFilter::Installed);
    assert!(
        shows(&f, "Installed"),
        "active trigger reflects selected filter: {:?}",
        f.drawn
    );
}

/// Screenshot review: the focused first cover rises into the top of the scroll, and its ring was
/// cut there (in high contrast most). The grid leaves the room, on All games and a PC's library.
#[test]
fn a_risen_covers_ring_is_not_cut_at_the_top_of_the_grid() {
    for high in [false, true] {
        let mut store = store_mix();
        store.l.open(Screen::AllGames);
        let mut classic = Frames::with(
            record("Desk", true, true),
            Reach::Online,
            Some(answer(true, 0)),
            vec![game(7), game(9)],
        );
        let id = classic.hosts.list[0].id;
        classic.l.open(Screen::Apps(id));
        for (page, f) in [("All games", &mut store), ("library", &mut classic)] {
            f.l.settings.high_contrast = high;
            for _ in 0..5 {
                f.settle();
            }
            let cover = f
                .ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .expect("the first cover has focus")
                .rect;
            let color = if high {
                crate::theme::obsidian_ruby::HC_FOCUS_RING_COLOR
            } else {
                shade::FOCUS_RING_COLOR.get()
            };
            let mut rings = Vec::new();
            for clipped in &f.shapes {
                if let egui::Shape::Mesh(mesh) = &clipped.shape
                    && mesh.vertices.iter().any(|v| v.color == color)
                {
                    rings.push((mesh.calc_bounds(), clipped.clip_rect));
                }
            }
            let (ring, clip) = *rings
                .first()
                .unwrap_or_else(|| panic!("{page}, {high}: a ring"));
            assert!(
                ring.top() < cover.top() - design_tokens::FOCUS_GAP - 1.0,
                "{page}, {high}: the cover rose: {ring:?} for {cover:?}"
            );
            assert!(
                clip.contains_rect(ring),
                "{page}, {high}: the ring {ring:?} is cut by {clip:?}"
            );
        }
    }
}

/// With nothing installed the Installed option is omitted and Not installed is offered in the
/// platform popover, an active filter with zero matches says so, and an empty library has no chips.
#[test]
fn an_empty_filter_and_an_empty_library_say_so() {
    let mut f = home_with_stores(&[
        ("Halo Infinite", "microsoft", false),
        ("Diablo IV", "battlenet", false),
    ]);
    f.l.open(Screen::AllGames);
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    assert!(!shows(&f, "Installed"), "{:?}", f.drawn);
    assert!(shows(&f, "Not installed"), "{:?}", f.drawn);
    f.l.library_popover = None;
    f.l.library_filter = console::LibraryFilter::NotInstalled;
    f.l.library_query = "nomatch".into();
    f.settle();
    assert!(
        shows(&f, "No games match this filter.") && !shows(&f, "Halo Infinite"),
        "{:?}",
        f.drawn
    );
    let mut f = home_with_stores(&[]);
    f.l.open(Screen::AllGames);
    f.settle();
    assert!(
        shows(&f, "No games here yet. Add them on the PC, then refresh."),
        "{:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "All") && !shows(&f, "No games match this filter."),
        "no chips: {:?}",
        f.drawn
    );
}

/// An empty library offers the way to games: read it again on the PC that is up, wake the paired one that
/// sleeps, else go to the PCs.
#[test]
fn an_empty_library_offers_a_way_to_games() {
    let mut f = home_with_stores(&[]);
    f.l.open(Screen::AllGames);
    f.settle();
    let go = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Refresh")
        .map(|p| p.1)
        .unwrap_or_else(|| panic!("{:?}", f.drawn));
    let pc = f.hosts.list[0].id;
    let commands = f.click_at(go.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Refresh(id) if *id == pc))
    );
    assert!(f.l.screen == Screen::AllGames, "the page stays");
    let mut f = home_with_stores(&[]);
    f.hosts.list[0].reach = Reach::Offline;
    f.l.open(Screen::AllGames);
    f.settle();
    let wake = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Wake Desk")
        .map(|p| p.1)
        .unwrap_or_else(|| panic!("{:?}", f.drawn));
    let commands = f.click_at(wake.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(c, Command::Wake(_))));
    f.hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"wake_on_lan":false}"#).unwrap());
    f.settle();
    assert!(shows(&f, "Go to PCs") && !shows(&f, "Wake Desk"));
    assert!(click_text(&mut f, "Go to PCs").is_empty());
    assert_eq!(f.l.screen, Screen::Hosts);
}

/// Every shelf's heading opens its games, also when every row fits and no All tile shows, and the
/// first one ends in View. All games opens on the heading's own games, whatever chip was chosen last.
#[test]
fn home_opens_all_games_from_a_shelfs_heading_when_every_row_fits() {
    let mut f = home_with_stores(&[
        ("Portal", "steam", true),
        ("Celeste", "steam", true),
        ("Fortnite", "epic", true),
    ]);
    f.l.settings.home_group = HomeGroup::None;
    f.l.library_filter = console::LibraryFilter::Store("epic".into());
    f.settle();
    assert!(
        !f.drawn.iter().any(|t| t
            .strip_prefix("All ")
            .is_some_and(|n| n.parse::<usize>().is_ok())),
        "every row fits, no All tile: {:?}",
        f.drawn
    );
    let action = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Library")
        .map(|p| p.1)
        .expect("the shelf's heading");
    let view = at_id(&f, "home-view");
    assert!(
        action.right() <= view.left() && 1280.0 - view.right() < 80.0,
        "the heading, then View at the right edge: {action:?} {view:?}"
    );
    f.click_at(action.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.screen, Screen::AllGames);
    assert_eq!(f.l.library_filter, console::LibraryFilter::All);
    assert!(
        shows(&f, "Portal") && shows(&f, "Fortnite"),
        "{:?}",
        f.drawn
    );
    // An empty library offers no way to an empty page, and nothing to view.
    let mut f = home_with_stores(&[]);
    f.settle();
    assert!(
        f.ctx.read_response(Id::unique("home-view")).is_none() && !shows(&f, "Library"),
        "{:?}",
        f.drawn
    );
}

/// Home's View: a menu under its button whose rows step through the layout, grouping and card
/// size. Home changes behind it at once, the menu stays for the next try, and each choice is
/// saved; Escape closes it and gives focus back to the button.
#[test]
fn home_view_changes_layout_grouping_and_card_size_in_place() {
    let mut f = store_mix();
    let view = at_id(&f, "home-view");
    f.click_at(view.center(), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::HomeView), "the menu opens");
    for row in ["Layout", "Group by", "Card size", "Rows", "Store", "Medium"] {
        assert!(shows(&f, row), "{row}: {:?}", f.drawn);
    }
    // Rows by store: Steam's twelve run on past the window's edge.
    assert!(
        shows(&f, "Steam 01") && !shows(&f, "Steam 11"),
        "{:?}",
        f.drawn
    );
    let row = |f: &Frames, label: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == label)
            .map(|p| p.1)
            .expect(label)
    };
    let at = row(&f, "Layout");
    let commands = f.click_at(at.center(), egui::PointerButton::Primary);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "the choice is saved"
    );
    assert_eq!(f.l.settings.home_layout, HomeLayout::Grid);
    assert!(
        matches!(f.l.dialog, Dialog::HomeView),
        "the menu stays open"
    );
    assert!(
        shows(&f, "Grid"),
        "the row says the layout now: {:?}",
        f.drawn
    );
    // The grid shows every game of each part.
    f.size = vec2(1280.0, 2400.0);
    f.settle();
    assert!(shows(&f, "Steam 11"), "{:?}", f.drawn);
    assert!(
        shows(&f, "Battle.net"),
        "still a part per store: {:?}",
        f.drawn
    );

    // Group by: type. The games of every store in one part, the apps of no store in their own.
    let shelves = |f: &Frames| {
        f.placed
            .iter()
            .filter(|(t, r, _)| {
                r.center().y > 80.0
                    && [
                        "Steam",
                        "Battle.net",
                        "Epic Games",
                        "Xbox",
                        "Other apps",
                        "Library",
                        "Games",
                    ]
                    .contains(&t.as_str())
            })
            .map(|p| p.0.clone())
            .collect::<Vec<_>>()
    };
    let at = row(&f, "Group by");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_group, HomeGroup::Type);
    assert!(
        shows(&f, "Type"),
        "the row says the grouping now: {:?}",
        f.drawn
    );
    assert_eq!(shelves(&f), ["Games", "Other apps"], "{:?}", f.drawn);

    // Group by: installation, offered since a game is not installed. Then none.
    let at = row(&f, "Group by");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_group, HomeGroup::Installation);

    // Group by: none. One Library part, no store's.
    let at = row(&f, "Group by");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_group, HomeGroup::None);
    assert_eq!(shelves(&f), ["Library"], "{:?}", f.drawn);
    assert!(
        shows(&f, "Desktop") && shows(&f, "Fortnite"),
        "every game in it: {:?}",
        f.drawn
    );

    // Back to a part per store, where Steam's first line holds Steam's covers alone.
    let at = row(&f, "Group by");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_group, HomeGroup::Store);
    // Card size: Medium, then Large, then Small, fewer covers a line the larger they are.
    let covers_in_line = |f: &Frames| {
        let first = f
            .placed
            .iter()
            .find(|(t, ..)| t == "Steam 00")
            .map(|p| p.1)
            .expect("Steam 00");
        f.placed
            .iter()
            .filter(|(t, r, _)| t.starts_with("Steam ") && (r.top() - first.top()).abs() < 1.0)
            .count()
    };
    let medium = covers_in_line(&f);
    let at = row(&f, "Card size");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_card_size, CardSize::Large);
    let large = covers_in_line(&f);
    let at = row(&f, "Card size");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_card_size, CardSize::Small);
    let small = covers_in_line(&f);
    assert!(
        large < medium && medium < small,
        "large {large}, medium {medium}, small {small}"
    );

    // List: every game a line of its own, its store and when it was last played under the title.
    let at = row(&f, "Layout");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_layout, HomeLayout::List);
    assert!(shows(&f, "List"), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Card size"),
        "a list's lines have one size: {:?}",
        f.drawn
    );
    assert!(shows(&f, "Steam 11"), "{:?}", f.drawn);
    assert!(
        !f.drawn.iter().any(|t| t.to_lowercase().contains("played")),
        "no PC says when: nothing about playing {:?}",
        f.drawn
    );
    // What the PC says: Steam 00 played just now, Steam 01 never.
    let install = |f: &Frames, title: &str| {
        let library = f.hosts.list[0].native.library.as_ref().expect("a library");
        library
            .games
            .iter()
            .find(|g| g.title == title)
            .map(|g| g.install_id.clone())
            .expect(title)
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (played, never) = (install(&f, "Steam 00"), install(&f, "Steam 01"));
    f.hosts.list[0].native.last_played = Arc::new(std::collections::BTreeMap::from([
        (played, now),
        (never, 0),
    ]));
    f.settle();
    assert!(
        shows(&f, "Steam · Played today") && shows(&f, "Steam · Not played yet"),
        "{:?}",
        f.drawn
    );
    // The title beside the cover (the last of the two the line draws), each line under the one before.
    let title = |f: &Frames, name: &str| {
        f.placed
            .iter()
            .rev()
            .find(|(t, ..)| t == name)
            .map(|p| p.1)
            .expect(name)
    };
    let (first, second) = (title(&f, "Steam 00"), title(&f, "Steam 01"));
    assert!(
        second.top() > first.bottom() && (second.left() - first.left()).abs() < 1.0,
        "one under the other: {first:?} {second:?}"
    );
    // And round to Rows.
    let at = row(&f, "Layout");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_layout, HomeLayout::Rows);
    assert!(
        shows(&f, "Card size"),
        "back with the covers: {:?}",
        f.drawn
    );
    let at = row(&f, "Layout");
    f.click_at(at.center(), egui::PointerButton::Primary);
    assert_eq!(f.l.settings.home_layout, HomeLayout::Grid);

    f.press(Key::Escape);
    assert!(matches!(f.l.dialog, Dialog::None));
    // The hero grew with the window: View is where the taller page draws it now.
    let view = at_id(&f, "home-view");
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .map(|r| r.rect)
        .expect("focus");
    assert!(
        focused.contains_rect(view),
        "back on View: {focused:?} {view:?}"
    );
}

/// List: the pad's Down walks from line to line, and A on a line opens its game.
#[test]
fn home_list_lines_walk_with_the_pad_and_open_their_game() {
    let mut f = store_mix();
    f.l.settings.home_layout = HomeLayout::List;
    f.settle();
    let focused = |f: &Frames| {
        let rect = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)?;
        f.placed
            .iter()
            .rev()
            .find(|(t, at, _)| {
                t.starts_with("Steam ") && !t.contains('·') && rect.contains(at.center())
            })
            .map(|p| p.0.clone())
    };
    for _ in 0..8 {
        if focused(&f).as_deref() == Some("Steam 00") {
            break;
        }
        pad_press(&mut f, Key::ArrowDown);
    }
    assert_eq!(focused(&f).as_deref(), Some("Steam 00"), "{:?}", f.drawn);
    pad_press(&mut f, Key::ArrowDown);
    assert_eq!(focused(&f).as_deref(), Some("Steam 01"));
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(f.l.screen, Screen::Game { .. }),
        "{:?}",
        f.l.screen
    );
}

/// A focused cover's title that is cut short runs sideways after a pause, and only then.
#[test]
fn a_focused_cover_title_too_long_runs_sideways_after_a_pause() {
    assert_eq!(
        caption_offset(200.0, 150.0, false, true, 5.0),
        None,
        "not focused"
    );
    assert_eq!(
        caption_offset(200.0, 150.0, true, false, 5.0),
        None,
        "reduced motion"
    );
    assert_eq!(
        caption_offset(120.0, 150.0, true, true, 5.0),
        None,
        "it fits"
    );
    let (start, span) = caption_offset(200.0, 150.0, true, true, 0.5).unwrap();
    assert_eq!(start, 0.0, "the start stays a moment");
    assert!(span > 200.0, "the next copy follows after a gap");
    let (later, _) = caption_offset(200.0, 150.0, true, true, 3.0).unwrap();
    assert!(later > 0.0 && later <= span);
    // Two passes after the focus came, the title rests cut short: nothing runs on.
    let pass = 1.2 + span / 36.0;
    assert!(
        caption_offset(200.0, 150.0, true, true, f64::from(pass) + 0.5).is_some(),
        "the second pass"
    );
    assert_eq!(
        caption_offset(200.0, 150.0, true, true, f64::from(2.0 * pass) + 0.01),
        None,
        "done"
    );
    assert_eq!(caption_offset(200.0, 150.0, true, true, 1000.0), None);
}

/// While a PC's library is on its way, All games says so as Home does instead of calling the
/// library empty: the covers' places in glass, under the words.
#[test]
fn all_games_shows_the_library_loading_as_home_does() {
    let mut f = Frames::with(
        record("Desk", true, true),
        Reach::Online,
        Some(files::tests::native_answer()),
        Vec::new(),
    );
    f.l.go(Screen::Home);
    f.settle();
    assert!(shows(&f, "Loading the games…"), "Home: {:?}", f.drawn);
    assert!(
        !meshes_holding(&f.shapes, design_tokens::COVER_PLACEHOLDER).is_empty(),
        "Home holds the covers' places"
    );
    f.l.open(Screen::AllGames);
    f.settle();
    assert!(shows(&f, "Loading the games…"), "All games: {:?}", f.drawn);
    assert!(
        meshes_holding(&f.shapes, design_tokens::COVER_PLACEHOLDER).len() >= 2,
        "two lines of places"
    );
    assert!(
        !shows(
            &f,
            "No games to show yet. They appear here once a PC that shares its game library is online."
        ),
        "{:?}",
        f.drawn
    );
    f.l.hidden_devices.insert("Desk".into());
    f.settle();
    assert!(!shows(&f, "Loading the games…"));
    f.l.go(Screen::Home);
    f.settle();
    assert!(!shows(&f, "Loading the games…"));
}

/// The first game takes focus on arrival on All games, and ArrowUp moves cleanly to the header bar
/// controls above the grid.
#[test]
fn all_games_focuses_the_first_game_and_reaches_the_chips_above_it() {
    let mut f = store_mix();
    f.l.open(Screen::AllGames);
    f.settle();
    let focused = |f: &Frames| {
        f.ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)
            .expect("focus")
    };
    let first = focused(&f);
    assert!(
        first.top() > 120.0,
        "a game has focus, not a header control: {first:?}"
    );
    f.press(Key::ArrowUp);
    let above = focused(&f);
    assert!(
        above.bottom() < first.top(),
        "Up reaches the header controls above the grid: {above:?} vs {first:?}"
    );
}

/// An unknown store key is capitalized cleanly in the platform popover, and Installed appears or
/// disappears dynamically as game installation state changes.
#[test]
fn a_filter_chip_keeps_the_focus_when_the_installed_chip_comes_or_goes() {
    let mut f = home_with_stores(&[
        ("Portal", "steam", true),
        ("Celeste", "steam", false),
        ("Fortnite", "epic", true),
        ("Lone", "itchio", true),
    ]);
    f.l.open(Screen::AllGames);
    f.l.library_popover = Some(crate::ui::LibraryPopover::Platform);
    f.settle();
    assert!(shows(&f, "Itchio") && !shows(&f, "itchio"), "{:?}", f.drawn);
    assert!(shows(&f, "Installed"), "{:?}", f.drawn);
    // Celeste gets installed: the Installed option leaves the popover.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[1].installed = Some(true);
    f.settle();
    assert!(!shows(&f, "Installed"), "{:?}", f.drawn);
    // And it comes back when uninstalled again.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[1].installed =
        Some(false);
    f.settle();
    assert!(shows(&f, "Installed"), "{:?}", f.drawn);
}

/// Regression for Review Bug #4: an open popover traps Left/Right/Tab focus inside itself and
/// absorbs outside pointer clicks so clicking over a game card underneath ONLY dismisses the
/// popover and never opens the game.
#[test]
fn popover_traps_focus_and_absorbs_outside_click_over_game_card() {
    let mut f = store_mix();
    f.l.open(Screen::AllGames);
    f.settle();
    // Locate a cover well clear of the top-right popover (bottom-left of the grid).
    let card_rect = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Desktop" && r.top() > 140.0)
        .map(|p| p.1)
        .expect("Desktop cover on All games");
    // Open the platform popover.
    let trigger = f
        .ctx
        .read_response(Id::unique("all-games-platform-popover"))
        .expect("All platforms trigger")
        .rect;
    f.click_at(trigger.center(), egui::PointerButton::Primary);
    f.settle();
    assert_eq!(
        f.l.library_popover,
        Some(crate::ui::LibraryPopover::Platform)
    );
    // Left, Right, and Tab must NOT dismiss or escape focus to background covers.
    for key in [Key::ArrowLeft, Key::ArrowRight, Key::Tab] {
        f.press(key);
        f.settle();
        assert_eq!(
            f.l.library_popover,
            Some(crate::ui::LibraryPopover::Platform),
            "{key:?} kept popover open"
        );
        assert_eq!(f.l.screen, Screen::AllGames, "{key:?} stayed on All games");
    }
    // Clicking directly on a game card underneath absorbs the click and only dismisses the popover.
    f.click_at(card_rect.center(), egui::PointerButton::Primary);
    f.settle();
    assert_eq!(
        f.l.library_popover, None,
        "outside click dismissed the popover"
    );
    assert_eq!(
        f.l.screen,
        Screen::AllGames,
        "outside click must NOT click through to open the game card underneath"
    );
}

/// A held OK on a TV's remote waits only where the hints offer options, so a press elsewhere acts at
/// once.
#[test]
fn a_held_ok_has_options_to_open_on_a_cover_and_none_in_its_menu() {
    let mut f = store_mix();
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.settle();
    assert!(super::super::focus_has_options(&f.ctx), "a cover has focus");
    assert!(shows(&f, "OK") && shows(&f, "Options"), "{:?}", f.drawn);
    assert!(!shows(&f, "Enter") && !shows(&f, "F"), "{:?}", f.drawn);
    f.press(Key::F2);
    f.settle();
    assert!(!super::super::focus_has_options(&f.ctx), "its menu is open");
}

/// Help tells a remote's player how to open the Control Center with it: a held Back, or a short one
/// once Back is not sent to the PC.
#[test]
fn help_names_the_remotes_back_for_the_control_center() {
    let mut f = store_mix();
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(1920.0, 4000.0);
    f.l.go(Screen::Help);
    let mut held = Vec::new();
    for capture in [true, false] {
        f.l.settings.capture_system_keys = capture;
        f.settle();
        assert!(shows(&f, "Back"), "{:?}", f.drawn);
        held.push(f.drawn.iter().filter(|text| *text == "Hold").count());
    }
    assert_eq!(held[0], held[1] + 1, "{:?}", f.drawn);
}

/// A cover's menu opens with F2 (X) beside it, with a right-click at the pointer, and from its ⋮
/// under the dots; it lists the game's actions with Enter on what selecting the cover does, and
/// Escape gives focus back to the cover.
#[test]
fn a_cover_menu_opens_by_the_cover_and_gives_focus_back() {
    let mut f = store_mix();
    let cover = f.ctx.memory(|m| m.focused()).expect("a cover has focus");
    let rect = f.ctx.read_response(cover).unwrap().rect;
    f.press(Key::F2);
    assert!(
        matches!(
            f.l.dialog,
            Dialog::GameMenu {
                game: GameTarget::Library { .. },
                ..
            }
        ),
        "F2 opens the game's menu"
    );
    for row in [
        "Game details",
        "Add to favourites",
        "Open this when Nightjar starts",
        "Open library",
    ] {
        assert!(shows(&f, row), "{row}: {:?}", f.drawn);
    }
    assert!(shows(&f, "Enter"), "the row selecting does says Enter");
    let details = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Game details")
        .map(|p| p.1)
        .unwrap();
    assert!(
        details.left() > rect.right() || details.right() < rect.left(),
        "beside the cover, not over it: {details:?} by {rect:?}"
    );
    f.press(Key::Escape);
    assert!(f.no_dialog());
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(cover),
        "focus is back on the cover"
    );
    // A right-click opens it at the pointer.
    let at = rect.center();
    f.click_at(at, egui::PointerButton::Secondary);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    let details = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Game details")
        .map(|p| p.1)
        .unwrap();
    let menu = f
        .ctx
        .memory(|m| m.area_rect(Id::unique(("menu", "game-menu"))))
        .expect("visible menu");
    assert!(
        menu.contains_rect(details) && menu.expand(12.0).contains(at),
        "menu at the pointer: {menu:?} for {at:?}"
    );
    // A press outside closes it.
    f.click_at(Pos2::new(1200.0, 700.0), egui::PointerButton::Primary);
    assert!(f.no_dialog(), "a press outside closes the menu");
    // Enter on Game details opens the game's page.
    f.l.focused_key = None;
    f.l.restore_key = None;
    f.ctx.memory_mut(|m| m.request_focus(cover));
    f.settle();
    f.press(Key::F2);
    f.press(Key::Enter);
    assert!(
        matches!(f.l.screen, Screen::Game { .. }),
        "Game details opens the page"
    );
    // Inside All games, the game menu omits the redundant "Open library" row.
    f.l.open(Screen::AllGames);
    f.settle();
    f.press(Key::F2);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    assert!(shows(&f, "Game details"), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Open library"),
        "All games omits Open library: {:?}",
        f.drawn
    );
}

/// The page under a menu by its card stays as it is: not faded, and the pointer cannot reach it.
#[test]
fn a_menu_by_its_card_leaves_the_page_undimmed_and_out_of_reach() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    let (card, dots) = f.card_and_dots();
    f.click_at(dots.center(), egui::PointerButton::Primary);
    assert!(f.options_open());
    assert!(
        rects_filled(&f, Color32::from_black_alpha(150)).is_empty(),
        "no backdrop over the page"
    );
    let manage = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Manage PC")
        .map(|p| p.1)
        .unwrap();
    assert!(
        manage.left() < dots.right(),
        "by the dots: {manage:?} by {dots:?}"
    );
    f.click_at(manage.center(), egui::PointerButton::Primary);
    assert!(shows(&f, "Rename"), "{:?}", f.drawn);
    // A click on the card under the page closes the menu without starting anything.
    let commands = f.click_at(
        card.left_center() + vec2(20.0, 0.0),
        egui::PointerButton::Primary,
    );
    assert!(f.no_dialog(), "a press outside closes the menu");
    assert!(
        !commands.iter().any(|c| matches!(c, Command::OpenApps(_))),
        "and does not reach the card"
    );
}

/// Remove PC and Unpair come last, under a divider, in the error colour.
#[test]
fn destructive_options_come_last_in_red() {
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    let options = HostMenuPage::Manage.options(&f.hosts.list[0]);
    assert_eq!(
        &options[options.len() - 2..],
        [HostOption::Unpair, HostOption::Remove]
    );
    assert!(
        options[..options.len() - 2]
            .iter()
            .all(|o| !o.destructive())
    );
    f.press(Key::F2);
    assert!(!shows(&f, "Remove PC") && !shows(&f, "Unpair"));
    f.select_pc_option(HostOption::Manage);
    f.settle();
    let mut colours = Vec::new();
    for clipped in &f.shapes {
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, Color32)>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.fallback_color)),
                _ => {}
            }
        }
        walk(&clipped.shape, &mut colours);
    }
    for (name, red) in [("Remove PC", true), ("Unpair", true), ("Rename", false)] {
        let colour = colours
            .iter()
            .find(|(t, _)| t == name)
            .map(|c| c.1)
            .expect(name);
        assert_eq!(
            colour == *ERROR,
            red,
            "{name}: {colour:?}, expected error {:?}",
            *ERROR
        );
    }
}
