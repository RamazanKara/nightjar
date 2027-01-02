//! Host-specific recovery, safe navigation and focus in the single-PC library.

use super::*;

fn offline() -> (Frames, u64) {
    let mut f = Frames::new(record("Office PC", true, true), Reach::Offline);
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    (f, id)
}

fn no_start(commands: &[Command]) {
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::Wake(_) | Command::Launch { .. }))
    );
}

fn focused(f: &Frames, key: &str, id: u64) -> bool {
    f.ctx.memory(|m| m.has_focus(Id::unique((key, id))))
}

fn denied() -> nightjar_policy::http::ServerInfo {
    let xml = r#"<root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid>
        <PairStatus>1</PairStatus><state>SUNSHINE_SERVER_BUSY</state>
        <currentgame>7</currentgame><Permission>1</Permission></root>"#;
    nightjar_policy::http::ServerInfo::parse(xml, 47989).unwrap()
}

#[test]
fn an_offline_library_never_spins_or_starts_and_offers_explicit_wake_and_recheck() {
    let (mut f, id) = offline();
    f.ctx.enable_accesskit();
    for state in [
        Apps::NotLoaded,
        Apps::Loading,
        Apps::Failed("Old network error".into()),
    ] {
        f.hosts.list[0].apps = state;
        let idle = f.settle();
        no_start(&idle);
        assert!(
            !idle
                .iter()
                .any(|c| matches!(c, Command::Refresh(_) | Command::LoadApps(_)))
        );
        assert!(shows(&f, "PC unreachable") && shows(&f, "Check again"));
        assert!(!shows(&f, "Loading the library…") && !shows(&f, "Old network error"));
        assert!(focused(&f, "library-wake", id));
    }
    for label in ["Wake up", "Check again", "Go to PCs"] {
        assert!(
            f.access
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(label))
        );
    }
    assert!(
        f.access
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, n)| { n.label() == Some("Wake up") && n.description() == Some("Office PC") })
    );
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Wake(pc)] if *pc == id));
    f.press(Key::ArrowRight);
    assert!(focused(&f, "library-check", id));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    f.hosts.list[0].checking = true;
    no_start(&f.settle());
    assert!(shows(&f, "Checking…") && !shows(&f, "Wake up"));
    assert!(
        !f.press(Key::Enter)
            .iter()
            .any(|c| matches!(c, Command::Refresh(_)))
    );
    assert_eq!(f.l.screen, Screen::Apps(id));
    f.hosts.list[0].checking = false;
    f.settle();
    assert!(
        focused(&f, "library-check", id),
        "Enter must check again, not wake the PC"
    );
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    no_start(&click_in_dialog(&mut f, "Go to PCs"));
    assert_eq!(f.l.screen, Screen::Hosts);
}

#[test]
fn wake_needs_a_mac_and_the_effective_pc_and_profile_setting() {
    let (mut f, id) = offline();
    let setting =
        |on: bool| serde_json::from_value(serde_json::json!({"wake_on_lan": on})).unwrap();
    f.l.profiles.entries = vec![crate::config::Profile::new(1, "Quiet", setting(false))];
    f.l.profiles.active = Some(1);
    f.settle();
    assert!(!shows(&f, "Wake up") && focused(&f, "library-check", id));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    f.l.open_menu(
        Dialog::HostOptions { host: id },
        Anchor::Center,
        "top-pc".into(),
    );
    f.settle();
    assert!(!shows(&f, "Wake up") && focus_shows(&f, "Check again"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    f.hosts.list[0].record.settings = Some(setting(true));
    f.settle();
    assert!(shows(&f, "Wake up"), "PC overrides the profile");
    f.l.open_menu(
        Dialog::HostOptions { host: id },
        Anchor::Center,
        "top-pc".into(),
    );
    f.settle();
    assert!(focus_shows(&f, "Wake up"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Wake(pc)] if *pc == id));
    f.hosts.list[0].record.mac = None;
    f.settle();
    assert!(
        !shows(&f, "Wake up"),
        "a PC with no wake address only offers a check"
    );
}

#[test]
fn loading_is_reserved_for_a_real_online_read_and_recovery_focus_follows_the_answer() {
    let (mut f, id) = offline();
    // An accepted invite opens the library while this device's own tunnel is still on its way.
    f.hosts.list[0].checking = true;
    no_start(&f.settle());
    assert!(shows(&f, "Connecting") && !shows(&f, "PC unreachable"));
    f.hosts.list[0].checking = false;
    f.hosts.list[0].reach = Reach::Unknown;
    no_start(&f.settle());
    assert!(shows(&f, "Connecting") && !shows(&f, "Loading the library…"));
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].info = Some(answer(true, 0));
    f.settle();
    assert!(shows(&f, "Refresh") && !shows(&f, "No apps shared yet"));
    assert!(focused(&f, "library-check", id), "{:?}", f.l.focused_key);
    let commands = f.press(Key::Enter);
    let kinds: Vec<_> = commands.iter().map(std::mem::discriminant).collect();
    assert!(
        matches!(commands.as_slice(), [Command::Refresh(pc)] if *pc == id),
        "{kinds:?}"
    );
    f.hosts.list[0].apps = Apps::Loading;
    no_start(&f.settle());
    assert!(shows(&f, "Loading the library…"));
    f.hosts.list[0].apps = Apps::Failed("The PC did not answer.".into());
    f.settle();
    assert!(shows(&f, "The PC did not answer.") && shows(&f, "Try again"));
    assert!(focused(&f, "library-check", id));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(7)]));
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("app:7"));
}

/// A page opened while its PC is being checked hands the focus to its first action once that can be
/// pressed, and leaves a player who went to another one meanwhile where they are.
#[test]
fn a_check_that_ends_never_takes_the_focus_from_where_the_player_went() {
    for moves in [false, true] {
        let (mut f, id) = offline();
        f.hosts.list[0].checking = true;
        f.settle();
        assert!(shows(&f, "Checking…") && !focused(&f, "library-check", id));
        if moves {
            f.ctx
                .memory_mut(|m| m.request_focus(Id::unique(("library-pcs", id))));
            f.settle();
            assert!(focused(&f, "library-pcs", id));
        }
        f.hosts.list[0].checking = false;
        f.settle();
        let key = if moves { "library-pcs" } else { "library-wake" };
        assert!(focused(&f, key, id), "{moves}: {:?}", f.l.focused_key);
    }
}

