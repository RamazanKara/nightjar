//! Split screen's setup page (`ui::split_screen`): what it starts and how it looks.

use super::*;

fn named(id: i32, name: &str) -> nightjar_policy::http::App {
    nightjar_policy::http::App {
        name: name.into(),
        ..game(id)
    }
}

/// Two paired PCs with their games, on the split screen page.
fn two_pcs() -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, true);
    l.go(Screen::SplitScreen);
    let mut hosts = Hosts::without_discovery(
        vec![
            record("Living room", true, false),
            record("Office", true, false),
        ],
        Arc::new(|| {}),
    );
    hosts.list[0].apps = Apps::Loaded(Arc::new(vec![named(1, "Racing"), named(2, "Puzzle")]));
    hosts.list[1].apps = Apps::Loaded(Arc::new(vec![named(7, "Shooter")]));
    let mut f = Frames::over(ctx, l, hosts);
    f.size = vec2(1280.0, 1400.0);
    f.settle();
    f
}

#[test]
fn the_page_puts_one_pc_on_each_side_and_waits_for_two_games() {
    let mut f = two_pcs();
    let (first, second) = (f.hosts.list[0].id, f.hosts.list[1].id);
    assert_eq!(f.l.split_draft.sides[0].host, Some(first));
    assert_eq!(f.l.split_draft.sides[1].host, Some(second));
    assert!(f.drawn.iter().any(|t| t == "Start split screen"));
    assert!(f.l.split_draft.setup().is_err(), "no games picked yet");
    f.l.split_draft.sides[0].app = Some(2);
    f.l.split_draft.sides[1].app = Some(7);
    f.l.split_draft.share = 60;
    f.settle();
    let setup = f.l.split_draft.setup().expect("ready to start");
    assert_eq!(
        (setup.sides[0].app, setup.sides[1].app, setup.share),
        (2, 7, 60)
    );
}

fn text_rect(f: &Frames, text: &str) -> Option<Rect> {
    f.placed
        .iter()
        .find(|(t, ..)| t == text)
        .map(|(_, rect, _)| *rect)
}

/// The row or button with the focus.
fn focused(f: &Frames) -> Rect {
    f.ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .expect("something has the focus")
        .rect
}

fn on(f: &Frames, text: &str) -> bool {
    let row = focused(f);
    text_rect(f, text).is_some_and(|t| {
        // A bar's rail has the focus for its whole row, its name to the left of it.
        row.contains(t.center())
            || (text.starts_with("Bitrate") && row.y_range().contains(t.center().y))
    })
}

/// Presses `key` until the row that says `text` has the focus.
fn press_to(f: &mut Frames, key: Key, text: &str) {
    for _ in 0..20 {
        if on(f, text) {
            return;
        }
        f.press(key);
        scrolled(f);
    }
    panic!("{key:?} does not reach {text}");
}

/// Lets the page come to rest where the focus took it.
fn scrolled(f: &mut Frames) {
    for _ in 0..12 {
        f.settle();
    }
}

fn with_games(f: &mut Frames) {
    f.l.split_draft.sides[0].app = Some(1);
    f.l.split_draft.sides[1].app = Some(7);
}

/// A window lower than the page: what the focus is on is always on the screen, below the top bar.
#[test]
fn a_controller_reaches_every_row_in_a_low_window() {
    for size in [vec2(1280.0, 720.0), vec2(960.0, 540.0), vec2(600.0, 640.0)] {
        let mut f = two_pcs();
        with_games(&mut f);
        f.l.split_draft.bitrate_kbps = 40_000;
        f.size = size;
        f.l.go(Screen::SplitScreen);
        scrolled(&mut f);
        assert!(
            on(&f, "Start split screen"),
            "a setup from last time is one press away"
        );
        let before = f.l.split_draft.clone();
        press_to(&mut f, Key::ArrowUp, "Layout");
        let mut rows = std::collections::BTreeSet::new();
        for _ in 0..20 {
            scrolled(&mut f);
            let rect = focused(&f);
            assert!(
                rect.top() >= 76.0 && rect.bottom() <= size.y,
                "{rect:?} is off a {size:?} window"
            );
            rows.insert(format!("{:?}", f.ctx.memory(|m| m.focused())));
            if on(&f, "Start split screen") {
                break;
            }
            f.press(Key::ArrowDown);
        }
        assert!(on(&f, "Start split screen"));
        // Five rows for the screen, a side's five (both sides' in one column), and Start.
        let expected = if size.x < 720.0 { 16 } else { 11 };
        assert_eq!(rows.len(), expected, "{size:?}");
        assert_eq!(f.l.split_draft, before, "walking past a control leaves it");
        let commands = f.press(Key::Enter);
        assert!(commands.iter().any(|c| matches!(c, Command::StartSplit(_))));
    }
}

