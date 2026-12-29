//! Store filters, collections, demo-page layout, and narrow-window tab tests.

use super::*;

/// Run with `--release --lib pc_library_redraw -- --ignored --nocapture`.
/// Includes egui layout and tessellation, but no SDL renderer, network or display.
#[test]
#[ignore = "manual release timing for a PC with a large library"]
fn pc_library_redraw() {
    let mut f = home_with_games(1000);
    let host = &mut f.hosts.list[0];
    let games = &host.native.library.as_ref().unwrap().games;
    host.apps = Apps::Loaded(Arc::new(
        games
            .iter()
            .map(|g| nightjar_policy::http::App {
                uuid: g.install_id.clone(),
                name: g.title.clone(),
                ..game(g.app_id as i32)
            })
            .collect(),
    ));
    let last = games.last().unwrap();
    let hidden = crate::config::Favourite {
        host: host.record.unique_id.clone(),
        install_id: last.install_id.clone(),
        app_id: last.app_id,
        title: last.title.clone(),
    };
    f.l.go(Screen::Apps(host.id));
    for hidden_games in [vec![], vec![hidden]] {
        f.l.hidden_games = hidden_games;
        f.settle();
        let mut times = Vec::new();
        for i in 0..100 {
            let start = std::time::Instant::now();
            f.frame(vec![egui::Event::PointerMoved(egui::pos2(
                100.0 + i as f32,
                300.0,
            ))]);
            let shapes = std::mem::take(&mut f.shapes);
            std::hint::black_box(f.ctx.tessellate(shapes, f.ctx.pixels_per_point()));
            times.push(start.elapsed());
        }
        times.sort_unstable();
        eprintln!(
            "1000 games, {} hidden: median {:?}, p95 {:?}",
            f.l.hidden_games.len(),
            times[49],
            times[94]
        );
    }
}

