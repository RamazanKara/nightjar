//! Responsive chrome, screen-reader labels, and destructive menu ordering tests.

use super::*;

#[test]
fn the_launcher_uses_a_static_canvas_without_sampling_game_art_on_navigation_or_resize() {
    let mut f = demo_frames(vec2(1280.0, 800.0));
    let host = f.hosts.list[0].id;
    for page in [
        Screen::Home,
        Screen::Game { host, app: 1001 },
        Screen::Hosts,
        Screen::Profiles,
        Screen::Settings,
        Screen::Controllers,
    ] {
        f.l.go(page);
        for (window, zoom) in [
            (vec2(1280.0, 800.0), 150),
            (vec2(960.0, 600.0), 100),
            (vec2(1920.0, 1080.0), 125),
        ] {
            f.l.settings.ui_zoom = zoom;
            f.size = window;
            f.settle();
            assert_eq!(canvas_fill(&f), *NIGHT, "{page:?} {window:?}");
            assert_eq!(glass::backdrop_of(&f.ctx), glass::Backdrop::default());
        }
    }
}

/// The PIN lock's own page stands on the stage as the launcher's pages do.
#[test]
fn the_pin_page_stands_on_the_stage() {
    let dir = std::env::temp_dir().join(format!("nightjar-pin-stage-{}", std::process::id()));
    for (window, zoom) in [
        (vec2(1280.0, 800.0), 150),
        (vec2(1280.0, 800.0), 100),
        (vec2(1100.0, 650.0), 100),
        (vec2(1920.0, 1080.0), 100),
    ] {
        for mode in [None, Some(crate::pin_lock::Mode::App)] {
            let mut f = four_pcs();
            f.l.settings.ui_zoom = zoom;
            f.size = window;
            f.l.pin = Some(crate::pin_ui::PinLock::demo_page(&dir, mode));
            f.settle();
            f.settle();
            let what = format!("the PIN page ({mode:?}) at {window:?}, {zoom} %");
            assert_eq!(canvas_fill(&f), *NIGHT, "{what}");
        }
    }
    std::fs::remove_dir_all(dir).ok();
}

/// A page on the stage paints nothing more at rest.
#[test]
fn a_page_on_the_stage_at_rest_asks_for_no_frames() {
    for page in [
        Screen::Hosts,
        Screen::Profiles,
        Screen::Settings,
        Screen::Help,
    ] {
        for (window, zoom) in [(vec2(1280.0, 800.0), 100), (vec2(1920.0, 1080.0), 100)] {
            let mut f = four_pcs();
            f.l.settings.ui_zoom = zoom;
            f.size = window;
            f.l.go(page);
            for _ in 0..12 {
                f.settle();
            }
            assert!(
                !f.ctx.has_requested_repaint(),
                "{page:?} at {window:?}, {zoom} % at rest asks for no frame"
            );
        }
    }
}

/// Home, All games, the game page and the Hide dialog each put the merged library together on
/// every pass they drew. It is kept for as long as what it is made from stays the same.
#[test]
fn the_pages_merge_the_library_once_and_again_when_it_changes() {
    let mut f = home_with_games(3);
    let merges = f.l.library.merges();
    assert!(merges > 0, "Home drew it");
    f.settle();
    f.l.go(Screen::AllGames);
    f.settle();
    f.l.go(Screen::Home);
    f.settle();
    assert_eq!(
        f.l.library.merges(),
        merges,
        "the same library on every one of these frames"
    );

    // What a PC says next shows on the next frame.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().expect("a library")).games[1].title =
        "Renamed".into();
    f.frame(Vec::new());
    assert_eq!(f.l.library.merges(), merges + 1);
    assert!(
        shows(&f, "Renamed") && !shows(&f, "Game 01"),
        "{:?}",
        f.drawn
    );
    f.frame(Vec::new());
    assert_eq!(f.l.library.merges(), merges + 1, "and is kept again");
    // So does a PC that went away, whose games can no longer be started.
    f.hosts.list[0].reach = Reach::Offline;
    f.frame(Vec::new());
    assert_eq!(f.l.library.merges(), merges + 2);
}