#[test]
fn a_new_setup_starts_on_the_game_and_the_sides_are_beside_each_other() {
    let mut f = two_pcs();
    assert!(on(&f, "Pick a game"), "the first thing missing");
    // A opens the games, A again takes one, and the focus is back on the row.
    f.press(Key::Enter);
    f.press(Key::ArrowDown);
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, Some(2));
    assert!(on(&f, "Puzzle"));
    f.press(Key::ArrowRight);
    assert!(
        on(&f, "Pick a game"),
        "the other side's, one press to the right"
    );
    f.press(Key::Enter);
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[1].app, Some(7));
    press_to(&mut f, Key::ArrowDown, "Start split screen");
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::StartSplit(_))));
}

/// The lists share one sheet, and a long one after a short one is as tall as it needs.
#[test]
fn a_long_list_after_a_short_one_shows_every_choice() {
    let mut f = two_pcs();
    let games = ["Chess", "Golf", "Kart", "Maze", "Pong"];
    let games = games.iter().zip(20..).map(|(name, id)| named(id, name));
    f.hosts.list[1].apps = Apps::Loaded(Arc::new(games.collect()));
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![named(1, "Racing")]));
    f.settle();
    f.press(Key::Enter);
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, Some(1));
    f.press(Key::ArrowRight);
    f.press(Key::Enter);
    scrolled(&mut f);
    for name in ["Chess", "Golf", "Kart", "Maze", "Pong"] {
        assert!(
            f.placed
                .iter()
                .any(|(t, rect, clip)| t == name && clip.contains_rect(*rect)),
            "{name} is cut off"
        );
    }
}

/// Twelve games on the first side's PC, its list open.
fn long_list(source: crate::input_source::InputSource) -> Frames {
    let mut f = two_pcs();
    let games = (1..=12).map(|n| match n {
        7 => named(7, "Pokémon Showdown"),
        11 => named(11, "Showdown Racing"),
        n => named(n, &format!("Game {n}")),
    });
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(games.collect()));
    f.l.input_source = source;
    f.settle();
    assert!(on(&f, "Pick a game"));
    f.press(Key::Enter);
    scrolled(&mut f);
    f
}

fn types(f: &mut Frames, text: &str) {
    f.frame(vec![egui::Event::Text(text.into())]);
    f.settle();
}

fn shows(f: &Frames, text: &str) -> bool {
    f.drawn.iter().any(|t| t == text)
}

#[test]
fn typing_over_a_long_list_of_games_leaves_the_ones_it_finds() {
    let mut f = long_list(crate::input_source::InputSource::Keyboard);
    let field = focused(&f).min;
    types(&mut f, "show");
    assert!(shows(&f, "Pokémon Showdown") && shows(&f, "Showdown Racing"));
    assert!(!shows(&f, "Game 1"));
    assert_eq!(focused(&f).min, field, "the field stays in its place");
    types(&mut f, " poke");
    assert!(!shows(&f, "Showdown Racing"));
    // Down goes to what was found, and Enter takes that game, not the one at its place in the list.
    f.press(Key::ArrowDown);
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, Some(7));
    assert!(on(&f, "Pokémon Showdown"), "back on the row");
    // The next time the list is whole again.
    f.press(Key::Enter);
    f.settle();
    assert!(shows(&f, "Game 1"));
}

#[test]
fn enter_in_the_search_goes_to_the_games_and_a_search_without_hits_says_so() {
    let mut f = long_list(crate::input_source::InputSource::Keyboard);
    types(&mut f, "zzz");
    assert!(shows(&f, "No games match your search."));
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, None);
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::SplitScreen, "only the list closed");
    f.press(Key::Enter);
    f.settle();
    types(&mut f, "racing");
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, None, "nothing picked yet");
    f.press(Key::Enter);
    assert_eq!(f.l.split_draft.sides[0].app, Some(11));
}

