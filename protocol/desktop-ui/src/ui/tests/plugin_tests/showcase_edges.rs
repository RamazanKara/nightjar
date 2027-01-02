//! Edge-case coverage for Showcase's grid, cover Play, calm start, game facts and slim top:
//! empty/1/7/500 libraries, no favourites, search, missing art, offline PCs, unwind safety,
//! stale stage snapshots, long names in German/Polish/Vietnamese, window sizes and idle repaints.

use super::placing::{page, part};
use super::walking::{at, go, keys, rest};
use super::*;
use crate::config::Language;
use crate::ui::launch_scene::Failure;

fn in_grid(key: &str) -> bool {
    key.starts_with("row:library:game:")
}

fn showcase_with_games(count: u32, form: &str, size: [f32; 2]) -> Frames {
    let mut f = home_with_games(count);
    f.size = size.into();
    f.l.tv = form == "tv";
    f.l.ios = form == "phone";
    f.l.auto_zoom = Some(100);
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Use {
            choice: choice("showcase"),
        },
    );
    f.settle();
    f
}

/// Unwind safety: panicking inside `in_grid` or `KeptStart::draw` restores the active look.
#[test]
fn plugin_in_grid_and_kept_draw_restore_active_look_on_panic() {
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    let kept = f.l.kept_start().expect("Showcase keeps its start");
    let before = crate::theme::plugin::active().map(|p| p.covers);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        kept.draw(|| {
            assert!(crate::theme::plugin::active().is_some());
            crate::theme::plugin::in_grid(|| {
                panic!("simulated panic during draw");
            })
        });
    }));
    assert_eq!(crate::theme::plugin::active().map(|p| p.covers), before);
    // Clean up thread-local state so no other test inherits it.
    crate::theme::plugin::set(None);
    f.frame(Vec::new());
}

/// Visiting another game's page and navigating to All games must not leak its `before_start`
/// onto a different game's launch or failure screen.
#[test]
fn plugin_stale_before_start_is_cleared_across_screens_and_games() {
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", true);
    let game_a = f.l.before_start.as_ref().expect("game page before_start");
    assert!(game_a.page);
    let host_id = game_a.host;
    let app_a = game_a.app;
    f.l.go(Screen::AllGames);
    f.settle();
    assert!(f.l.before_start.is_none());

    let app_b = demo::FIRST_APP + 1;
    assert_ne!(app_a, app_b);
    let launch = ConnectingView {
        host_id,
        app_id: app_b as i32,
        host: f.hosts.list[0].record.name.clone(),
        app: "Another Game".into(),
        stage: "Starting the app on the PC".into(),
        notice: None,
        hint: None,
    };
    f.connecting = Some(launch.clone());
    rest(&mut f);
    assert!(part(&f, "launch-play").is_some());
    assert!(part(&f, "launch-cancel").is_some());

    f.connecting = None;
    f.l.connection_failed(
        launch,
        "The PC did not answer in time.".into(),
        None,
        Failure::Start,
    );
    rest(&mut f);
    assert!(part(&f, "launch-retry").is_some());
    assert!(part(&f, "launch-back").is_some());
}

/// Empty library, 1 game, 7 games, 500 games and no favourites never trap arrows or Back.
#[test]
fn plugin_showcase_handles_empty_small_and_500_game_libraries() {
    // Empty library.
    let mut f = showcase_with_games(0, "tv", [960., 540.]);
    f.press(Key::ArrowDown);
    f.press(Key::ArrowUp);
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);

    // 1 game, no favourites, never played.
    let mut f = showcase_with_games(1, "tv", [960., 540.]);
    assert_eq!(at(&f), "hero-play");
    go(&mut f, Key::ArrowDown, 3, in_grid);
    assert!(in_grid(&at(&f)), "1 game reachable: {}", at(&f));
    pad_press(&mut f, Key::Enter);
    assert!(f.l.pressed.cover.is_some());
    pad_press(&mut f, Key::Escape);
    assert!(f.l.pressed.cover.is_none());
    go(&mut f, Key::ArrowUp, 3, |k| k == "hero-play");
    assert_eq!(at(&f), "hero-play");

    // 7 games, no favourites.
    let mut f = showcase_with_games(7, "desktop", [1280., 800.]);
    go(&mut f, Key::ArrowDown, 3, in_grid);
    assert!(in_grid(&at(&f)), "7 games reachable: {}", at(&f));
    let first = at(&f);
    pad_press(&mut f, Key::ArrowRight);
    assert_ne!(at(&f), first);
    go(&mut f, Key::ArrowUp, 3, |k| k == "hero-play");
    assert_eq!(at(&f), "hero-play");

    // 500 games: arrows step through rows and return cleanly without panics or stalling.
    let mut f = showcase_with_games(500, "tv", [960., 540.]);
    go(&mut f, Key::ArrowDown, 3, in_grid);
    assert!(in_grid(&at(&f)), "500 games reachable: {}", at(&f));
    let row0 = at(&f);
    pad_press(&mut f, Key::ArrowDown);
    assert_ne!(at(&f), row0, "Down moves to row 1 in 500-game grid");
    pad_press(&mut f, Key::ArrowUp);
    assert_eq!(at(&f), row0, "Up returns to row 0");
}