#[test]
fn the_pin_screen_has_its_keys_in_the_window_delete_at_the_bottom_right() {
    let dir = std::env::temp_dir().join(format!("nightjar-pin-keys-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    for size in [vec2(1280.0, 720.0), vec2(720.0, 480.0)] {
        f.size = size;
        f.l.pin = Some(crate::pin_ui::PinLock::demo(&dir, false, "Desk"));
        f.settle();
        let read = read_out(&f);
        let at = |name: &str| {
            read.iter()
                .find(|(said, _)| said == name)
                .unwrap_or_else(|| panic!("{name} in {read:?}"))
                .1
        };
        let (zero, delete, confirm, one) = (at("0"), at("Delete"), at("Confirm"), at("1"));
        assert!(
            delete.x0 > zero.x0 && confirm.x0 < zero.x0,
            "Confirm, 0, Delete"
        );
        assert!(
            (delete.y0 - zero.y0).abs() < 1.0 && one.y0 < zero.y0,
            "the bottom row"
        );
        assert!(
            delete.y1 <= f64::from(size.y) && one.y0 >= 0.0,
            "all of the pad shows at {size:?}"
        );
        assert!(delete.x1 - delete.x0 > 44.0, "a key to hit at {size:?}");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn the_pin_page_takes_the_keys_and_escape_leaves_a_list_before_the_page() {
    let dir = std::env::temp_dir().join(format!("nightjar-pin-page-{}", std::process::id()));
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    f.l.pin = Some(crate::pin_ui::PinLock::demo_page(&dir, None));
    f.settle();
    let said: Vec<String> = read_out(&f).into_iter().map(|(said, _)| said).collect();
    assert!(
        said.iter().any(|s| s == "Set PIN") && said.iter().any(|s| s == "Back to Settings"),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|s| s == "Lock"),
        "with no PIN nothing is there to lock: {said:?}"
    );
    assert!(
        f.ctx.memory(|m| m.focused()).is_some(),
        "the page opens on its first action"
    );

    f.l.pin = Some(crate::pin_ui::PinLock::demo_page(
        &dir,
        Some(crate::pin_lock::Mode::App),
    ));
    f.settle();
    let said: Vec<String> = read_out(&f).into_iter().map(|(said, _)| said).collect();
    for name in ["Change PIN", "Remove PIN", "Lock", "Ask again after"] {
        assert!(said.iter().any(|s| s == name), "{name} in {said:?}");
    }
    // Change, Remove, then the list: by Tab alone.
    f.frame(vec![key(Key::Tab)]);
    f.frame(vec![key(Key::Tab)]);
    f.settle();
    f.frame(vec![key(Key::Enter)]);
    f.settle();
    assert!(egui::Popup::is_any_open(&f.ctx), "Enter opens the list");
    f.frame(vec![key(Key::Escape)]);
    f.settle();
    assert!(!egui::Popup::is_any_open(&f.ctx), "Escape closes the list");
    assert!(f.l.pin.as_ref().unwrap().up(), "and only the list");
    f.frame(vec![key(Key::Escape)]);
    f.settle();
    assert!(
        !f.l.pin.as_ref().unwrap().up(),
        "the next one leaves the page"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// The surfaces are flat and opaque: no dialog and no waking card blurs what is behind it, on any tier,
/// so nothing asks for the live chain. A dialog dims the page once and stands over its dim.
#[test]
fn nothing_blurs_the_page_and_a_dialog_dims_it_once() {
    use crate::live_glass::{Boundary, LIVE_BACKDROP, Tier};
    #[derive(Debug, PartialEq)]
    enum Painted {
        Boundary,
        Blur,
        Fill(Color32, Rect),
        Text(String),
    }
    fn walk(shape: &egui::Shape, out: &mut Vec<Painted>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Mesh(mesh) if mesh.texture_id == LIVE_BACKDROP => out.push(Painted::Blur),
            egui::Shape::Rect(rect) => out.push(Painted::Fill(rect.fill, rect.rect)),
            egui::Shape::Text(text) => out.push(Painted::Text(text.galley.text().to_owned())),
            egui::Shape::Callback(call)
                if (call.callback.as_ref() as &dyn std::any::Any).is::<Boundary>() =>
            {
                out.push(Painted::Boundary)
            }
            _ => {}
        }
    }
    for tier in [Tier::Live, Tier::Baked, Tier::Solid] {
        let mut f = Frames::new(record("PC", true, false), Reach::Online);
        crate::live_glass::set_tier(&f.ctx, tier);
        f.settle();
        let screen = Rect::from_min_size(Pos2::ZERO, f.size).shrink(1.0);
        let painted = |f: &Frames| {
            let mut out = Vec::new();
            f.shapes
                .iter()
                .for_each(|clipped| walk(&clipped.shape, &mut out));
            let blurs = out
                .iter()
                .any(|p| matches!(p, Painted::Boundary | Painted::Blur));
            assert!(!blurs, "{tier:?}: {out:?}");
            out
        };
        let dims = |p: &[Painted]| -> Vec<usize> {
            let dim = |p: &Painted| matches!(p, Painted::Fill(fill, rect) if *fill == super::widgets::dialog_scrim() && rect.contains_rect(screen));
            (0..p.len()).filter(|i| dim(&p[*i])).collect()
        };
        assert!(dims(&painted(&f)).is_empty(), "{tier:?}: no dialog, no dim");
        assert!(!f.ctx.has_requested_repaint(), "{tier:?}: at rest");
        f.l.add_host_dialog();
        // The dim fades in over a few frames; read it once it has.
        f.settle();
        f.settle();
        let p = painted(&f);
        let dim = dims(&p);
        assert_eq!(dim.len(), 1, "{tier:?}: one dim: {p:?}");
        let text = |p: &[Painted], says: &str| {
            p.iter()
                .any(|p| matches!(p, Painted::Text(text) if text == says))
        };
        assert!(
            text(&p[..dim[0]], "PC") && !text(&p[dim[0]..], "PC"),
            "{tier:?}: the page and the bar under it: {p:?}"
        );
        assert!(
            p[dim[0]..]
                .iter()
                .any(|p| matches!(p, Painted::Text(text) if !text.is_empty())),
            "{tier:?}: the dialog over it: {p:?}"
        );

        f.l.dialog = Dialog::None;
        f.settle();
        f.waking = Some(WakingView::new("PC"));
        f.frame(vec![]);
        painted(&f);
    }
}

#[test]
fn add_and_rename_say_what_a_field_takes_in_its_placeholder() {
    let mut f = Frames::new(record("Desk", true, false), Reach::Online);
    f.l.add_host_dialog();
    f.settle();
    assert!(
        shows(&f, "IP address or name (including Tailscale)"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(
            &f,
            "Start the streaming app on your PC and connect both devices to the same network."
        ),
        "{:?}",
        f.drawn
    );
    f.l.dialog = Dialog::Rename {
        host: f.hosts.list[0].id,
        text: String::new(),
    };
    f.settle();
    assert!(
        shows(&f, "Desk"),
        "the name an empty field leaves: {:?}",
        f.drawn
    );
    assert!(
        f.drawn.iter().all(|t| !t.trim_end().ends_with('.')),
        "no sentence: {:?}",
        f.drawn
    );
}

#[test]
fn a_pin_screen_counts_digits_and_never_says_one() {
    let dir = std::env::temp_dir().join(format!("nightjar-pin-said-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    f.l.pin = Some(crate::pin_ui::PinLock::demo(&dir, false, "Desk"));
    f.settle();
    f.frame(vec![egui::Event::Key {
        key: Key::Num7,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    f.settle();
    let said: Vec<String> = read_out(&f).into_iter().map(|(said, _)| said).collect();
    assert!(
        said.iter().any(|s| s == "1 of 4 digits entered"),
        "{said:?}"
    );
    assert!(
        f.placed.iter().all(|(text, ..)| !text.contains('*')),
        "a dot, no character, in a slot"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_dialogs_buttons_sit_right_under_it_in_a_short_window() {
    let mut f = approving_frames(true);
    f.size = vec2(853.0, 480.0);
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.settle();
    let at = |text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1)
            .unwrap_or_else(|| panic!("{text}"))
    };
    assert!(
        at("Cancel").top() - at("0").bottom() < 60.0,
        "no empty row above the buttons: {:?} under {:?}",
        at("Cancel"),
        at("0")
    );
    assert!(at("Cancel").bottom() < 480.0, "in the window");
}

/// F, as on any card, opens a found PC's options from Pair, and the hints call Pair by its name.
#[test]
fn f_on_a_found_card_opens_its_options() {
    let mut found =
        Hosts::without_discovery(vec![record("Game Room", false, false)], Arc::new(|| {}));
    found.discovering = true;
    found.list[0].reach = Reach::Online;
    let mut f = first_run_frames(Vec::new());
    f.hosts = found;
    f.l.go(Screen::Hosts);
    f.settle();
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.settle();
    let count = |f: &Frames, word: &str| f.placed.iter().filter(|(t, ..)| t == word).count();
    assert_eq!(
        count(&f, "Pair"),
        2,
        "the button and the hint: {:?}",
        f.placed
    );
    assert_eq!(count(&f, "Open"), 0, "{:?}", f.placed);
    f.press(Key::F);
    assert!(matches!(f.l.dialog, Dialog::HostOptions { .. }));
}

/// The hint names what Go does: Play or Resume on the hero's button and the game page's, Add to
/// favourites on the page's star, and Open only on what opens.
#[test]
fn the_go_hint_names_what_the_control_does() {
    let tab_until = |f: &mut Frames, word: &str, go: &str| {
        let hint = |f: &Frames| f.placed.iter().filter(|(t, ..)| t == go).count();
        for _ in 0..20 {
            let focused = f
                .ctx
                .memory(|m| m.focused())
                .and_then(|i| f.ctx.read_response(i))
                .map(|r| r.rect);
            let on = f
                .placed
                .iter()
                .any(|(t, r, _)| t == word && focused.is_some_and(|at| at.contains(r.center())));
            if on && f.placed.iter().any(|(t, ..)| t == "Options") {
                let open = f.placed.iter().filter(|(t, ..)| t == "Open").count();
                assert_eq!(open, 0, "{word} is no Open: {:?}", f.placed);
                assert!(hint(f) >= 2, "{word} and the hint {go}: {:?}", f.placed);
                return;
            }
            f.press(Key::Tab);
            f.settle();
        }
        panic!("Tab never reached {word}: {:?}", f.placed);
    };
    let mut f = home_with_games(1);
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.settle();
    tab_until(&mut f, "Play", "Play");
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    tab_until(&mut f, "Play", "Play");
    // The star beside it: its hint says which way it turns.
    f.press(Key::Tab);
    f.settle();
    let star = Id::unique("game-star");
    assert!(f.ctx.memory(|m| m.has_focus(star)), "Tab reaches the star");
    assert!(
        f.placed.iter().any(|(t, ..)| t == "Add to favourites"),
        "its hint: {:?}",
        f.placed
    );
    // A running game of this device's (serverinfo names it to its owner): Resume, and its Quit
    // game by its name.
    Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games[0].running = true;
    f.hosts.list[0].info.as_mut().unwrap().current_game = 1000;
    f.settle();
    tab_until(&mut f, "Resume", "Resume");
    f.l.go(Screen::Home);
    f.settle();
    tab_until(&mut f, "Resume", "Resume");
    f.press(Key::Tab);
    assert!(f.ctx.memory(|m| m.has_focus(Id::unique("hero-options"))));
    assert!(shows(&f, "Options"));
    f.press(Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    let quit = last_text_at(&f, "Quit game");
    let commands = f.click_at(quit, egui::PointerButton::Primary);
    assert!(
        !commands.iter().any(|c| matches!(
            c,
            Command::CloseGame(_)
                | Command::QuitApp { .. }
                | Command::QuitAndLaunch { .. }
                | Command::Launch { .. }
        )),
        "Quit must first ask for confirmation"
    );
    assert!(matches!(
        f.l.dialog,
        Dialog::ConfirmClose { .. } | Dialog::ConfirmQuit { .. }
    ));
}

/// A key cap and a word for what has focus, for the device in the hand; nothing for a mouse.
#[test]
fn the_button_hints_follow_the_last_input() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![game(1)],
    );
    f.l.go(Screen::Hosts);
    f.settle();
    f.press(Key::Tab);
    f.settle();
    let says = |f: &Frames, word: &str| f.placed.iter().any(|(t, ..)| t == word);
    assert!(
        !says(&f, "Options"),
        "no hints before the last input is known: {:?}",
        f.placed
    );
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    for _ in 0..12 {
        if says(&f, "Options") {
            break;
        }
        f.press(Key::Tab);
        f.settle();
    }
    assert!(
        says(&f, "Options"),
        "a card with options takes focus by Tab: {:?}",
        f.placed
    );
    let go = if cfg!(target_os = "macos") {
        "Return"
    } else {
        "Enter"
    };
    assert!(
        says(&f, "F") && says(&f, go),
        "the keyboard's caps: {:?}",
        f.placed
    );
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::PlayStation);
    f.settle();
    assert!(
        says(&f, "Options") && !says(&f, go),
        "a pad's own labels: {:?}",
        f.placed
    );
    f.l.input_source = crate::input_source::InputSource::None;
    f.settle();
    assert!(!says(&f, "Options"), "none for a mouse");
}

/// A game the PC runs that is not on its list still resumes and quits, as any other.
#[test]
fn a_running_game_with_no_list_entry_offers_the_same_choices() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 77)),
        vec![game(1)],
    );
    f.settle();
    let host = &f.hosts.list[0];
    assert_eq!(host.running_app(), Some(77));
    let options = dialogs::host_options(host);
    assert!(
        options.contains(&HostOption::Resume) && options.contains(&HostOption::QuitApp),
        "{options:?}"
    );
}

/// The Resume a game with no list entry offers: what it sends reaches the stream start as a resume
/// of the running session, whatever the state of the list, and the PC's read still matches it.
#[test]
fn resuming_a_running_game_with_no_list_entry_reaches_the_stream_start() {
    let lists = [
        Apps::Loaded(Arc::new(vec![game(1)])),
        Apps::NotLoaded,
        Apps::Failed("no".into()),
    ];
    for list in lists {
        let mut f = Frames::with(
            record("Den", true, true),
            Reach::Online,
            Some(answer(true, 77)),
            vec![game(1)],
        );
        f.settle();
        f.hosts.list[0].apps = list;
        let mut commands = Vec::new();
        let asked =
            f.l.choose_host_option(&f.hosts.list[0], HostOption::Resume, &mut commands);
        assert!(asked.is_none());
        let (app, resume) = match commands[..] {
            [Command::Launch { app, resume, .. }] => (app, resume),
            _ => panic!("one launch"),
        };
        assert!((app, resume) == (77, true));
        let crate::hosts::LaunchApp::Ready(started) =
            crate::hosts::launch_target(&f.hosts.list[0], app, resume)
        else {
            panic!("the resume stops short of the stream start");
        };
        assert!(started.id == 77 && started.control == nightjar_policy::http::AppControl::None);
        assert!(
            started.matches_running_app(f.hosts.list[0].running_app().unwrap(), None),
            "the start's own check"
        );
    }
}

/// Try again on a failed list reads as a read, not as "no apps": only the empty page's own Refresh
/// holds that page, and it goes when the list has answered, empty or not.
#[test]
fn try_again_on_a_failed_list_does_not_say_no_apps() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        Vec::new(),
    );
    let id = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Failed("The PC did not answer".into());
    f.l.go(Screen::Apps(id));
    f.settle();
    assert!(
        f.press(Key::Enter)
            .iter()
            .any(|c| matches!(c, Command::Refresh(_))),
        "Try again has the focus"
    );
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    assert!(!shows(&f, "No apps shared yet"), "{:?}", f.drawn);
    // The empty page's Refresh, answered empty, then read by something else.
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    f.l.refocus();
    f.settle();
    // The launcher reads it before the next frame, as main does with the command.
    assert!(
        f.frame(tap_key(Key::Enter).to_vec())
            .iter()
            .any(|c| matches!(c, Command::Refresh(_)))
    );
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    assert!(
        shows(&f, "No apps shared yet"),
        "held while it reads: {:?}",
        f.drawn
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    f.settle();
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    assert!(
        !shows(&f, "No apps shared yet"),
        "the answer ended it: {:?}",
        f.drawn
    );
}

/// The smallest window holds the hero's whole row when Try again joins it: Play (or Resume) and
/// Try again as its one quiet action.
#[test]
fn try_again_leaves_homes_row_in_the_smallest_window() {
    for running in [0, 1000] {
        let mut f = home_with_games(1);
        f.hosts.list[0].info = Some(answer(true, running));
        f.size = vec2(720.0, 490.0);
        f.settle();
        f.hosts.list[0].apps = Apps::Failed("The PC did not answer".into());
        f.l.refocus();
        f.settle();
        // The star is a round button with no words: its place is its response's.
        let words = |f: &Frames| -> Vec<Rect> {
            let mut row: Vec<Rect> = ["Resume", "Play", "Try again", "Quit game"]
                .iter()
                .filter_map(|w| f.placed.iter().find(|(t, ..)| t == w).map(|p| p.1))
                .collect();
            row.extend(f.ctx.read_response(Id::unique("hero-star")).map(|r| r.rect));
            row.sort_by(|a, b| a.left().total_cmp(&b.left()));
            row
        };
        let row = words(&f);
        assert_eq!(row.len(), 2, "running {running}: {:?}", f.drawn);
        assert!(
            row.iter().all(|r| r.right() <= f.size.x),
            "running {running}: {row:?} in {:?}",
            f.size
        );
        assert!(
            row.windows(2).all(|w| w[0].right() < w[1].left()),
            "running {running}: {row:?}"
        );
    }
}

/// Home's hero says what stops Play, as the game's page does, offers Try again and comes back from it.
#[test]
fn homes_play_says_what_stops_it_and_recovers() {
    let entry = nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    };
    type Case = (fn() -> Apps, &'static str);
    let cases: [Case; 2] = [
        (
            || Apps::Failed("The PC did not answer".into()),
            "The app list could not be loaded. The PC did not answer",
        ),
        (
            || Apps::Loaded(Arc::new(vec![game(77)])),
            "The PC’s app list has no entry for this game.",
        ),
    ];
    for (list, why) in cases {
        for screen in ["Home", "Game"] {
            let mut f = home_with_games(1);
            let pc = f.hosts.list[0].id;
            if screen == "Game" {
                f.l.go(Screen::Game {
                    host: pc,
                    app: 1000,
                });
            }
            f.settle();
            f.hosts.list[0].apps = list();
            f.l.refocus();
            f.settle();
            assert!(shows(&f, why), "{screen}: {:?}", f.drawn);
            let at =
                |f: &Frames, text: &str| f.placed.iter().find(|(t, ..)| t == text).map(|p| p.1);
            let retry = at(&f, "Try again").unwrap_or_else(|| panic!("{screen}: {:?}", f.drawn));
            assert!(
                at(&f, why).unwrap().bottom() <= at(&f, "Play").unwrap().top() + 1.0,
                "{screen}: above the buttons"
            );
            // Its tile says the name too, in smaller letters.
            let title = f
                .placed
                .iter()
                .filter(|(t, ..)| t == "Game 00")
                .map(|p| p.1)
                .max_by(|a, b| a.height().total_cmp(&b.height()))
                .expect("the title");
            assert!(
                title.bottom() <= at(&f, why).unwrap().top(),
                "{screen}: under the title: {title:?}"
            );
            // The press reads the list again, also one that came without the game.
            let commands = f.click_at(retry.center(), egui::PointerButton::Primary);
            assert!(
                commands
                    .iter()
                    .any(|c| matches!(c, Command::ReadAppsAgain(host) if *host == pc)),
                "{screen}"
            );
            f.hosts.list[0].apps = Apps::Loading;
            f.settle();
            assert!(
                !shows(&f, why) && !shows(&f, "Try again"),
                "{screen}: {:?}",
                f.drawn
            );
            f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![entry.clone()]));
            f.settle();
            let play = at(&f, "Play").expect("Play");
            let commands = f.click_at(play.center(), egui::PointerButton::Primary);
            assert!(
                commands
                    .iter()
                    .any(|c| matches!(c, Command::Launch { app: 1000, .. })),
                "{screen}: it plays again"
            );
        }
    }
}