/// Only the covers a frame notes are safe from being given up for room: the ones it draws, wherever
/// on the page that is.
#[test]
fn a_frame_notes_the_covers_it_draws_or_needs_as_in_use() {
    let apps: Vec<_> = (1..=150)
        .map(|id| nightjar_policy::http::App {
            name: format!("App {id}"),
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
    let (first, last) = (cover_texture(&f, "first"), cover_texture(&f, "last"));
    Arc::make_mut(&mut f.hosts.list[0].art).insert(1, Art::Ready(first.clone()));
    Arc::make_mut(&mut f.hosts.list[0].art).insert(150, Art::Ready(last.clone()));
    f.l.go(Screen::Apps(id));
    f.settle();
    crate::hosts::covers_noted(&f.ctx);
    f.frame(Vec::new());
    let noted = crate::hosts::covers_noted(&f.ctx);
    assert!(noted.contains(&first.id()), "the card on screen");
    assert!(!noted.contains(&last.id()), "not the one far below it");

    // The running game is named in the page's head, without its cover.
    f.hosts.list[0].info = Some(answer(true, 150));
    f.frame(Vec::new());
    assert!(!crate::hosts::covers_noted(&f.ctx).contains(&last.id()));

    // The PCs page draws it on the PC's tile, and no card of the list.
    f.l.go(Screen::Hosts);
    f.settle();
    crate::hosts::covers_noted(&f.ctx);
    f.frame(Vec::new());
    let noted = crate::hosts::covers_noted(&f.ctx);
    assert!(noted.contains(&last.id()) && !noted.contains(&first.id()));
}

/// Evicted covers and saved tiles on clients with a disk cache can load while the PC is away.
#[test]
fn a_cover_given_up_for_room_is_asked_for_again_whether_its_pc_is_up_or_away() {
    let mut f = app_grid(3, 0);
    let id = f.hosts.list[0].id;
    let here = cover_texture(&f, "here");
    // Both were loaded, at the version their PC lists them with.
    assert!(
        f.hosts.list[0].begin_art(1, "").is_some() && f.hosts.list[0].begin_art(2, "").is_some()
    );
    Arc::make_mut(&mut f.hosts.list[0].art).insert(1, Art::Ready(here.clone()));
    Arc::make_mut(&mut f.hosts.list[0].art).insert(2, Art::Dropped);
    let asked = |f: &Frames| -> Vec<i32> {
        let view = View {
            hosts: &f.hosts,
            pads: &f.pads,
            connecting: None,
            waking: None,
        };
        let mut commands = Vec::new();
        let mut output = f.ctx.run_ui(egui::RawInput::default(), |ui| {
            for app in 1..=3 {
                super::covers::request_cover_unseen(ui, &view, id, app, &mut commands);
            }
        });
        output.textures_delta.clear();
        let apps = commands.into_iter().filter_map(|c| match c {
            Command::RequestArt { app, .. } => Some(app),
            _ => None,
        });
        apps.collect()
    };
    crate::hosts::covers_noted(&f.ctx);
    assert_eq!(
        asked(&f),
        [2, 3],
        "up: the one given up, and the one never loaded"
    );
    assert!(crate::hosts::covers_noted(&f.ctx).contains(&here.id()));
    f.hosts.list[0].reach = Reach::Offline;
    assert_eq!(asked(&f), [2], "away: the one its file brings back");
    assert!(
        crate::hosts::covers_noted(&f.ctx).contains(&here.id()),
        "a cover that is here is in use all the same"
    );
    // On its way, it is not asked for again.
    assert!(f.hosts.list[0].begin_art(2, "").is_some());
    assert_eq!(asked(&f), [0i32; 0]);

    let pc = &mut f.hosts.list[0];
    pc.set_classic_apps(Some(crate::config::ClassicApps::of(&[game(3)])));
    assert!(
        asked(&f).is_empty(),
        "a client without offline reads still waits for the PC"
    );
    f.hosts.list[0].offline_covers = true;
    assert_eq!(
        asked(&f),
        [3],
        "try the saved tile's file before reconnecting"
    );
    let pc = &mut f.hosts.list[0];
    assert_eq!(pc.begin_art(3, "").as_deref(), Some(""));
    Arc::make_mut(&mut pc.art).remove(&3); // ArtAway: no file
    assert!(asked(&f).is_empty(), "no disk lookup on every frame");
    f.hosts.list[0].reach = Reach::Online;
    assert_eq!(asked(&f), [3], "the PC can provide it now");
}

#[test]
fn offline_all_games_requests_only_visible_covers_at_their_saved_versions() {
    let mut f = app_grid(1, 0);
    let pc = &mut f.hosts.list[0];
    let apps: Vec<_> = (1..=150)
        .map(|id| nightjar_policy::http::App {
            name: format!("Game {id:03}"),
            art_version: format!("v{id}"),
            ..game(id)
        })
        .collect();
    pc.reach = Reach::Offline;
    pc.info = None;
    pc.apps = Apps::NotLoaded;
    pc.offline_covers = true;
    pc.set_classic_apps(Some(crate::config::ClassicApps::of(&apps)));
    f.l.go(Screen::AllGames);
    f.settle();
    let asked: Vec<_> = f
        .frame(Vec::new())
        .into_iter()
        .filter_map(|command| match command {
            Command::RequestArt { app, version, .. } => Some((app, version)),
            _ => None,
        })
        .collect();
    assert!(
        !asked.is_empty() && asked.len() < 100,
        "only the visible rows: {asked:?}"
    );
    assert!(
        asked
            .iter()
            .all(|(app, version)| version == &format!("v{app}"))
    );
}

/// Dropped covers show the same temporary state as a cover being loaded.
#[test]
fn a_dropped_cover_waits_for_reload() {
    let f = app_grid(1, 0);
    let draw = |art: Option<&Art>| {
        let mut drawn = Vec::new();
        let mut output = f.ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = super::covers::poster(
                ui,
                "app:1",
                Id::unique("dropped-poster"),
                "App 1",
                art,
                super::covers::Badge::None,
                false,
                super::covers::Caption::name(150.0),
                150.0,
            );
        });
        output.textures_delta.clear();
        for c in &output.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                drawn.push(t.galley.text().to_owned());
            } else if let egui::Shape::Vec(v) = &c.shape {
                for s in v {
                    if let egui::Shape::Text(t) = s {
                        drawn.push(t.galley.text().to_owned());
                    }
                }
            }
        }
        drawn
    };
    let dropped_drawn = draw(Some(&Art::Dropped));
    let loading_drawn = draw(Some(&Art::Loading));
    assert!(
        dropped_drawn.iter().any(|t| t == "App 1"),
        "named underneath, as a cover on its way is: {dropped_drawn:?}"
    );
    assert_eq!(dropped_drawn, loading_drawn);
}

