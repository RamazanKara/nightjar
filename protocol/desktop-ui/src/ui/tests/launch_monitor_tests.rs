//! Picking the monitor of the PC a stream starts on: when the game page and the menus offer it, how
//! the mouse, the keys and a controller choose, and what a start then names.

use std::time::{Duration, Instant};

use super::*;
use rubylight_native_api::launch_monitor::{AppDisplay, LaunchDisplay, LaunchMonitors};

const TWO: [&str; 2] = ["LG ULTRAGEAR+", ""];

/// The page of a game that can start, on a PC with these monitors.
fn page_with(names: &[&str]) -> Frames {
    let mut f = game_page_with_profiles(&[]);
    offer_monitors(&mut f, names);
    f.settle();
    f
}

fn has_pill(f: &Frames) -> bool {
    f.ctx.read_response(Id::unique("game-monitor")).is_some()
}

fn pill_is_gone(f: &mut Frames) -> bool {
    f.settle();
    !has_pill(f) && !shows(f, "PC default")
}

fn change_list(f: &mut Frames, change: impl FnOnce(&mut LaunchMonitors)) {
    let list = &mut f.hosts.list[0].native.launch_monitors.list;
    change(Arc::make_mut(list.as_mut().expect("a list")));
}

/// What a frame's commands pick.
fn picks(commands: &[Command]) -> Vec<Option<&str>> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::PickMonitor { monitor, .. } => Some(monitor.as_deref()),
            _ => None,
        })
        .collect()
}

fn reads(commands: &[Command]) -> usize {
    commands
        .iter()
        .filter(|command| matches!(command, Command::ReadLaunchMonitors(_)))
        .count()
}

fn starts(commands: &[Command]) -> bool {
    commands.iter().any(|c| matches!(c, Command::Launch { .. }))
}

/// The app does as the commands say, as far as the choice goes.
fn keep_pick(f: &mut Frames, commands: &[Command]) {
    for command in commands {
        if let Command::PickMonitor { monitor, .. } = command {
            f.hosts.list[0].record.launch_monitor = monitor.clone();
        }
    }
    f.settle();
}

#[test]
fn two_monitors_are_offered_beside_play_and_play_stays_one_press() {
    let mut f = page_with(&TWO);
    let (play, pill, star) = (
        at_id(&f, "game-play"),
        at_id(&f, "game-monitor"),
        at_id(&f, "game-star"),
    );
    assert!(
        play.right() < pill.left() && pill.right() < star.left(),
        "right beside Play: {play:?} {pill:?} {star:?}"
    );
    assert_eq!(play.center().y, pill.center().y);
    assert!(shows(&f, "PC default"), "{:?}", f.drawn);
    assert!(f.no_dialog());
    assert!(focus_shows(&f, "Play"), "Play has the focus: {:?}", f.drawn);

    // One press starts, asks nothing and changes no choice.
    let commands = f.press(Key::Enter);
    assert!(
        commands.iter().any(|c| matches!(
            c,
            Command::Launch {
                app: 1000,
                resume: false,
                ..
            }
        )),
        "one press starts the game"
    );
    assert!(picks(&commands).is_empty() && f.no_dialog());
}

#[test]
fn nothing_is_offered_where_there_is_no_choice() {
    // One monitor, and none.
    for names in [&TWO[..1], &[]] {
        let mut f = page_with(names);
        assert!(pill_is_gone(&mut f), "{names:?}: {:?}", f.drawn);
        assert!(shows(&f, "Play") && shows(&f, "Favourite") && shows(&f, "Options"));
    }

    // A PC that does not list it, whatever its answer held before.
    let mut f = page_with(&TWO);
    assert!(has_pill(&f));
    f.hosts.list[0].info = Some(files::tests::native_answer());
    assert!(pill_is_gone(&mut f));

    // An app that does not name the monitor when it starts a stream.
    let mut f = page_with(&TWO);
    f.l.launch_monitors = false;
    assert!(pill_is_gone(&mut f));

    // This game streams from a virtual display, or from what the PC fixes.
    for display in [
        LaunchDisplay::Virtual,
        LaunchDisplay::Fixed,
        LaunchDisplay::Unknown,
    ] {
        let mut f = page_with(&TWO);
        change_list(&mut f, |list| {
            list.apps = vec![AppDisplay {
                app_id: 1000,
                display,
            }];
        });
        assert!(pill_is_gone(&mut f), "{display:?}");
    }

    // This device asks for a virtual display itself.
    let mut f = page_with(&TWO);
    f.l.settings.virtual_display = true;
    assert!(pill_is_gone(&mut f));

    // The PC went to sleep.
    let mut f = page_with(&TWO);
    f.hosts.list[0].reach = Reach::Offline;
    assert!(pill_is_gone(&mut f));
}