/// A dialog over All games holds the search field too: neither a click nor typing reaches it.
#[test]
fn the_search_field_takes_nothing_under_a_dialog() {
    let mut f = home_with_games(3);
    f.l.go(Screen::AllGames);
    f.settle();
    f.l.open_search();
    f.settle();
    let stage_id = egui::Id::unique(crate::ui::search::FIELD);
    let field = f
        .ctx
        .read_response(stage_id)
        .expect("the stage search field")
        .rect;
    f.frame(vec![egui::Event::Text("a".into())]);
    assert_eq!(
        f.l.library_query, "a",
        "the field has the keys while nothing covers it"
    );
    f.l.add_host_dialog();
    f.settle();
    f.frame(vec![egui::Event::Text("b".into())]);
    assert!(
        f.l.library_query == "a",
        "typing under a dialog: {}",
        f.l.library_query
    );
    f.click_at(field.center(), egui::PointerButton::Primary);
    f.settle();
    f.ctx.memory_mut(|m| m.request_focus(stage_id));
    f.frame(Vec::new());
    f.frame(vec![egui::Event::Text("c".into())]);
    assert!(
        f.l.library_query == "a",
        "a click, then typing, under a dialog: {}",
        f.l.library_query
    );
    assert!(matches!(&f.l.dialog, Dialog::AddHost { .. }));
    // A dialog with no field of its own, and the same click and keys.
    f.l.dialog = Dialog::None;
    f.settle();
    f.l.message("Title", "Words".to_owned());
    f.settle();
    f.click_at(field.center(), egui::PointerButton::Primary);
    f.settle();
    f.frame(vec![egui::Event::Text("d".into())]);
    assert!(
        f.l.library_query == "a",
        "under a message: {}",
        f.l.library_query
    );
}