/// A controller starts on the games, so no on-screen keyboard comes; Up leads to the search.
#[test]
fn a_controller_starts_on_the_games_and_reaches_the_search() {
    let pad = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    let mut f = long_list(pad);
    assert!(on(&f, "Game 1"));
    assert!(!f.ctx.text_edit_focused());
    f.press(Key::ArrowUp);
    f.settle();
    assert!(f.ctx.text_edit_focused());
    f.press(Key::ArrowDown);
    f.settle();
    assert!(on(&f, "Game 1"));
}

/// The pointer lights the lines, and passing over them does not take the keyboard from the search.
#[test]
fn a_pointer_over_the_games_leaves_the_search_typing() {
    let mut f = long_list(crate::input_source::InputSource::Keyboard);
    let line = text_rect(&f, "Game 3").expect("on the screen").center();
    f.frame(vec![egui::Event::PointerMoved(line)]);
    f.frame(vec![egui::Event::PointerMoved(line + vec2(3.0, 0.0))]);
    types(&mut f, "show");
    assert!(shows(&f, "Showdown Racing") && !shows(&f, "Game 3"));
}

#[test]
fn one_game_alone_has_no_search() {
    let mut f = two_pcs();
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.press(Key::Enter);
    f.settle();
    assert!(
        shows(&f, "Racing") && f.ctx.text_edit_focused(),
        "two games"
    );
    f.press(Key::Escape);
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![named(1, "Racing")]));
    f.settle();
    f.press(Key::Enter);
    f.settle();
    assert!(shows(&f, "Racing") && !f.ctx.text_edit_focused());
}

#[test]
fn b_closes_an_open_list_and_then_leaves_the_page() {
    let mut f = two_pcs();
    f.press(Key::Enter);
    assert!(f.drawn.iter().any(|t| t == "Racing"), "the list is open");
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::SplitScreen, "only the list closed");
    assert!(!f.drawn.iter().any(|t| t == "Racing"));
    assert!(on(&f, "Pick a game"));
    assert_eq!(f.l.split_draft.sides[0].app, None);
    f.press(Key::Escape);
    assert_ne!(f.l.screen, Screen::SplitScreen);
}

#[test]
fn start_goes_to_what_is_missing() {
    let mut f = two_pcs();
    f.l.split_draft.sides[0].app = Some(1);
    f.settle();
    press_to(&mut f, Key::ArrowDown, "Start split screen");
    let commands = f.press(Key::Enter);
    assert!(!commands.iter().any(|c| matches!(c, Command::StartSplit(_))));
    assert!(on(&f, "Pick a game"));
}

/// Both bars are one thing to land on, moved with left and right. The bitrate takes a typed number
/// too; the share does not.
#[test]
fn the_bars_move_with_left_and_right_and_the_bitrate_takes_a_number() {
    let mut f = two_pcs();
    with_games(&mut f);
    f.settle();
    let shows = |f: &Frames, text: &str| f.drawn.iter().any(|t| t == text);
    assert!(!shows(&f, "Bitrate"), "no bar while it is automatic");
    press_to(&mut f, Key::ArrowUp, "Automatic bitrate");
    f.press(Key::Enter);
    let started = f.l.split_draft.bitrate_kbps;
    assert!(started > 0, "from what Automatic gives");
    f.press(Key::ArrowDown);
    assert!(on(&f, "Bitrate"));
    f.press(Key::ArrowRight);
    let raised = f.l.split_draft.bitrate_kbps;
    assert!(raised > started);
    f.press(Key::ArrowDown);
    assert!(on(&f, "Bitrate share"), "one step down is the next row");
    f.press(Key::ArrowLeft);
    assert_eq!(f.l.split_draft.share, 45);
    f.press(Key::ArrowRight);
    f.press(Key::ArrowRight);
    assert_eq!(f.l.split_draft.share, 55);
    f.press(Key::Enter);
    assert!(!crate::ui::numpad::is_open(&f.ctx));
    f.frame(vec![egui::Event::Text("7".into())]);
    f.settle();
    assert_eq!(
        (f.l.split_draft.share, f.l.split_draft.bitrate_kbps),
        (55, raised)
    );
    // The bar follows the pointer too.
    let rail = focused(&f);
    f.click_at(
        pos2(rail.right() - 2.0, rail.center().y),
        egui::PointerButton::Primary,
    );
    assert_eq!(f.l.split_draft.share, 90);
    // Enter on the bitrate goes into its number, which takes typing; Down leaves it for the share.
    press_to(&mut f, Key::ArrowUp, "Bitrate");
    f.press(Key::Enter);
    f.frame(vec![egui::Event::Text("77.5".into())]);
    f.settle();
    f.press(Key::ArrowDown);
    scrolled(&mut f);
    assert_eq!(f.l.split_draft.bitrate_kbps, 77_500);
    assert!(on(&f, "Bitrate share"));
    // A controller's A opens the number pad instead.
    press_to(&mut f, Key::ArrowUp, "Bitrate");
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.press(Key::Enter);
    assert!(crate::ui::numpad::is_open(&f.ctx));
}