#[test]
fn the_mouse_picks_a_monitor_and_the_button_names_it() {
    let mut f = page_with(&TWO);
    f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
    for words in [
        "The PC picks the monitor.",
        "LG ULTRAGEAR+",
        "Monitor 1 · 3840×2160 120 Hz (Primary)",
        "Monitor 2",
        "2560×1440 60 Hz",
    ] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    let commands = click_in_dialog(&mut f, "Monitor 2");
    assert_eq!(picks(&commands), [Some("monitor-2")]);
    assert!(!starts(&commands), "it only chooses");
    assert!(f.no_dialog());
    keep_pick(&mut f, &commands);
    assert!(shows(&f, "Monitor 2") && !shows(&f, "PC default"));

    // And back to the PC's own choice.
    f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
    let commands = click_in_dialog(&mut f, "PC default");
    assert_eq!(picks(&commands), [None]);
    keep_pick(&mut f, &commands);
    assert!(shows(&f, "PC default"));

    // A press beside the list changes nothing.
    f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
    let commands = f.click_at(pos2(1270.0, 700.0), PRIMARY);
    assert!(picks(&commands).is_empty() && f.no_dialog());
}

const PRIMARY: egui::PointerButton = egui::PointerButton::Primary;

/// Walks to the button with Right, opens it, goes one down and chooses, with either way to press a
/// key; then checks that the focus is back on the button.
fn choose_by_keys(press: impl Fn(&mut Frames, Key) -> Vec<Command>) {
    let mut f = page_with(&TWO);
    assert!(focus_shows(&f, "Play"));
    press(&mut f, Key::ArrowRight);
    assert_eq!(f.l.focused_key.as_deref(), Some("monitor"));
    press(&mut f, Key::Enter);
    assert!(matches!(
        f.l.dialog,
        Dialog::MonitorMenu { play: false, .. }
    ));
    assert!(
        focus_shows(&f, "The PC picks the monitor."),
        "the choice in force has the focus"
    );
    press(&mut f, Key::ArrowDown);
    assert!(focus_shows(&f, "LG ULTRAGEAR+"), "{:?}", focused_row(&f));
    let commands = press(&mut f, Key::Enter);
    assert_eq!(picks(&commands), [Some("monitor-1")]);
    assert!(f.no_dialog());
    keep_pick(&mut f, &commands);
    assert_eq!(f.l.focused_key.as_deref(), Some("monitor"));
    assert!(focus_shows(&f, "LG ULTRAGEAR+"));

    // It opens on the monitor in force, and Back leaves it as it is.
    press(&mut f, Key::Enter);
    assert!(focus_shows(&f, "Monitor 1 · 3840×2160 120 Hz (Primary)"));
    let commands = press(&mut f, Key::Escape);
    assert!(picks(&commands).is_empty() && f.no_dialog());
    assert_eq!(f.l.focused_key.as_deref(), Some("monitor"));
    // Left is Play again.
    press(&mut f, Key::ArrowLeft);
    assert!(focus_shows(&f, "Play"));
}

#[test]
fn the_keyboard_picks_a_monitor() {
    choose_by_keys(|f, key| f.press(key));
}

#[test]
fn the_controllers_d_pad_picks_a_monitor() {
    choose_by_keys(|f, key| {
        let events = f.l.controller_key(&f.ctx, key);
        let mut commands = f.frame(events);
        commands.extend(f.settle());
        commands
    });
}

#[test]
fn a_tvs_remote_reaches_the_button_and_the_list() {
    let mut f = page_with(&TWO);
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(960.0, 540.0);
    f.settle();
    f.press(Key::ArrowRight);
    assert_eq!(f.l.focused_key.as_deref(), Some("monitor"));
    f.press(Key::Enter);
    f.press(Key::ArrowDown);
    let commands = f.press(Key::Enter);
    assert_eq!(picks(&commands), [Some("monitor-1")]);
}