/// Enter on an empty field closes the search and stays on the page: opened again, Escape ends the
/// search there too, and does not leave for where the first search came from.
#[test]
fn reopening_the_search_and_escaping_stays_on_the_page() {
    let mut f = home_with_games(3);
    f.l.go(Screen::Home);
    f.settle();
    f.l.open_search();
    f.settle();
    assert_eq!(f.l.screen, Screen::AllGames);
    f.press(Key::Enter);
    assert!(!f.l.search_open);
    f.l.open_search();
    f.settle();
    f.press(Key::Escape);
    assert!(!f.l.search_open);
    assert_eq!(
        f.l.screen,
        Screen::AllGames,
        "one Escape ends the search, it does not leave"
    );
}

/// Picking the PC whose page is open adds no screen for Back to walk through.
#[test]
fn opening_the_page_already_open_adds_no_back_press() {
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![game(1)],
    );
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Home);
    f.l.open(Screen::Apps(id));
    f.settle();
    let depth = f.l.trail.len();
    let picked = f.l.pc_action(&f.hosts.list[0]).command(id);
    assert!(
        matches!(picked, Command::OpenApps(host) if host == id),
        "what the sheet's row sends"
    );
    f.l.open(Screen::Apps(id));
    assert_eq!(f.l.trail.len(), depth);
}