#[test]
fn home_offers_split_screen_beside_the_pc_picker() {
    let mut f = two_pcs();
    f.l.go(Screen::Home);
    f.settle();
    let button = Id::unique("top-split-screen");
    let split = f.ctx.read_response(button).expect("the button").rect;
    let bar_middle = split.center().y;
    assert!(bar_middle < 80.0, "in the top bar: {split:?}");
    f.click_at(split.center(), egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::SplitScreen);
    assert!(
        f.drawn.iter().any(|t| t == "Games") && f.l.place().is_none(),
        "Back leads to Games"
    );
    // The LG TV app plays one stream.
    f.l.tv = true;
    f.l.go(Screen::Home);
    f.settle();
    assert!(f.ctx.read_response(button).is_none());
    f.l.tv = false;
    // With one PC the page behind it says that it takes two.
    f.hosts.list.pop();
    f.l.go(Screen::Home);
    f.settle();
    let split = f.ctx.read_response(button).expect("with one PC").rect;
    f.click_at(split.center(), egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::SplitScreen);
    // Without a paired PC there is nothing to play yet.
    f.hosts.list.pop();
    f.l.go(Screen::Home);
    f.settle();
    assert!(f.ctx.read_response(button).is_none());
}

#[test]
fn split_screen_needs_two_paired_pcs() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, true);
    l.go(Screen::SplitScreen);
    let hosts = Hosts::without_discovery(vec![record("Living room", true, false)], Arc::new(|| {}));
    let mut f = Frames::over(ctx, l, hosts);
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|t| t.contains("Split screen needs two paired PCs"))
    );
    assert!(!f.drawn.iter().any(|t| t == "Start split screen"));
    // The way to a second one, first for a controller.
    f.press(Key::Enter);
    f.settle();
    assert!(matches!(f.l.dialog, Dialog::AddHost { .. }));
}

#[test]
#[ignore = "writes PNGs with NIGHTJAR_SHOTS"]
fn split_screen_page_screenshots() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut f = two_pcs();
    f.shots = true;
    f.size = vec2(1280.0, 800.0);
    f.settle();
    f.shoot(&dir, "split-setup-empty");
    f.press(Key::Enter);
    f.shoot(&dir, "split-setup-list");
    f.press(Key::Escape);
    with_games(&mut f);
    f.l.split_draft.share = 65;
    f.l.go(Screen::SplitScreen);
    f.settle();
    scrolled(&mut f);
    f.shoot(&dir, "split-setup-ready");
    let mut long = long_list(crate::input_source::InputSource::Keyboard);
    long.shots = true;
    long.size = f.size;
    long.settle();
    long.shoot(&dir, "split-setup-games");
    types(&mut long, "show");
    long.shoot(&dir, "split-setup-search");
    types(&mut long, "zzz");
    long.shoot(&dir, "split-setup-search-none");
    f.l.split_draft.bitrate_kbps = 60_000;
    f.settle();
    press_to(&mut f, Key::ArrowUp, "Bitrate");
    f.shoot(&dir, "split-setup-bitrate");
    f.size = vec2(600.0, 900.0);
    f.l.split_draft.layout = nightjar_policy::split_screen::Layout::TopBottom;
    f.settle();
    f.shoot(&dir, "split-setup-narrow");
    f.size = vec2(1280.0, 800.0);
    f.l.settings.language = crate::config::Language::German;
    f.settle();
    f.shoot(&dir, "split-setup-german");
    f.l.settings.language = crate::config::Language::English;
    f.l.go(Screen::Home);
    f.size = vec2(1280.0, 800.0);
    f.settle();
    f.shoot(&dir, "split-home");
    f.size = vec2(420.0, 800.0);
    f.settle();
    f.shoot(&dir, "split-home-narrow");
}