/// Nothing draws a cover larger than the game page does, which is the size covers are kept for
/// (`hosts::COVER_POINTS`): a larger place would show one soft.
#[test]
fn no_page_draws_a_cover_larger_than_covers_are_kept_for() {
    let [w, h] = crate::hosts::COVER_POINTS;
    assert_eq!(h, w * 1.5, "two by three, as every cover is");
    assert!(
        stage::COVER_MOST <= h,
        "a stage's cover, the largest there is"
    );
    // A grid's covers fill their row: at the largest size the settings have, in every window, and grown
    // under the focus.
    let mut f = home_with_games(1);
    f.l.settings.home_card_size = crate::config::CardSize::Large;
    let grown = design_tokens::FOCUS_SCALE_COVER_TV.max(design_tokens::FOCUS_SCALE_COVER);
    for height in [480.0, 800.0, 1440.0, 2160.0] {
        for width in (320..3840).step_by(40) {
            f.size = vec2(width as f32, height);
            f.settle();
            let (left, right) = frame::margins(&f.ctx);
            let form = frame::Form::of(&f.ctx);
            let least = f.l.grid_cover(&f.ctx);
            let grid = super::covers::CoverGrid::of(form, f.size.x - left - right, least);
            assert!(grid.width * grown <= w, "{width} by {height}: {grid:?}");
        }
    }
}

/// From Play until the stream takes over, the scene covers the launcher: the game, its PC, the
/// stage and Cancel, which has the focus, and nothing of the page under it.
#[test]
fn a_start_under_way_covers_the_launcher_with_its_scene() {
    let (mut f, _) = launching();
    for words in [
        "Racing Game",
        "Living Room PC",
        "Checking network profile",
        "Cancel",
    ] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    assert!(!shows(&f, "PCs"), "the top bar is not drawn under it");
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("launch-cancel"))
    );
    let commands = f.press(Key::Enter);
    assert!(
        commands.iter().any(|c| matches!(c, Command::CancelConnect)),
        "A or Enter cancels"
    );
    let commands = f.press(Key::Escape);
    assert!(
        commands.iter().any(|c| matches!(c, Command::CancelConnect)),
        "so does B"
    );
}