/// The details page keeps what the PC's card used to say: its address and its GPU, also on a host
/// with no web UI to carry the address.
#[test]
fn the_details_page_shows_the_address_and_the_gpu() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    f.hosts.list[0].record.address = "192.0.2.7".into();
    f.hosts.list[0].info.as_mut().expect("the answer").gpu_type = Some("RX 7900 XT".into());
    f.settle();
    assert!(
        shows(&f, "192.0.2.7") && shows(&f, "RX 7900 XT"),
        "{:?}",
        f.drawn
    );
    f.hosts.list[0].info.as_mut().expect("the answer").gpu_type = None;
    f.settle();
    assert!(
        shows(&f, "192.0.2.7") && !shows(&f, "GPU"),
        "no empty line: {:?}",
        f.drawn
    );
}

/// A PC library shows text beside its toolbar icons where it fits. Refresh keeps
/// keyboard focus while reading, and leaves room for the running game's actions.
#[test]
fn a_list_has_a_round_refresh_on_narrow_screens_and_a_labeled_refresh_on_wide_screens() {
    let tool = |f: &Frames| {
        f.ctx
            .memory(|m| m.focused())
            .filter(|id| *id != Id::unique("back"))
            .and_then(|i| f.ctx.read_response(i))
            .map(|r| r.rect)
            .filter(|r| {
                r.center().y >= frame::page_top(&f.ctx) && r.width() >= 48.0 && r.height() == 48.0
            })
    };
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![game(7)],
    );
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    f.settle();
    assert!(shows(&f, "Refresh"));
    let mut tabs = 0;
    while tool(&f).is_none() {
        f.press(Key::Tab);
        tabs += 1;
        assert!(tabs < 12, "Tab reaches it");
    }
    // Refresh comes first, View ends the row as on All games.
    let at = tool(&f).expect("Refresh");
    f.press(Key::Tab);
    let sort = tool(&f).expect("View");
    assert_eq!(
        f.ctx
            .read_response(Id::unique(("apps-view", id)))
            .unwrap()
            .rect,
        sort
    );
    assert_eq!(
        f.ctx
            .read_response(Id::unique(("apps-refresh", id)))
            .unwrap()
            .rect,
        at
    );
    assert!(sort.width() == sort.height() && at.width() > at.height());
    assert!(at.right() < sort.left(), "{sort:?} {at:?}");
    assert!(
        sort.right() > f.size.x - 60.0 && sort.top() < 200.0,
        "the head's right: {sort:?}"
    );
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("apps-refresh", id))));
    f.settle();
    assert!(
        f.press(Key::Enter)
            .iter()
            .any(|c| matches!(c, Command::Refresh(host) if *host == id))
    );
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    assert_eq!(library::head_refresh(&f.hosts.list[0], None), Some(true));
    assert_eq!(tool(&f), Some(at), "it keeps the focus while it spins");
    assert!(
        !f.press(Key::Enter)
            .iter()
            .any(|c| matches!(c, Command::Refresh(_))),
        "one read at a time"
    );
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(7)]));
    f.settle();
    assert_eq!(tool(&f), Some(at));
    assert_eq!(library::head_refresh(&f.hosts.list[0], None), Some(false));
    // Beside what a running game offers.
    f.hosts.list[0].info = Some(answer(true, 7));
    f.settle();
    let quit = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Quit game")
        .map(|p| p.1)
        .expect("Quit game");
    assert!(
        quit.right() < at.left() && at.right() < sort.left(),
        "{quit:?} {sort:?} {at:?}"
    );
    // Resize without losing Refresh or the controls’ minimum touch targets.
    f.size = vec2(375.0, 780.0);
    f.settle();
    let narrow = tool(&f).expect("Refresh keeps focus on a narrow device");
    assert_eq!(narrow.size(), Vec2::splat(48.0));
    let view = f
        .ctx
        .read_response(Id::unique(("apps-view", id)))
        .unwrap()
        .rect;
    assert_eq!(view.size(), Vec2::splat(48.0));
    assert!(narrow.right() < view.left());
    // No list, no second Refresh: the page's stage has it.
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    assert_eq!(library::head_refresh(&f.hosts.list[0], None), None);
    f.hosts.list[0].apps = Apps::Failed("no".into());
    assert_eq!(library::head_refresh(&f.hosts.list[0], None), None);
    f.hosts.list[0].apps = Apps::Loading;
    assert_eq!(
        library::head_refresh(&f.hosts.list[0], Some(id)),
        None,
        "the empty page's own at work"
    );
}