#[test]
fn failure_reasons_use_the_locale_and_preserve_unrecognized_host_details() {
    let (mut f, _) = offline();
    f.l.settings.language = Language::German;
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].info = Some(answer(true, 0));
    f.hosts.list[0].apps = Apps::Failed("The PC did not answer.".into());
    f.settle();
    let translated = crate::strings::translate(crate::strings::Lang::De, "The PC did not answer.");
    assert!(shows(&f, translated) && !shows(&f, "The PC did not answer."));
    f.hosts.list[0].apps = Apps::Failed("Host diagnostic 728".into());
    f.settle();
    assert!(shows(&f, "Host diagnostic 728"));
}

#[test]
fn a_waiting_play_cannot_follow_a_reassigned_number_or_a_revoked_library() {
    for changed in ["list", "library", "pc", "permission", "control"] {
        let mut f = home_with_games(1);
        let id = f.hosts.list[0].id;
        f.hosts.list[0].apps = Apps::Loading;
        f.l.go(Screen::Game {
            host: id,
            app: 1000,
        });
        f.settle();
        no_start(&f.press(Key::Enter));
        assert!(f.l.playing_soon(id, 1000));

        let pc = &mut f.hosts.list[0];
        let mut app = game(1000);
        app.uuid = "install-0".into();
        match changed {
            "list" => app.uuid = "replacement".into(),
            "library" => {
                let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
                library.games[0].install_id = "replacement".into();
                library.games[0].title = "New game".into();
                app.uuid = "replacement".into();
            }
            "pc" => pc.record.unique_id = "New PC".into(),
            "permission" => pc.info = Some(denied()),
            "control" => app.control = nightjar_policy::http::AppControl::Terminate,
            _ => unreachable!(),
        }
        pc.apps = Apps::Loaded(Arc::new(vec![app]));
        let commands = f.settle();
        no_start(&commands);
        assert!(!f.l.playing_soon(id, 1000));
        assert!(
            shows(&f, "The stream could not start"),
            "{changed}: {:?}",
            f.drawn
        );
        assert!(!matches!(f.l.dialog, Dialog::ConfirmQuit { .. }));
    }
}

#[test]
fn another_devices_running_game_offers_play_and_quit_not_a_resume_the_pc_refuses() {
    // Desktop left running by a laptop: the library marks it running for every device, while
    // serverinfo tells this one nothing runs, and a resume from here is refused.
    let mut f = home_with_games(1);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.native.library_live = true;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
    pc.info = Some(answer(true, 0));
    pc.apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.go(Screen::Game {
        host: id,
        app: 1000,
    });
    no_start(&f.settle());
    assert!(!shows(&f, "Resume") && shows(&f, "Play"), "{:?}", f.drawn);
    let play = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Play")
        .map(|p| p.1)
        .expect("Play");
    let commands = f.click_at(play.center(), egui::PointerButton::Primary);
    assert!(
        commands.iter().any(|c| matches!(
            c,
            Command::Launch {
                app: 1000,
                resume: false,
                ..
            }
        )),
        "Play starts it, not a resume"
    );
    // Its Quit game asks first, then names no running app: the app's recheck lets it go ahead.
    open_options(&mut f, "game-options");
    let quit = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Quit game")
        .map(|p| p.1)
        .expect("Quit game");
    f.click_at(quit.center(), egui::PointerButton::Primary);
    assert!(matches!(
        &f.l.dialog,
        Dialog::ConfirmQuit {
            start: None,
            named: None,
            ..
        }
    ));
}

/// What a PC that names its game for Quit says while `running` runs: only the device that may quit
/// it gets a target.
fn quit_target(running: i32, target: &str) -> nightjar_policy::http::ServerInfo {
    let mut info = answer(true, running);
    let mut fields = info.capabilities.evidence().unwrap().clone();
    fields.game_quit_target = Some(target.into());
    info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(fields);
    assert!(info.capabilities.targeted_quit());
    info
}

const RUN: &str = "321cc676-7410-4bdf-bd40-ad077d399d11.0";

#[test]
fn a_game_only_another_device_may_quit_resumes_here_without_quit_game() {
    for (info, quits) in [
        (quit_target(1000, "none"), false),
        (quit_target(1000, &format!("1000.{RUN}")), true),
        (answer(true, 1000), true),
    ] {
        let mut f = home_with_games(1);
        let pc = &mut f.hosts.list[0];
        let id = pc.id;
        pc.native.library_live = true;
        Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
        pc.info = Some(info);
        pc.apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
            name: "Game 00".into(),
            uuid: "install-0".into(),
            ..game(1000)
        }]));
        let options = host_options(pc);
        assert!(options.contains(&HostOption::Resume));
        assert_eq!(
            options.contains(&HostOption::QuitApp),
            quits,
            "the PC's menu"
        );
        f.l.go(Screen::Game {
            host: id,
            app: 1000,
        });
        no_start(&f.settle());
        assert!(shows(&f, "Resume"), "{:?}", f.drawn);
        open_options(&mut f, "game-options");
        assert_eq!(shows(&f, "Quit game"), quits, "{:?}", f.drawn);
    }
}