/// Search open, missing artwork, offline PC and offline/failed starts all remain navigable and
/// return cleanly on Back.
#[test]
fn plugin_showcase_search_missing_art_and_offline_pc() {
    // Search open on All games from Showcase Home.
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    f.l.open(Screen::AllGames);
    f.l.search_open = true;
    f.l.search_pushed = true;
    f.l.library_query = "Space".into();
    f.settle();
    pad_press(&mut f, Key::Escape);
    f.settle();
    assert!(!f.l.search_open);
    assert_eq!(f.l.screen, Screen::Home);

    // Game without any artwork (both cover and wide hero missing).
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    let host = &mut f.hosts.list[0];
    Arc::make_mut(&mut host.art)
        .values_mut()
        .for_each(|art| *art = Art::Missing);
    Arc::make_mut(&mut host.hero_art)
        .values_mut()
        .for_each(|art| *art = Art::Missing);
    Arc::make_mut(&mut host.card_art.art)
        .values_mut()
        .for_each(|art| *art = Art::Missing);
    f.settle();
    assert!(part(&f, "hero-play").is_some());
    f.l.open(Screen::Game {
        host: f.hosts.list[0].id,
        app: demo::FIRST_APP + 3,
    });
    f.settle();
    assert!(part(&f, "game-play").is_some());

    // Offline PCs without Wake-on-LAN: second press on cover triggers a refresh check;
    // a non-installed game opens its game page instead.
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    for host in &mut f.hosts.list {
        host.reach = Reach::Offline;
        host.record.mac = None;
        host.info = None;
    }
    f.settle();
    go(&mut f, Key::ArrowDown, 4, in_grid);
    assert!(in_grid(&at(&f)), "offline grid reachable: {}", at(&f));
    pad_press(&mut f, Key::Enter);
    assert!(f.l.pressed.cover.is_some());
    let sent = f.press(Key::Enter);
    assert!(
        sent.iter().any(|c| matches!(c, Command::Refresh(_))),
        "second press on offline PC without WoL checks host"
    );
    pad_press(&mut f, Key::Escape);
    assert!(f.l.pressed.cover.is_none());

    // Non-installed game on an online PC: second press on cover opens the game's page.
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    for host in &mut f.hosts.list {
        if let Some(lib) = host.native.library.as_mut() {
            for game in &mut Arc::make_mut(lib).games {
                game.installed = Some(false);
                game.running = false;
            }
        }
    }
    f.settle();
    go(&mut f, Key::ArrowDown, 4, in_grid);
    assert!(in_grid(&at(&f)), "uninstalled grid reachable: {}", at(&f));
    pad_press(&mut f, Key::Enter);
    assert!(f.l.pressed.cover.is_some());
    pad_press(&mut f, Key::Enter);
    assert!(matches!(f.l.screen, Screen::Game { .. }));
    pad_press(&mut f, Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
}

/// Long names and the longest languages (German, Polish, Vietnamese) across key window sizes
/// keep screen-reader names intact and do not clip primary actions outside the window.
#[test]
fn plugin_showcase_long_names_longest_languages_and_window_sizes() {
    let long_title =
        "Chronicles of the Intergalactic Starlight Expedition: Definitive Collector's Edition";
    let windows: [(&str, [f32; 2], f32); 7] = [
        ("desktop", [1280., 720.], 1.0),
        ("desktop", [1920., 1080.], 1.0),
        ("desktop", [3840., 2160.], 2.0),
        ("desktop", [1000., 360.], 1.0),
        ("phone", [412., 915.], 2.0),
        ("phone", [844., 390.], 2.0),
        ("tv", [960., 540.], 2.0),
    ];
    for lang in [Language::German, Language::Polish, Language::Vietnamese] {
        for (form, size, ppp) in windows {
            let mut f = page(form, size, "showcase", "en", false);
            f.native_ppp = ppp;
            f.l.settings.language = lang;
            f.ctx.enable_accesskit();
            if let Some(lib) = f.hosts.list[0].native.library.as_mut() {
                for game in &mut Arc::make_mut(lib).games {
                    game.title = long_title.into();
                }
            }
            f.settle();
            let window = Rect::from_min_size(Pos2::ZERO, size.into());
            let play = part(&f, "hero-play").expect("hero-play drawn");
            assert!(
                window.contains_rect(play),
                "{lang:?} {form} {size:?}: play {play:?}"
            );
            let tree = f.access.as_ref().expect("accesskit tree");
            let label = tree
                .nodes
                .iter()
                .find(|(id, _)| *id == Id::unique("hero-play").accesskit_id())
                .and_then(|(_, n)| n.label());
            assert!(
                label.is_some_and(|s| !s.is_empty()),
                "{lang:?} {form} {size:?}: missing Play screen-reader name"
            );
        }
    }
}

/// Settled Showcase Home and Game pages schedule no extra work per frame while nothing moves.
#[test]
fn plugin_showcase_idle_frames_schedule_no_repaint() {
    for is_game in [false, true] {
        let mut f = keys("tv", [960., 540.], "showcase", "en", is_game);
        // Step through opening springs/fades (each spring caps dt at 1/15 s).
        for _ in 0..40 {
            f.frame(Vec::new());
        }
        // Only the check that a newly chosen look still runs after its first minute wakes the page, once.
        let start_check = |file: &str| {
            file.replace('\\', "/")
                .ends_with("desktop-ui/src/ui/plugins.rs")
        };
        let causes = f.ctx.repaint_causes();
        assert!(
            causes.iter().all(|cause| start_check(cause.file)),
            "game={is_game}: idle Showcase requested repaint: {causes:?}"
        );
    }
}