/// A PC's page's View holds the sort chosen for Home: a row steps it in place, the choice is saved
/// for Home too, and the PC's list, which was as the PC arranged it, follows.
#[test]
fn a_pcs_page_view_steps_the_sort_chosen_for_home_and_its_list_follows() {
    let mut f = app_grid(3, 0);
    let id = f.hosts.list[0].id;
    let left = |f: &Frames, name: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == name)
            .map(|p| p.1.left())
            .expect(name)
    };
    assert!(
        left(&f, "App 1") < left(&f, "App 3"),
        "as the PC arranged them: {:?}",
        f.drawn
    );
    f.l.open_menu(
        Dialog::ListView { host: Some(id) },
        Anchor::Below(Rect::from_min_size(pos2(900.0, 80.0), vec2(48.0, 48.0))),
        "apps-view".into(),
    );
    f.settle();
    for row in ["Sort by", "Order", "Title", "Ascending"] {
        assert!(shows(&f, row), "{row}: {:?}", f.drawn);
    }
    let at = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Order")
        .map(|p| p.1)
        .expect("Order");
    let commands = f.click_at(at.center(), egui::PointerButton::Primary);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "the choice is saved"
    );
    assert_eq!(
        f.l.settings.home_order,
        HomeOrder::Descending,
        "Home's own order"
    );
    assert!(
        matches!(f.l.dialog, Dialog::ListView { .. }),
        "the menu stays open"
    );
    f.settle();
    assert!(
        shows(&f, "Descending"),
        "the row says the order now: {:?}",
        f.drawn
    );
    assert!(
        left(&f, "App 3") < left(&f, "App 1"),
        "Z to A: {:?}",
        f.drawn
    );
}