/// The PC's desktop closes no game, so the PC's menu and the game's end the session, and the question says so.
#[test]
fn a_desktop_left_running_ends_its_session_instead_of_quitting_a_game() {
    let mut f = home_with_games(1);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.native.library_live = true;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
    let mut info = quit_target(1000, &format!("1000.{RUN}"));
    let mut fields = info.capabilities.evidence().unwrap().clone();
    fields.game_is_desktop = true;
    info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(fields);
    pc.info = Some(info);
    pc.apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        desktop: true,
        ..game(1000)
    }]));
    assert!(pc.runs_desktop());
    assert_eq!(pc.quit_label(), "End session");
    f.l.go(Screen::Game {
        host: id,
        app: 1000,
    });
    no_start(&f.settle());
    open_options(&mut f, "game-options");
    assert!(shows(&f, "End session"), "{:?}", f.drawn);
    assert!(!shows(&f, "Quit game"), "{:?}", f.drawn);
    click_text(&mut f, "End session");
    f.settle();
    assert!(shows(&f, "End the session on the PC?"), "{:?}", f.drawn);
    assert!(
        shows(&f, crate::session_page::PROGRAMS_KEEP_RUNNING),
        "{:?}",
        f.drawn
    );
    let commands = click_text(&mut f, "End session");
    assert!(
        commands.iter().any(|c| matches!(
            c,
            Command::QuitApp {
                named: Some(1000),
                ..
            }
        )),
        "the button ends it"
    );
}

#[test]
fn a_game_the_library_alone_marks_has_no_quit_game_where_the_pc_would_refuse_it() {
    let mut f = home_with_games(1);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.native.library_live = true;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
    pc.info = Some(quit_target(0, "none"));
    pc.apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.go(Screen::Game {
        host: id,
        app: 1000,
    });
    no_start(&f.settle());
    assert!(shows(&f, "Play") && !shows(&f, "Resume"), "{:?}", f.drawn);
    open_options(&mut f, "game-options");
    assert!(!shows(&f, "Quit game"), "{:?}", f.drawn);
}

#[test]
fn a_stale_running_flag_never_offers_to_quit_a_different_game() {
    let mut f = home_with_games(2);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.native.library_live = true;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].running = true;
    pc.info = Some(answer(true, 1001));
    pc.apps = Apps::Loaded(Arc::new(
        pc.library()
            .unwrap()
            .games
            .iter()
            .map(|g| nightjar_policy::http::App {
                uuid: g.install_id.clone(),
                name: g.title.clone(),
                ..game(g.app_id as i32)
            })
            .collect(),
    ));
    f.l.go(Screen::Game {
        host: id,
        app: 1000,
    });
    no_start(&f.settle());
    assert!(
        !shows(&f, "Quit game") && !shows(&f, "Resume"),
        "{:?}",
        f.drawn
    );
    no_start(&f.press(Key::Enter));
    assert!(matches!(&f.l.dialog, Dialog::ConfirmQuit {
        running, named: Some(1001), start: Some((1000, _)), ..
    } if running == "Game 01"));
}

#[test]
fn resume_follows_the_installation_when_a_pc_reuses_its_old_number() {
    let mut f = app_grid(2, 1);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    pc.info.as_mut().unwrap().current_game_uuid = Some("OLD".into());
    let Apps::Loaded(apps) = &mut pc.apps else {
        unreachable!()
    };
    let apps = Arc::make_mut(apps);
    apps[0].uuid = "new".into();
    apps[1].uuid = "old".into();
    f.l.refocus();
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
    f.press(Key::F2);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    assert!(!shows(&f, "Play"), "the menu should offer Resume for App 2");
    f.press(Key::Escape);
    let resume = f.press(Key::Enter);
    assert!(resume.iter().any(|c| matches!(c, Command::Launch {
        host, app: 2, resume: true
    } if *host == id)));
    f.press(Key::ArrowLeft);
    no_start(&f.press(Key::Enter));
    assert!(matches!(&f.l.dialog, Dialog::ConfirmQuit {
        running, named: Some(1), resume: Some(2), start: Some((1, _)), ..
    } if running == "App 2"));
}

#[test]
fn pc_and_game_menus_cannot_launch_when_access_changes_while_open() {
    for pc_menu in [false, true] {
        for change in ["offline", "permission", "reassigned", "unchanged"] {
            let mut f = app_grid(2, 1);
            if pc_menu {
                f.l.go(Screen::Hosts);
                f.settle();
            }
            f.press(Key::F2);
            if pc_menu {
                assert!(f.options_open());
                assert!(focus_shows(&f, "Resume"));
            } else {
                assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
            }
            let pc = &mut f.hosts.list[0];
            match change {
                "offline" => pc.reach = Reach::Offline,
                "permission" => {
                    let mut info = denied();
                    info.current_game = 1;
                    pc.info = Some(info);
                }
                "reassigned" => {
                    let Apps::Loaded(apps) = &mut pc.apps else {
                        unreachable!()
                    };
                    Arc::make_mut(apps)[0].uuid = "other-game".into();
                }
                "unchanged" => {}
                _ => unreachable!(),
            }
            let options = host_options(pc);
            let actions = f.press(Key::Enter);
            if change == "unchanged" {
                assert!(
                    actions.iter().any(|c| matches!(
                        c,
                        Command::Launch {
                            app: 1,
                            resume: true,
                            ..
                        }
                    )),
                    "{pc_menu}"
                );
                continue;
            }
            no_start(&actions);
            if matches!(change, "permission" | "offline") {
                assert!(
                    !options.contains(&HostOption::Resume)
                        && !options.contains(&HostOption::QuitApp)
                );
            }
            assert!(!matches!(f.l.dialog, Dialog::ConfirmQuit { .. }));
        }
    }
}

#[test]
fn a_running_game_change_during_a_resume_click_or_quit_press_keeps_both_games_safe() {
    let mut f = app_grid(2, 1);
    let id = f.hosts.list[0].id;
    let at = f
        .ctx
        .read_response(Id::unique(("apps-resume", id)))
        .unwrap()
        .rect
        .center();
    let click = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    f.frame(vec![egui::Event::PointerMoved(at)]);
    no_start(&f.frame(vec![click(true)]));
    f.hosts.list[0].info = Some(answer(true, 2));
    no_start(&f.settle());
    no_start(&f.frame(vec![click(false)]));
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Launch { host, app: 2, resume: true } if *host == id))
    );

    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("apps-quit", id))));
    f.settle();
    f.hosts.list[0].info = Some(answer(true, 1));
    no_start(&f.press(Key::Enter));
    assert!(f.no_dialog());
    no_start(&f.press(Key::Enter));
    assert!(
        matches!(&f.l.dialog, Dialog::ConfirmQuit { named: Some(1), running, .. } if running == "App 1")
    );
}