/// The monitor that was picked may be off, or on another desk.
#[test]
fn a_picked_monitor_that_is_not_there_reads_as_the_pcs_choice() {
    let mut f = page_with(&TWO);
    f.hosts.list[0].record.launch_monitor = Some("gone".into());
    f.settle();
    assert!(shows(&f, "PC default"));
}

#[test]
fn the_monitors_are_read_when_the_page_opens_and_not_while_it_stays() {
    let mut f = game_page_with_profiles(&[]);
    // A PC without the feature is never asked.
    f.l.launch_monitors = true;
    assert_eq!(reads(&f.settle()), 0);

    offer_monitors(&mut f, &TWO);
    f.hosts.list[0].native.launch_monitors = Default::default();
    let asked = f.frame(Vec::new());
    assert_eq!(reads(&asked), 1);
    f.hosts.list[0].native.launch_monitors.asked(Instant::now());
    assert_eq!(reads(&f.settle()), 0, "one is on its way");
    f.hosts.list[0]
        .native
        .launch_monitors
        .answered(Err("no answer".into()));
    assert_eq!(reads(&f.settle()), 0, "no retry by itself");

    // However long the page stays open.
    let long_ago = Instant::now().checked_sub(Duration::from_secs(60));
    f.hosts.list[0].native.launch_monitors.at = long_ago;
    assert_eq!(reads(&f.settle()), 0);

    // Opened again it asks again, but not for an answer of just now.
    let (host, app) = (f.hosts.list[0].id, 1000);
    f.l.go(Screen::Home);
    f.settle();
    f.l.go(Screen::Game { host, app });
    assert!(reads(&f.frame(Vec::new())) == 1);
    f.hosts.list[0].native.launch_monitors.at = Some(Instant::now());
    f.l.go(Screen::Home);
    f.settle();
    f.l.go(Screen::Game { host, app });
    assert_eq!(reads(&f.settle()), 0);
}

fn library_menu(f: &mut Frames, app: u32) {
    let menu = Dialog::GameMenu {
        host: f.hosts.list[0].id,
        game: GameTarget::Library {
            app,
            favourite: false,
        },
    };
    f.l.open_menu(menu, Anchor::Center, String::new());
    f.settle();
}

fn with_apps(f: &mut Frames, count: u32) {
    let apps = (0..count)
        .map(|n| nightjar_policy::http::App {
            name: format!("Game {n:02}"),
            uuid: format!("install-{n}"),
            ..game(1000 + n as i32)
        })
        .collect();
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(apps));
}

#[test]
fn a_cards_menu_plays_on_the_monitor_picked_there() {
    let mut f = home_with_games(2);
    with_apps(&mut f, 2);
    library_menu(&mut f, 1001);
    assert!(!shows(&f, "Play on monitor…"), "nothing to choose yet");
    f.press(Key::Escape);

    offer_monitors(&mut f, &TWO);
    library_menu(&mut f, 1001);
    click_in_dialog(&mut f, "Play on monitor…");
    assert!(
        matches!(f.l.dialog, Dialog::MonitorMenu { play: true, .. }),
        "{:?}",
        f.drawn
    );
    let commands = click_in_dialog(&mut f, "Monitor 2");
    let order: Vec<&str> = commands
        .iter()
        .filter_map(|command| match command {
            Command::PickMonitor { monitor, .. } => {
                assert_eq!(monitor.as_deref(), Some("monitor-2"));
                Some("pick")
            }
            Command::Launch {
                app: 1001,
                resume: false,
                ..
            } => Some("start"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["pick", "start"], "the start names what was picked");
    assert!(f.no_dialog());

    // The game's own page has the button beside Play.
    let (host, app) = (f.hosts.list[0].id, 1001);
    f.l.go(Screen::Game { host, app });
    f.settle();
    open_options(&mut f, "game-options");
    assert!(!shows(&f, "Play on monitor…"));
}

#[test]
fn playing_from_the_menu_asks_before_it_ends_another_game() {
    let mut f = home_with_games(2);
    with_apps(&mut f, 2);
    f.hosts.list[0].info = Some(answer(true, 1000));
    offer_monitors(&mut f, &TWO);
    library_menu(&mut f, 1001);
    click_in_dialog(&mut f, "Play on monitor…");
    let commands = click_in_dialog(&mut f, "LG ULTRAGEAR+");
    assert_eq!(picks(&commands), [Some("monitor-1")]);
    if f.hosts.list[0].confirms_replacement() {
        assert!(starts(&commands), "the PC asks");
    } else {
        assert!(!starts(&commands));
        assert!(matches!(f.l.dialog, Dialog::ConfirmQuit { .. }));
    }
}

#[test]
fn a_pcs_own_list_offers_it_too() {
    let mut f = Frames::with(
        record("Desk", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![game(7), game(9)],
    );
    offer_monitors(&mut f, &TWO);
    let menu = Dialog::GameMenu {
        host: f.hosts.list[0].id,
        game: GameTarget::Classic { app: 9 },
    };
    f.l.open_menu(menu, Anchor::Center, String::new());
    f.settle();
    click_in_dialog(&mut f, "Play on monitor…");
    let commands = click_in_dialog(&mut f, "PC default");
    assert_eq!(picks(&commands), [None]);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Launch { app: 9, .. }))
    );
}