#[test]
fn all_games_view_sort_cycles_to_host_order_and_flips_order() {
    let mut f = home_with_games(3);
    f.l.go(Screen::AllGames);
    f.settle();
    f.l.open_menu(
        Dialog::ListView { host: None },
        Anchor::Below(Rect::from_min_size(pos2(900.0, 80.0), vec2(48.0, 48.0))),
        "all-games-view".into(),
    );
    f.settle();
    let sort_row = |f: &Frames| {
        f.placed
            .iter()
            .find(|(t, ..)| t == "Sort by")
            .map(|p| p.1)
            .expect("Sort by")
    };
    for expected in [HomeSort::LastPlayed, HomeSort::HostOrder] {
        let at = sort_row(&f);
        f.click_at(at.center(), egui::PointerButton::Primary);
        assert_eq!(f.l.settings.home_sort, expected);
    }
    assert!(shows(&f, "Host order"), "{:?}", f.drawn);
}

/// A waiting Play holds while a dialog is open: no stream starts under it and no typed text goes.
#[test]
fn a_waiting_play_holds_while_a_dialog_is_open() {
    let entry = nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    };
    for (landing, launches) in [
        (Apps::Loaded(Arc::new(vec![entry])), true),
        (Apps::Failed("The PC did not answer".into()), false),
    ] {
        let mut f = home_with_games(1);
        let pc = f.hosts.list[0].id;
        f.hosts.list[0].apps = Apps::Loading;
        f.l.go(Screen::Game {
            host: pc,
            app: 1000,
        });
        f.settle();
        f.press(Key::Enter);
        assert!(f.l.playing_soon(pc, 1000));
        f.l.dialog = Dialog::AddHost {
            text: "typed".into(),
            error: None,
        };
        f.hosts.list[0].apps = landing;
        for _ in 0..3 {
            assert!(
                !f.frame(Vec::new())
                    .iter()
                    .any(|c| matches!(c, Command::Launch { .. })),
                "not under a dialog"
            );
        }
        assert!(
            matches!(&f.l.dialog, Dialog::AddHost { text, .. } if text == "typed"),
            "the words stay"
        );
        assert!(f.l.playing_soon(pc, 1000), "still waiting");
        f.l.dialog = Dialog::None;
        let commands = f.frame(Vec::new());
        assert_eq!(
            commands
                .iter()
                .any(|c| matches!(c, Command::Launch { app: 1000, .. })),
            launches
        );
        assert!(!f.l.playing_soon(pc, 1000));
        if !launches {
            assert!(
                matches!(f.l.dialog, Dialog::Message { .. }),
                "and now it says why"
            );
        }
    }
}