/// A pre-launch VRR advisory appears inside the launch scene without blocking the launch or
/// moving focus off Cancel.
#[test]
fn a_launch_notice_renders_non_blockingly_without_stealing_cancel_focus() {
    let (mut f, mut launch) = launching();
    launch.notice = Some(
        "Steam Performance Overlay is off; set it to level 1 or higher for smooth VRR under Gamescope."
            .into(),
    );
    f.connecting = Some(launch);
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|t| t.contains("Steam Performance Overlay is off")),
        "launch notice must be rendered: {:?}",
        f.drawn
    );
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("launch-cancel"))
    );
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::CancelConnect)));
}

/// A failed start focuses Try again and offers secondary actions under Details.
#[test]
fn a_failed_start_offers_try_again_its_settings_and_a_network_test() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.start_failed(
        launch,
        "The PC did not answer.",
        Some(settings_line((1920, 1080, 60, 20_000))),
    );
    f.settle();
    for words in [
        "The stream could not start",
        "Racing Game · Living Room PC",
        "The PC did not answer.",
        "Try again",
        "Details",
        "Back",
    ] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    assert!(!shows(&f, "OK") && !shows(&f, "Stream settings") && !shows(&f, "Test the network"));
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("launch-retry"))
    );
    assert_eq!(
        f.l.message_shown().as_deref(),
        Some("The stream could not start: The PC did not answer."),
        "what --host reports"
    );
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::RetryLaunch)));
    assert!(f.no_dialog(), "the scene goes on with the new start");
}

#[test]
fn a_host_report_keeps_raw_details_off_the_focused_answer() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    let summary = "This PC is busy.";
    let detail = "Technical details: host_in_use.";
    let body = format!("{summary}\n\n{detail}");
    f.l.message("Could not start the app", body.clone());
    f.settle();
    assert!(shows(&f, summary) && !shows(&f, detail) && focus_shows(&f, "OK"));
    assert!(f.l.message_shown().unwrap().ends_with(&body));
    click_in_dialog(&mut f, "Details");
    f.settle();
    assert!(shows(&f, detail) && shows(&f, "Hide details"));
    click_in_dialog(&mut f, "Hide details");
    f.settle();
    assert!(!shows(&f, detail));
    click_in_dialog(&mut f, "OK");
    assert!(f.no_dialog());
}

#[test]
fn the_failed_starts_card_opens_settings_or_runs_the_test_or_goes_back() {
    let (mut f, launch) = launching();
    f.connecting = None;
    let open = |f: &mut Frames| {
        f.l.start_failed(
            launch.clone(),
            "The PC did not answer.",
            Some(settings_line((1920, 1080, 60, 20_000))),
        );
        f.settle();
        click_text(f, "Details");
        f.settle();
        for word in [
            "Stream settings",
            "1920 × 1080 at 60 fps, 20 Mbps",
            "Test the network",
        ] {
            assert!(shows(f, word), "{word}: {:?}", f.drawn);
        }
    };
    open(&mut f);
    let row = f
        .ctx
        .read_response(Id::unique("launch-test"))
        .expect("the test row")
        .rect;
    let commands = f.click_at(row.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::TestConnection))
    );
    assert!(
        matches!(f.l.dialog, Dialog::ConnectFailed { .. }),
        "the card stays for the answer"
    );
    let row = f
        .ctx
        .read_response(Id::unique("launch-settings"))
        .expect("the settings row")
        .rect;
    f.click_at(row.center(), egui::PointerButton::Primary);
    assert!(f.no_dialog());
    assert_eq!(f.l.screen, Screen::Settings);
    f.l.go(Screen::Hosts);
    open(&mut f);
    f.press(Key::Escape);
    assert!(f.no_dialog(), "B closes the card");
    assert_eq!(
        f.l.screen,
        Screen::Hosts,
        "and the page it was started from is there again"
    );
}

/// The card says what the test found, in the row that ran it.
#[test]
fn the_network_test_answers_in_its_row() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.start_failed(launch, "The PC did not answer.", None);
    let (tx, rx) = std::sync::mpsc::channel();
    if let Dialog::ConnectFailed { test, .. } = &mut f.l.dialog {
        *test = super::launch_scene::CardTest::Running(rx);
    }
    f.settle();
    click_text(&mut f, "Details");
    f.settle();
    assert!(!shows(&f, "Stream settings"), "no settings known, no row");
    tx.send(crate::conn_test::Outcome::Blocked).unwrap();
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|t| t.starts_with("Internet streaming may be blocked.")),
        "{:?}",
        f.drawn
    );
}