#[test]
fn waking_a_pc_from_game_details_cannot_turn_into_play_on_reconnect() {
    for synopsis in [false, true] {
        let mut f = game_page_with_profiles(&[]);
        let host = f.hosts.list[0].id;
        if synopsis {
            let key = facts_key(&f, "Game 00");
            let mut facts = game_facts(&[], &[], 2);
            facts.summary = Some("A journey through the hills.".into());
            f.hosts.put_facts(&key, facts);
        }
        f.hosts.list[0].reach = Reach::Offline;
        f.settle();
        let play = Id::unique("game-play");
        f.ctx.memory_mut(|m| m.request_focus(play));
        f.settle();
        assert!(f.ctx.memory(|m| m.has_focus(play)));
        assert!(shows(&f, "Wake up the PC and play"), "{:?}", f.drawn);
        f.hosts.list[0].reach = Reach::Online;
        no_start(&f.press(Key::Enter));
        let commands = f.press(Key::Enter);
        assert!(commands.iter().any(
            |c| matches!(c, Command::Launch { host: id, app: 1000, resume: false } if *id == host)
        ));
    }
}

#[test]
fn a_game_becoming_ready_as_enter_repeats_launches_only_once() {
    for (home, immediate) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut f = home_with_games(1);
        let host = f.hosts.list[0].id;
        f.hosts.list[0].apps = Apps::Loading;
        if !home {
            f.l.go(Screen::Game { host, app: 1000 });
        }
        f.settle();
        no_start(&f.frame(tap_key(Key::Enter).to_vec()));
        assert!(f.l.playing_soon(host, 1000));
        if !immediate {
            no_start(&f.settle());
            no_start(&f.press(Key::Enter));
        }
        f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(1000)]));
        let commands = f.press(Key::Enter);
        assert_eq!(
            commands
                .iter()
                .filter(|c| matches!(c, Command::Launch { .. }))
                .count(),
            1,
            "home {home}, immediate {immediate}"
        );
    }
}

#[test]
fn opening_a_pc_cannot_resume_a_game_that_started_in_the_same_frame() {
    let mut f = app_grid(2, 0);
    let host = f.hosts.list[0].id;
    f.l.settings.quick_resume = false;
    f.l.go(Screen::Hosts);
    f.settle();
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("pc-action", host))));
    f.settle();
    assert!(focused(&f, "pc-action", host));
    f.hosts.list[0].info = Some(answer(true, 1));
    no_start(&f.press(Key::Enter));
    let commands = f.press(Key::Enter);
    assert!(
        commands.iter().any(
            |c| matches!(c, Command::Launch { host: id, app: 1, resume: true } if *id == host)
        )
    );
}

#[test]
fn enter_on_a_reassigned_number_waits_until_the_player_sees_its_new_game() {
    for (running, header) in [(0, false), (1, true)] {
        let mut f = app_grid(2, running);
        let host = f.hosts.list[0].id;
        if header {
            f.ctx
                .memory_mut(|m| m.request_focus(Id::unique(("apps-resume", host))));
            f.settle();
        }
        let Apps::Loaded(apps) = &mut f.hosts.list[0].apps else {
            unreachable!()
        };
        Arc::make_mut(apps)[0].uuid = "new-install".into();
        no_start(&f.press(Key::Enter));
        let commands = f.press(Key::Enter);
        assert!(commands.iter().any(|c| matches!(c, Command::Launch { host: id, app: 1, resume } if *id == host && *resume == header)));
    }
}

#[test]
fn a_replacement_prompt_rechecks_both_games_before_resuming_or_quitting() {
    for (change, action) in [
        ("running", "Resume App 1"),
        ("running", "Quit game"),
        ("refocus", "Quit game"),
        ("reassigned", "Resume App 1"),
        ("returned", "Quit game"),
        ("restarted", "Quit game"),
        ("control", "Quit game"),
        ("revoked", "Quit game"),
        ("offline", "Quit game"),
        ("unchanged", "Quit game"),
    ] {
        let mut f = app_grid(3, 1);
        let host = f.hosts.list[0].id;
        let game = |generation, returns| {
            let mut info = answer(true, 1);
            let mut fields = info.capabilities.evidence().unwrap().clone();
            fields.game_quit_target = Some(format!(
                "1.321cc676-7410-4bdf-bd40-ad077d399d1{generation}.{returns}"
            ));
            info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(fields);
            assert!(info.capabilities.quit_target().is_some());
            info
        };
        if matches!(change, "returned" | "restarted") {
            f.hosts.list[0].info = Some(game(1, 0));
        }
        f.press(Key::ArrowRight);
        no_start(&f.press(Key::Enter));
        assert!(matches!(
            f.l.dialog,
            Dialog::ConfirmQuit { named: Some(1), .. }
        ));
        let pc = &mut f.hosts.list[0];
        match change {
            "running" => pc.info = Some(answer(true, 3)),
            "returned" => pc.info = Some(game(1, 1)),
            "restarted" => pc.info = Some(game(2, 0)),
            "refocus" => {
                pc.record.unique_id = "another-pc".into();
                f.l.focus_dialog = true;
            }
            "reassigned" | "control" => {
                let Apps::Loaded(apps) = &mut pc.apps else {
                    unreachable!()
                };
                let apps = Arc::make_mut(apps);
                if change == "reassigned" {
                    apps[0].uuid = "another-install".into();
                } else {
                    apps[1].control = nightjar_policy::http::AppControl::Terminate;
                }
            }
            "revoked" => {
                let mut info = denied();
                info.current_game = 1;
                pc.info = Some(info);
            }
            "offline" => pc.reach = Reach::Offline,
            _ => {}
        }
        let commands = click_in_dialog(&mut f, action);
        no_start(&commands);
        let quit = commands
            .iter()
            .find(|c| matches!(c, Command::QuitAndLaunch { .. }));
        assert_eq!(quit.is_some(), change == "unchanged", "{change}");
        if let Some(command) = quit {
            assert!(
                matches!(command, Command::QuitAndLaunch { host: id, app: 2, named: Some(1) } if *id == host)
            );
        } else {
            assert!(matches!(f.l.dialog, Dialog::Message { .. }));
        }
    }
}