/// A control tile that carries the running id is not the running game: Resume never fires its
/// action, every name for the running game agrees, and the tile is not what Resume names.
#[test]
fn a_control_tile_with_the_running_id_is_never_what_resume_runs() {
    let mut tile = game(77);
    tile.name = "Disconnect".into();
    tile.control = nightjar_policy::http::AppControl::Terminate;
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, 77)),
        vec![tile, game(1)],
    );
    f.settle();
    let host = &f.hosts.list[0];
    assert!(library::running_entry(host).is_none());
    assert_eq!(library::running_app_id(host), None, "one rule for both");
    assert_ne!(library::running_name(host), "Disconnect");
    let mut commands = Vec::new();
    f.l.choose_host_option(host, HostOption::Resume, &mut commands);
    assert!(matches!(
        commands[..],
        [Command::Launch {
            app: 77,
            resume: true,
            ..
        }]
    ));
    let crate::hosts::LaunchApp::Ready(started) = crate::hosts::launch_target(host, 77, true)
    else {
        panic!("resume goes on");
    };
    assert!(
        !started.is_control_action() && started.control == nightjar_policy::http::AppControl::None
    );
    assert!(
        matches!(crate::hosts::launch_target(host, 77, false), crate::hosts::LaunchApp::Ready(a) if a.is_control_action()),
        "the tile's own press still is its action"
    );
}

/// No background layers behind the page, including at 150% and in German.
#[test]
fn pages_without_art_have_one_opaque_canvas() {
    let pages = [
        Screen::Hosts,
        Screen::Settings,
        Screen::Help,
        Screen::Profiles,
        Screen::Controllers,
        Screen::Shortcuts,
        Screen::StreamHotkeys,
        Screen::WheelPlaces,
    ];
    let windows = [
        (vec2(1280.0, 800.0), 150, false),
        (vec2(1280.0, 800.0), 100, false),
        (vec2(1920.0, 1080.0), 100, false),
        (vec2(720.0, 490.0), 100, false),
        (vec2(1280.0, 800.0), 150, true),
    ];
    for (window, zoom, german) in windows {
        for page in pages {
            let mut f = four_pcs();
            f.l.settings.ui_zoom = zoom;
            if german {
                f.l.settings.language = crate::config::Language::German;
            }
            f.size = window;
            f.l.go(page);
            f.settle();
            f.settle();
            let what = format!(
                "{page:?} at {window:?}, {zoom} %{}",
                if german { ", German" } else { "" }
            );
            assert_eq!(canvas_fill(&f), *NIGHT, "{what}");
            assert_eq!(glass::backdrop_of(&f.ctx), glass::Backdrop::default());
        }
    }
}