/// The PC's answer adds a row to an open menu: a press that began before it does what it was for.
#[test]
fn a_row_that_lands_under_a_held_button_takes_no_press() {
    let mut f = home_with_games(2);
    with_apps(&mut f, 2);
    offer_monitors(&mut f, &TWO);
    let list = f.hosts.list[0].native.launch_monitors.list.take();
    library_menu(&mut f, 1001);
    let at = last_text_at(&f, "Add to favourites");
    let event = |pressed| egui::Event::PointerButton {
        pos: at,
        button: PRIMARY,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    f.frame(vec![egui::Event::PointerMoved(at)]);
    f.frame(vec![event(true)]);
    f.hosts.list[0].native.launch_monitors.list = list;
    f.frame(Vec::new());
    f.frame(vec![event(false)]);
    f.settle();
    assert!(shows(&f, "Play on monitor…"), "{:?}", f.drawn);
    assert!(
        matches!(f.l.dialog, Dialog::GameMenu { .. }),
        "no monitors opened under the pointer"
    );
}

/// UIKit's action sheet as `ios_bridge/launcher.m` drives it: one for a menu that is not the one it
/// was opened for closes, and with it the choice the finger was about to make.
#[derive(Default)]
struct Sheet {
    menu: Option<u64>,
    rows: Vec<String>,
    tapped: Option<&'static str>,
}

thread_local! {
    static SHEET: std::cell::RefCell<Sheet> = std::cell::RefCell::default();
}

fn uikit_sheet(menu: u64, _: &str, rows: &[(&str, bool)], _: &str) -> Option<MenuOutcome> {
    SHEET.with_borrow_mut(|sheet| {
        let Some(shown) = sheet.menu else {
            sheet.menu = Some(menu);
            sheet.rows = rows.iter().map(|(row, _)| (*row).to_owned()).collect();
            return Some(MenuOutcome::Open);
        };
        let tapped = sheet.tapped.take();
        if shown != menu {
            sheet.menu = None;
            return Some(MenuOutcome::Dismissed);
        }
        let Some(tapped) = tapped else {
            return Some(MenuOutcome::Open);
        };
        sheet.menu = None;
        Some(MenuOutcome::Chosen(
            sheet.rows.iter().position(|row| row == tapped).unwrap(),
        ))
    })
}

fn tap_in_sheet(f: &mut Frames, row: &'static str) -> Vec<Command> {
    SHEET.with_borrow_mut(|sheet| sheet.tapped = Some(row));
    f.settle()
}

fn sheet_rows() -> Option<Vec<String>> {
    SHEET.with_borrow(|sheet| sheet.menu.map(|_| sheet.rows.clone()))
}

/// The home page of a phone, whose game menus are UIKit's.
fn phone_with_sheets() -> Frames {
    crate::platform_hooks::show_game_sheets_for_test(uikit_sheet);
    let mut f = home_with_games(2);
    f.l.ios = true;
    f.l.input_source = crate::input_source::InputSource::None;
    with_apps(&mut f, 2);
    f
}

const PLAY_ON: &str = "Play on monitor…";

/// The first menu of a card is what asks the PC for its monitors: the answer finds it open.
#[test]
fn an_open_ios_sheet_stays_when_the_monitors_arrive() {
    let mut f = phone_with_sheets();
    library_menu(&mut f, 1001);
    let first = sheet_rows().expect("UIKit shows the menu");
    assert!(first.iter().all(|row| row != PLAY_ON), "{first:?}");

    offer_monitors(&mut f, &TWO);
    f.settle();
    assert_eq!(sheet_rows(), Some(first), "the same sheet, the same rows");
    let commands = tap_in_sheet(&mut f, "Add to favourites");
    assert!(
        commands
            .iter()
            .any(|command| matches!(command, Command::ToggleFavourite(_))),
        "a tap does what its row says"
    );
    assert!(f.no_dialog() && !starts(&commands));

    // The next one offers them.
    library_menu(&mut f, 1001);
    assert_eq!(sheet_rows().expect("a sheet")[1], PLAY_ON);
    tap_in_sheet(&mut f, PLAY_ON);
    assert!(matches!(f.l.dialog, Dialog::MonitorMenu { play: true, .. }));
}

#[test]
fn an_open_ios_sheet_stays_when_the_monitors_go() {
    let mut f = phone_with_sheets();
    offer_monitors(&mut f, &TWO);
    library_menu(&mut f, 1001);
    let first = sheet_rows().expect("UIKit shows the menu");
    assert_eq!(first[1], PLAY_ON);

    change_list(&mut f, |list| list.monitors.truncate(1));
    f.settle();
    assert_eq!(sheet_rows(), Some(first));
    let commands = tap_in_sheet(&mut f, PLAY_ON);
    assert!(f.no_dialog(), "nothing is left to choose from");
    assert!(!starts(&commands) && picks(&commands).is_empty());
    library_menu(&mut f, 1001);
    assert!(sheet_rows().unwrap().iter().all(|row| row != PLAY_ON));
}

#[test]
fn the_list_closes_when_the_choice_goes_away() {
    let mut f = page_with(&TWO);
    f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
    assert!(!f.no_dialog());
    change_list(&mut f, |list| list.monitors.truncate(1));
    let commands = f.settle();
    assert!(f.no_dialog() && picks(&commands).is_empty());
    assert!(pill_is_gone(&mut f));
}

#[test]
fn every_window_and_language_holds_the_button_and_the_list() {
    use crate::config::Language;
    let long = "An Unusually Long Monitor Name That Goes On And On";
    for language in [
        Language::English,
        Language::German,
        Language::French,
        Language::Russian,
    ] {
        for size in [
            vec2(1280.0, 720.0),
            vec2(960.0, 540.0),
            vec2(720.0, 480.0),
            vec2(412.0, 915.0),
            vec2(360.0, 640.0),
        ] {
            let what = format!("{language:?} {size:?}");
            let mut f = page_with(&[long, ""]);
            f.l.settings.language = language;
            f.hosts.list[0].record.launch_monitor = Some("monitor-1".into());
            f.size = size;
            f.settle();
            f.settle();
            assert_fits(&f, &what, false);
            let buttons =
                ["game-play", "game-monitor", "game-star", "game-options"].map(|id| at_id(&f, id));
            for (n, one) in buttons.iter().enumerate() {
                for other in &buttons[n + 1..] {
                    assert!(!one.intersects(*other), "{what}: {buttons:?}");
                }
            }
            f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
            assert!(
                matches!(f.l.dialog, Dialog::MonitorMenu { .. }),
                "{what} opens"
            );
            assert_fits(&f, &what, false);
        }
    }
}

#[test]
fn a_screen_reader_hears_the_monitor_and_which_one_is_chosen() {
    let mut f = page_with(&TWO);
    f.ctx.enable_accesskit();
    f.hosts.list[0].record.launch_monitor = Some("monitor-2".into());
    f.settle();
    let said =
        |f: &Frames| -> Vec<String> { read_out(f).into_iter().map(|(name, _)| name).collect() };
    assert!(
        said(&f).iter().any(|name| name == "Monitor: Monitor 2"),
        "{:?}",
        said(&f)
    );
    f.click_at(at_id(&f, "game-monitor").center(), PRIMARY);
    assert!(
        said(&f)
            .iter()
            .any(|name| name == "LG ULTRAGEAR+, Monitor 1 · 3840×2160 120 Hz (Primary)"),
        "{:?}",
        said(&f)
    );
    let nodes = &f.access.as_ref().expect("a tree").nodes;
    let chosen: Vec<_> = nodes
        .iter()
        .filter(|(_, node)| node.toggled() == Some(egui::accesskit::Toggled::True))
        .filter_map(|(_, node)| node.label())
        .filter(|name| name.contains("Monitor") || name.contains("PC default"))
        .collect();
    assert_eq!(chosen, ["Monitor 2, 2560×1440 60 Hz"]);
}