#[test]
fn revoked_list_access_and_pairing_take_precedence_over_a_stale_running_game() {
    let mut f = app_grid(7, 7);
    let host = &mut f.hosts.list[0];
    let id = host.id;
    host.set_classic_apps(Some(crate::config::ClassicApps::of(&[game(7)])));
    host.info = Some(denied());
    let mut commands = Vec::new();
    host_clicked(host, true, &mut commands);
    no_start(&commands);
    no_start(&f.settle());
    assert!(shows(&f, "Library access required") && shows(&f, "Refresh"));
    assert!(!shows(&f, "Showing the last saved list.") && !shows(&f, "Resume"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(pc)] if *pc == id));
    f.hosts.list[0].info = Some(answer(false, 0));
    no_start(&f.settle());
    assert!(shows(&f, "Pair with this PC first"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Pair(pc)] if *pc == id));
}

#[test]
fn saved_games_respect_hidden_entries_and_open_only_their_own_details() {
    let (mut f, id) = offline();
    let pc = &mut f.hosts.list[0];
    pc.offline_covers = true;
    pc.set_classic_apps(Some(crate::config::ClassicApps::of(&[game(7), game(8)])));
    f.l.hidden_games = console::hide_keys(&[Source::of(pc)], id, 8);
    assert!(!f.l.hidden_games.is_empty());
    let commands = f.settle();
    no_start(&commands);
    assert!(shows(&f, "Showing the last saved list."));
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::RequestArt { host, app: 7, .. } if *host == id))
    );
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::RequestArt { app: 8, .. }))
    );
    f.l.restore_key = Some("saved:7".into());
    f.settle();
    no_start(&f.press(Key::Enter));
    assert_eq!(f.l.screen, Screen::Game { host: id, app: 7 });
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Apps(id));
    assert_eq!(f.l.focused_key.as_deref(), Some("saved:7"));
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].info = Some(answer(true, 0));
    f.hosts.list[0].apps = Apps::Failed("Slow PC".into());
    f.settle();
    assert!(shows(&f, "Showing the last saved list.") && shows(&f, "Try again"));
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    f.settle();
    assert!(shows(&f, "No apps shared yet") && !shows(&f, "Showing the last saved list."));
    assert!(focused(&f, "library-check", id));
    assert!(
        matches!(f.frame(tap_key(Key::Enter).to_vec()).as_slice(), [Command::Refresh(pc)] if *pc == id)
    );
    f.hosts.list[0].apps = Apps::Loading;
    f.settle();
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    f.settle();
    assert!(
        focused(&f, "library-check", id),
        "Refresh returns when the list is still empty"
    );
}

#[test]
fn an_invited_friend_with_no_running_game_sees_nobody_playing_and_keeps_buttons() {
    let mut f = app_grid(0, 0);
    f.hosts.list[0].record.name = "Living Room PC".into();
    // Invited friend: list + view, no launch permission.
    let perm = nightjar_policy::http::PERMISSION_LIST | nightjar_policy::http::PERMISSION_VIEW;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>Living Room PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><Permission>{perm}</Permission></root>"
    );
    let info = nightjar_policy::http::ServerInfo::parse(&xml, 47989).expect("parses");
    f.hosts.list[0].info = Some(info);
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(Vec::new()));
    f.settle();
    assert!(
        shows(&f, "Nobody is playing right now"),
        "expected guest empty title, drew: {:?}",
        f.drawn
    );
    assert!(
        shows(
            &f,
            "When Living Room PC starts a game, it shows up here and you can join."
        ),
        "expected guest empty line, drew: {:?}",
        f.drawn
    );
    assert!(!shows(&f, "No apps shared yet"));
    assert!(shows(&f, "Refresh") && shows(&f, "Go to PCs"));
}

#[test]
fn the_selected_game_survives_a_disconnect_recheck_and_reconnect_without_starting_it() {
    let mut f = app_grid(2, 0);
    let pc = &mut f.hosts.list[0];
    let Apps::Loaded(games) = pc.apps.clone() else {
        unreachable!()
    };
    pc.set_classic_apps(Some(crate::config::ClassicApps::of(&games)));
    f.press(Key::ArrowRight);
    assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
    f.hosts.list[0].reach = Reach::Offline;
    f.hosts.list[0].info = None;
    f.hosts.list[0].apps = Apps::NotLoaded;
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("saved:2"));
    f.hosts.list[0].checking = true;
    f.hosts.list[0].apps = Apps::Loading;
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("saved:2"));
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.list[0].info = Some(answer(true, 0));
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("saved:2"));
    f.hosts.list[0].apps = Apps::Loaded(games);
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
    f.hosts.list[0].checking = false;
    no_start(&f.settle());
    assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
}

#[test]
fn the_wake_overlay_returns_focus_to_the_pc_after_cancel_or_a_live_answer() {
    let (mut f, id) = offline();
    f.settle();
    for online in [false, true] {
        assert!(
            matches!(f.frame(tap_key(Key::Enter).to_vec()).as_slice(), [Command::Wake(pc)] if *pc == id)
        );
        f.waking = Some(WakingView::new("Office PC"));
        no_start(&f.settle());
        if online {
            f.hosts.list[0].reach = Reach::Online;
            f.hosts.list[0].info = Some(answer(true, 0));
            f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(7)]));
            no_start(&f.settle());
        }
        f.waking = None;
        no_start(&f.settle());
        if online {
            assert_eq!(f.l.focused_key.as_deref(), Some("app:7"));
        } else {
            assert!(focused(&f, "library-wake", id));
        }
    }
}