/// Settings' Connection test while it runs: its own title and stage (the calibration keeps
/// "Network test"), and Cancel, or B, stops it.
#[test]
fn the_connection_test_runs_under_its_own_name_until_cancelled() {
    let mut f = Frames::new(record("Den", true, false), Reach::Online);
    f.l.ask(Dialog::NetworkTest {
        stage: "Measuring ping, jitter and loss".into(),
        calibrate: false,
    });
    f.settle();
    assert!(
        shows(&f, "Connection test")
            && shows(&f, "Measuring ping, jitter and loss")
            && !shows(&f, "Network test"),
        "{:?}",
        f.drawn
    );
    let commands = f.press(Key::Escape);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::CancelNetworkTest))
    );
    assert!(f.no_dialog());
    f.l.ask(Dialog::NetworkTest {
        stage: "Preparing frame-shaped UDP probes".into(),
        calibrate: true,
    });
    f.settle();
    assert!(
        shows(&f, "Network test") && !shows(&f, "Connection test"),
        "{:?}",
        f.drawn
    );
    let commands = click_in_dialog(&mut f, "Cancel");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::CancelNetworkTest))
    );
    assert!(f.no_dialog());
}

/// Its result, as Android's: the delay line, then the speed or why it is missing; OK (focused)
/// closes it and Try again runs the test once more on the same PC.
#[test]
fn the_connection_test_result_shows_its_lines_and_runs_again() {
    use nightjar_policy::connection_test::Speed;
    let mut f = Frames::new(record("Den", true, false), Reach::Online);
    let host = f.hosts.list[0].id;
    let result = |speed| crate::network_test::Connection {
        latency_ms: Some(2.5),
        jitter_ms: Some(1.0),
        loss_percent: Some(25.0),
        speed,
    };
    f.l.ask(Dialog::ConnectionTest {
        host,
        result: result(Some(Speed::Measured {
            mbps: 312.4,
            link_mbps: 1000,
        })),
    });
    f.settle();
    // The verdict and its next step first; the numbers wait under Details.
    assert!(
        shows(&f, "Streaming will stutter") && shows(&f, "Details"),
        "{:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Ping 2.5 ms · Jitter 1.0 ms · Loss 25.0 %"),
        "{:?}",
        f.drawn
    );
    let commands = f.press(Key::Enter);
    assert!(
        f.no_dialog()
            && !commands
                .iter()
                .any(|c| matches!(c, Command::NetworkTest { .. })),
        "OK has the focus and only closes it"
    );
    f.l.ask(Dialog::ConnectionTest {
        host,
        result: result(Some(Speed::Measured {
            mbps: 312.4,
            link_mbps: 1000,
        })),
    });
    f.settle();
    click_in_dialog(&mut f, "Details");
    for line in [
        "Connection test",
        "Ping 2.5 ms · Jitter 1.0 ms · Loss 25.0 %",
        "Speed 312.4 Mbps · PC link 1000 Mbps",
        "OK",
        "Try again",
    ] {
        assert!(shows(&f, line), "{line}: {:?}", f.drawn);
    }
    f.l.dialog = Dialog::None;

    f.l.ask(Dialog::ConnectionTest {
        host,
        result: result(None),
    });
    f.settle();
    assert!(
        shows(&f, "Ping 2.5 ms · Jitter 1.0 ms · Loss 25.0 %")
            && !f.drawn.iter().any(|t| t.starts_with("Speed")),
        "a PC without a speed test: the delay alone: {:?}",
        f.drawn
    );
    let commands = click_in_dialog(&mut f, "Try again");
    assert!(commands.iter().any(|c| matches!(c, Command::NetworkTest { host: again, calibrate: false } if *again == host)), "{} commands", commands.len());
    assert!(f.no_dialog(), "the running test's dialog follows");

    f.l.ask(Dialog::ConnectionTest {
        host,
        result: result(Some(Speed::NoAnswer)),
    });
    f.settle();
    assert!(
        shows(&f, "Speed not measured: the PC didn’t answer"),
        "{:?}",
        f.drawn
    );
}