#[test]
fn switching_to_a_running_pc_does_not_resume_it() {
    let (mut f, ids) = three_pcs();
    f.hosts.list[0].info = Some(answer(true, 1));
    f.l.settings.quick_resume = true;
    f.l.go(Screen::Apps(ids[2]));
    f.settle();
    f.click_at(capsule_at(&f, "Cellar"), egui::PointerButton::Primary);
    let chosen = click_in_dialog(&mut f, "Den");
    assert!(
        chosen
            .iter()
            .any(|c| matches!(c, Command::OpenApps(pc) if *pc == ids[0]))
    );
    no_start(&chosen);
}

#[test]
fn recovery_actions_fit_with_controller_focus_in_high_contrast_and_narrow_windows() {
    let (mut f, id) = offline();
    f.l.settings.high_contrast = true;
    f.l.settings.language = Language::German;
    for (width, height) in [
        (320., 720.),
        (390., 800.),
        (640., 540.),
        (960., 600.),
        (1920., 1080.),
    ] {
        f.size = vec2(width, height);
        f.l.tv = width > 1600.;
        f.l.refocus();
        no_start(&f.settle());
        let keys = ["library-wake", "library-check", "library-pcs"];
        let rects = keys.map(|key| f.ctx.read_response(Id::unique((key, id))).unwrap().rect);
        for (i, rect) in rects.iter().enumerate() {
            assert!(
                rect.height() >= 48. && f.ctx.content_rect().contains_rect(*rect),
                "{width} {rect:?}"
            );
            assert!(rects[..i].iter().all(|other| !other.intersects(*rect)));
            assert!(rect.bottom() + 6. <= height - frame::foot(&f.ctx));
        }
        assert!(focused(&f, "library-wake", id));
        let next = if rects[1].top() > rects[0].bottom() {
            Key::ArrowDown
        } else {
            Key::ArrowRight
        };
        f.press(next);
        assert!(focused(&f, "library-check", id), "{width} {rects:?}");
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn library_state_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (width, height, suffix) in [
        (1440., 900., "desktop"),
        (640., 720., "narrow"),
        (320., 720., "small"),
        (960., 580., "contrast"),
        (1920., 1080., "tv"),
    ] {
        let mut f = demo_frames(vec2(width, height));
        f.shots = true;
        f.l.settings.high_contrast = suffix == "contrast";
        f.l.tv = suffix == "tv";
        if suffix == "small" {
            f.l.settings.language = Language::German;
        }
        let shoot = |f: &mut Frames, n: usize, page: &str| {
            f.l.go(Screen::Apps(f.hosts.list[n].id));
            f.settle();
            f.settle();
            f.shoot(&dir, &format!("{page}-{suffix}"));
        };
        shoot(&mut f, 2, "offline");
        shoot(&mut f, 1, "empty");
        f.hosts.list[1].apps = Apps::Failed("The PC did not answer.".into());
        shoot(&mut f, 1, "failed");
        f.hosts.list[1].info = Some(denied());
        shoot(&mut f, 1, "permission");
        f.hosts.list[0].reach = Reach::Offline;
        f.hosts.list[0].info = None;
        f.hosts.list[0].apps = Apps::NotLoaded;
        shoot(&mut f, 0, "saved");
    }
}

fn paired_apps() -> Frames {
    use nightjar_policy::http::{App, AppControl};
    let mut f = Frames::with(
        record("Studio PC", true, true),
        Reach::Online,
        Some(host_answer("SUNSHINE_SERVER_FREE", "")),
        vec![
            App {
                name: "Desktop".into(),
                ..game(1)
            },
            App {
                name: "Remote Monitor".into(),
                control: AppControl::Monitor,
                ..game(2)
            },
        ],
    );
    let pc = &mut f.hosts.list[0];
    Arc::make_mut(&mut pc.art).insert(1, Art::Missing);
    Arc::make_mut(&mut pc.art).insert(2, Art::Missing);
    f.l.go(Screen::Apps(pc.id));
    f.ctx.enable_accesskit();
    f.settle();
    f
}

#[test]
fn an_apps_options_open_from_its_cover_and_never_start_it() {
    let mut f = paired_apps();
    assert!(
        shows(&f, "View only"),
        "what a control does stands under it: {:?}",
        f.drawn
    );
    let nodes = &f.access.as_ref().unwrap().nodes;
    assert!(nodes.iter().any(|(_, node)| {
        node.label() == Some("Remote Monitor, View only")
            && node.supports_action(egui::accesskit::Action::Click)
    }));
    f.press(Key::ArrowRight);
    assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
    let cover = f.ctx.memory(|m| m.focused()).unwrap();
    let body = focused_rect(&f);
    let opens = |f: &mut Frames, how: &str| {
        assert!(
            matches!(
                f.l.dialog,
                Dialog::GameMenu {
                    game: GameTarget::Classic { app: 2 },
                    ..
                }
            ),
            "{how}"
        );
        assert!(shows(f, "Game settings"), "{how}: {:?}", f.drawn);
        f.press(Key::Escape);
        assert_eq!(f.l.focused_key.as_deref(), Some("app:2"), "{how}");
    };
    no_start(&f.press(Key::F2));
    opens(&mut f, "the key");
    no_start(&f.click_at(body.center(), egui::PointerButton::Secondary));
    opens(&mut f, "a right-click");
    f.frame(vec![egui::Event::PointerMoved(body.center())]);
    let dots = f
        .ctx
        .read_response(cover.with("options"))
        .expect("the pointer brings up the dots")
        .rect;
    no_start(&f.click_at(dots.center(), egui::PointerButton::Primary));
    opens(&mut f, "the dots");
    let start = pos2(body.center().x, body.top() + 40.0);
    let commands = f.click_at(start, egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(
        c,
        Command::Launch {
            app: 2,
            resume: false,
            ..
        }
    )));
}

#[test]
fn covers_keep_their_places_and_their_words_follow_the_host() {
    let mut f = paired_apps();
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    no_start(&f.settle());
    let desktop = f.ctx.memory(|m| m.focused()).unwrap();
    let place = focused_rect(&f);
    assert!(shows(&f, "Play"), "what A does: {:?}", f.drawn);
    let texture = cover_texture(&f, "desktop");
    Arc::make_mut(&mut f.hosts.list[0].art).insert(1, Art::Ready(texture));
    no_start(&f.settle());
    assert_eq!(place, f.ctx.read_response(desktop).unwrap().rect);
    assert!(shows(&f, "Desktop") && shows(&f, "Play"));

    // Permission to list alone does not promise a start.
    f.hosts.list[0].info = Some(answer(true, 0));
    no_start(&f.settle());
    assert!(!shows(&f, "Play"));
    f.hosts.list[0].info = Some(answer(true, 1));
    no_start(&f.settle());
    assert!(shows(&f, "Running") && !shows(&f, "Play"));
    assert_eq!(
        place.min,
        f.ctx.read_response(desktop).unwrap().rect.min,
        "what runs does not move the covers"
    );
    let cmds = f.click_at(place.center(), egui::PointerButton::Primary);
    assert!(cmds.iter().any(|c| matches!(
        c,
        Command::Launch {
            app: 1,
            resume: true,
            ..
        }
    )));
    let Apps::Loaded(apps) = &mut f.hosts.list[0].apps else {
        unreachable!()
    };
    Arc::make_mut(apps)[1].control = nightjar_policy::http::AppControl::DisconnectMonitor;
    no_start(&f.settle());
    assert!(shows(&f, "Leave") && !shows(&f, "View only"));
    f.press(Key::ArrowRight);
    no_start(&f.press(Key::Enter));
    assert!(matches!(f.l.dialog, Dialog::ConfirmAction { app: 2, .. }));
}

#[test]
fn a_short_library_has_the_covers_of_a_long_one_with_one_dpad_stop_each() {
    let size = focused_rect(&app_grid(15, 0)).size();
    for count in 1..=9 {
        let mut f = app_grid(count, 0);
        assert_eq!(focused_rect(&f).size(), size, "{count}");
        if count >= 2 {
            f.press(Key::ArrowRight);
            assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
            f.press(Key::ArrowLeft);
        }
        if count > 7 {
            f.press(Key::ArrowDown);
            assert_eq!(f.l.focused_key.as_deref(), Some("app:8"));
        }
    }
}

#[test]
fn a_tv_names_the_focused_app_in_the_head_and_its_action_in_the_hints() {
    let mut f = paired_apps();
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    let host = f.hosts.list[0].id;
    for (width, height) in [(960., 540.), (1280., 720.), (1920., 1080.)] {
        f.size = vec2(width, height);
        no_start(&f.settle());
        let cover = focused_rect(&f);
        let head = |f: &Frames, words: &str| {
            visible(f)
                .into_iter()
                .find(|(t, r)| t == words && r.bottom() < cover.top())
                .unwrap_or_else(|| panic!("{words} in the head at {width}: {:?}", f.drawn))
                .1
        };
        let refresh = f
            .ctx
            .read_response(Id::unique(("apps-refresh", host)))
            .unwrap()
            .rect;
        assert!(refresh.height() >= 48.);
        let title = head(&f, "Desktop");
        assert!(title.right() < refresh.left() && head(&f, "Studio PC 2").bottom() <= title.top());
        let hints = visible(&f);
        let hint = hints.iter().find(|(t, _)| t == "Options").unwrap().1;
        assert!(!cover.intersects(hint), "{width} {cover:?} {hint:?}");
        assert!(
            hints
                .iter()
                .any(|(t, r)| t == "Play" && r.top() >= hint.top() - 3.)
        );
        no_start(&f.press(Key::ArrowRight));
        assert_eq!(f.l.focused_key.as_deref(), Some("app:2"));
        no_start(&f.settle());
        head(&f, "Remote Monitor");
        head(&f, "View only");
        assert!(shows(&f, "Open"));
        no_start(&f.press(Key::ArrowLeft));
    }
    f.hosts.list[0].info = Some(answer(true, 1));
    no_start(&f.settle());
    assert!(
        visible(&f)
            .iter()
            .any(|(t, r)| t == "Resume" && r.top() > f.size.y * 0.8)
    );
}

#[test]
fn a_pc_library_offers_quit_game_only_where_the_pc_lets_this_device() {
    let mut f = paired_apps();
    let host = f.hosts.list[0].id;
    for width in [320., 480., 720., 1280.] {
        f.size = vec2(width, 720.);
        for (target, quits) in [("none".to_owned(), false), (format!("1.{RUN}"), true)] {
            f.hosts.list[0].info = Some(quit_target(1, &target));
            no_start(&f.settle());
            let drawn = |key| f.ctx.read_response(Id::unique((key, host))).map(|r| r.rect);
            let resume = drawn("apps-resume").expect("Resume stays");
            assert_eq!(drawn("apps-quit").is_some(), quits, "{width}");
            let refresh = drawn("apps-refresh").unwrap();
            assert!(
                !resume.intersects(refresh),
                "{width}: {resume:?} {refresh:?}"
            );
            assert!(resume.width() >= 48. && resume.height() >= 48.);
            assert!(f.ctx.content_rect().contains_rect(resume), "{width}");
        }
    }
}

#[test]
fn pc_libraries_keep_the_title_and_the_running_game_clear_of_each_other() {
    let mut f = paired_apps();
    let host = f.hosts.list[0].id;
    f.l.settings.language = Language::German;
    for width in [320., 375., 480., 560., 720., 960., 1280.] {
        f.size = vec2(width, 720.);
        f.hosts.list[0].info = Some(answer(true, 1));
        no_start(&f.settle());
        let title = visible(&f)
            .into_iter()
            .find(|(t, r)| t == "Studio PC" && r.top() >= frame::page_top(&f.ctx))
            .unwrap()
            .1;
        let at = |key| f.ctx.read_response(Id::unique((key, host))).unwrap().rect;
        let cover = focused_rect(&f);
        assert_eq!(f.l.focused_key.as_deref(), Some("app:1"));
        let head: Vec<_> = visible(&f)
            .into_iter()
            .filter(|(_, r)| r.bottom() < cover.top())
            .collect();
        assert!(f.ctx.content_rect().contains_rect(title));
        let controls = ["apps-resume", "apps-quit", "apps-refresh", "apps-view"].map(at);
        for (n, control) in controls.iter().enumerate() {
            assert!(
                !control.intersects(title) && control.bottom() < cover.top(),
                "{width}: {control:?} {title:?} {cover:?}"
            );
            assert!(control.width() >= 48. && control.height() >= 48.);
            assert!(f.ctx.content_rect().contains_rect(*control));
            assert!(
                controls[..n]
                    .iter()
                    .all(|other| !other.intersects(*control))
            );
        }
        assert!(
            head.iter().filter(|(t, _)| t == "Desktop").count() == 1,
            "{width}: what runs is named once: {head:?}"
        );
        assert!(
            !head.iter().any(|(t, _)| t.contains('…')),
            "{width}: {head:?}"
        );
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn pc_library_screenshots() {
    use crate::config::Theme;
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (name, width, height, theme, language, count) in [
        ("paired", 1280., 800., Theme::Dark, Language::English, 2),
        ("choices", 1280., 800., Theme::Light, Language::English, 2),
        ("single", 1280., 800., Theme::Dark, Language::English, 1),
        ("options", 1280., 800., Theme::Dark, Language::English, 2),
        ("saved", 1280., 800., Theme::Dark, Language::English, 1),
        ("narrow", 320., 700., Theme::Light, Language::German, 2),
        ("narrow-live", 320., 700., Theme::Light, Language::German, 2),
        ("small-live", 560., 700., Theme::Dark, Language::English, 2),
        ("handheld", 1280., 720., Theme::Oled, Language::Japanese, 2),
        ("contrast", 840., 480., Theme::Dark, Language::German, 2),
        ("running", 1280., 800., Theme::Light, Language::English, 3),
        ("games", 1280., 720., Theme::Dark, Language::English, 6),
        ("tv", 1920., 1080., Theme::Dark, Language::English, 3),
        ("tv-paired", 960., 540., Theme::Dark, Language::English, 2),
    ] {
        let mut f = if count > 2 {
            let mut f = demo_frames(vec2(width, height));
            let pc = &mut f.hosts.list[0];
            let Apps::Loaded(apps) = &mut pc.apps else {
                unreachable!()
            };
            Arc::make_mut(apps).truncate(count);
            if name != "running" {
                pc.info = Some(host_answer("SUNSHINE_SERVER_FREE", ""));
            }
            f.l.go(Screen::Apps(pc.id));
            f
        } else {
            paired_apps()
        };
        f.size = vec2(width, height);
        f.l.tv = name.starts_with("tv");
        if f.l.tv {
            f.l.input_source = crate::input_source::InputSource::Remote;
        } else if name == "handheld" {
            f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
        }
        f.native_ppp = if f.l.tv { 2.0 } else { 1.0 };
        f.l.settings.theme = theme;
        f.l.settings.high_contrast = name == "contrast";
        f.l.settings.language = language;
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        if name.ends_with("-live") {
            f.hosts.list[0].info = Some(answer(true, 1));
        }
        if name == "single" {
            let Apps::Loaded(apps) = &mut f.hosts.list[0].apps else {
                unreachable!()
            };
            Arc::make_mut(apps).truncate(1);
        }
        if matches!(name, "choices" | "handheld" | "tv-paired") {
            let pc = &mut f.hosts.list[0];
            let native = files::tests::native(r#""workstation.workspaces.v1""#, false, false);
            pc.info = Some(host_answer(
                "SUNSHINE_SERVER_FREE",
                "<RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion>",
            ));
            crate::hosts::merge_native(pc.info.as_mut().unwrap(), Some(&native));
            pc.native.work_offered = true;
            pc.native.capabilities = Some(native);
            assert!(pc.work_available());
        }
        if name == "saved" {
            let pc = &mut f.hosts.list[0];
            let Apps::Loaded(apps) = &pc.apps else {
                unreachable!()
            };
            pc.set_classic_apps(Some(crate::config::ClassicApps::of(apps)));
            pc.reach = Reach::Offline;
            pc.info = None;
            pc.apps = Apps::NotLoaded;
        }
        f.settle();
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
        if name == "options" {
            f.press(Key::F2);
        }
        f.settle();
        f.shoot(&dir, &format!("library-{name}"));
    }
}

#[test]
fn from_another_network_an_unreachable_pc_says_what_to_do_instead_of_checking_that_it_is_awake() {
    use nightjar_policy::away::Advice;
    let (mut f, _) = offline();
    f.settle();
    let at_home = "Check that the PC is awake, connected and running its streaming app.";
    assert!(shows(&f, at_home));
    for (advice, words) in [
        (Advice::SetUpAtHome, "Once you’re home"),
        (Advice::CheckVpn, "such as Tailscale, turn it on here"),
        (Advice::TurnOnHere, "Turn on Play over the internet"),
        (Advice::PcSilent, "didn’t answer over the internet"),
        (Advice::NetworkBlocks, "Try another network"),
        (Advice::Looking, "is looking for the PC over the internet"),
    ] {
        f.hosts.list[0].away_advice = Some(advice);
        f.settle();
        let said = crate::ui::pcs::offline_guidance(&f.hosts.list[0]).unwrap();
        assert!(said.contains(words), "{said}");
        assert!(shows(&f, said) && !shows(&f, at_home), "{said}");
    }
}

#[test]
fn a_pc_still_looked_for_over_the_internet_reads_offline_and_says_so() {
    use crate::ui::pcs::{PcLine, pc_line_of};
    use nightjar_policy::away::Advice;
    let (mut f, _) = offline();
    f.settle();
    let host = &mut f.hosts.list[0];
    assert_eq!(pc_line_of(host), PcLine::Offline);
    host.away_advice = Some(Advice::Looking);
    assert_eq!(
        pc_line_of(host).words(),
        "Offline · Looking over the internet…"
    );
    host.away_advice = Some(Advice::PcSilent);
    assert_eq!(pc_line_of(host), PcLine::Offline);
}
