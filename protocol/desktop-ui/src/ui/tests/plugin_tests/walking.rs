//! Every look walked with the arrow keys, as a controller, a remote and a keyboard walk it: from any game up to Play and the
//! bar, and down again to where the player was.
use super::placing::{first_game, in_row, page, part};
use super::*;

/// What has the focus: the key the page keeps for it.
fn at(f: &Frames) -> String {
    f.l.focused_key.clone().unwrap_or_default()
}

/// A page the player walks with keys.
fn keys(form: &str, size: [f32; 2], look: &str, language: &str, game: bool) -> Frames {
    let mut f = page(form, size, look, language, game);
    if f.l.input_source == crate::input_source::InputSource::None {
        f.l.input_source = crate::input_source::InputSource::Keyboard;
        // The hints at the foot come with the first key.
        f.settle();
    }
    f
}

fn focus(f: &mut Frames, key: &str) {
    f.l.restore_key = Some(key.to_owned());
    f.settle();
    assert_eq!(at(f), key, "the focus comes where it is sent");
}

/// The keys of the row that `key` stands in, from its first card on.
fn row(f: &mut Frames, key: &str) -> Vec<String> {
    focus(f, key);
    let mut row = vec![key.to_owned()];
    loop {
        pad_press(f, Key::ArrowRight);
        let next = at(f);
        if row.contains(&next) || row.len() == 12 {
            return row;
        }
        row.push(next);
    }
}

/// Presses `key` until `there`, at most `most` times. Everything the focus came by.
fn go(f: &mut Frames, key: Key, most: usize, there: impl Fn(&str) -> bool) -> Vec<String> {
    let mut by = Vec::new();
    while by.len() < most {
        pad_press(f, key);
        by.push(at(f));
        if there(by.last().unwrap()) {
            break;
        }
    }
    by
}

const WALKED: [(&str, [f32; 2]); 5] = [
    ("desktop", [1920., 1080.]),
    ("desktop", [1280., 720.]),
    ("tablet", [832., 750.]),
    ("tablet", [750., 832.]),
    ("tv", [960., 540.]),
];
const LOOKS: [&str; 6] = ["", "almanac", "high-score", "ledger", "pebble", "showcase"];

/// From any game Up leads to Play and on to the bar, and Down comes back the same way to the same game. Sideways the focus
/// stays in its row.
#[test]
fn plugin_arrow_keys_reach_play_and_the_bar_from_every_game() {
    let mut faults = Vec::new();
    for (form, size) in WALKED {
        for look in LOOKS {
            let mut f = keys(form, size, look, "en", false);
            let what = format!("{form} {size:?} {look}");
            if part(&f, "hero-play").is_none() || crate::ui::frame::dock(&f.ctx) > 0. {
                continue;
            }
            // A phone has its destinations at the foot.
            let phone = crate::ui::frame::Form::of(&f.ctx) == crate::ui::frame::Form::Phone;
            focus(&mut f, "hero-play");
            let first = go(&mut f, Key::ArrowDown, 1, |_| true).remove(0);
            let shelf = first.split(':').next().unwrap().to_owned();
            let cards = row(&mut f, &first);
            // The game to continue is the first of the recent ones.
            let same = |key: &str| {
                let kind = key.split(':').next().unwrap();
                kind == shelf || kind == "recent" && shelf == "continue"
            };
            if cards.len() < 2 && look != "ledger" || !cards.iter().all(|key| same(key)) {
                faults.push(format!("{what}: the row {cards:?}"));
            }
            for n in [0, cards.len() / 2, cards.len() - 1] {
                let card = &cards[n];
                focus(&mut f, card);
                let play = go(&mut f, Key::ArrowUp, 2, |key| key == "hero-play");
                let (mut bar, mut down) = (Vec::new(), Vec::new());
                if !phone {
                    bar = go(&mut f, Key::ArrowUp, 3, |key| key.starts_with("top-"));
                    let most = if look.is_empty() { 3 } else { 1 };
                    down = go(&mut f, Key::ArrowDown, most, |key| {
                        key.starts_with("hero-") && key != "hero-cover"
                    });
                }
                let back = go(&mut f, Key::ArrowDown, 1, |key| key == card);
                let ends = |by: &[String], key: &str| by.last().is_some_and(|k| k.starts_with(key));
                if !ends(&play, "hero-play")
                    || !phone && (!ends(&bar, "top-") || !ends(&down, "hero-"))
                    || !ends(&back, card)
                {
                    faults.push(format!(
                        "{what}: from {n} up {play:?} {bar:?}, down {down:?} {back:?}"
                    ));
                }
                focus(&mut f, card);
                let game = |key: &str| key.contains(':') && !key.starts_with("heading:");
                let down = go(&mut f, Key::ArrowDown, 2, game);
                let up = go(&mut f, Key::ArrowUp, 2, game);
                // From a shorter row it is the game over its last one, as in Nightjar's own look.
                let last = n + 1 == cards.len();
                let back = ends(&up, card) || last && same(up.last().unwrap());
                if !game(down.last().unwrap()) || !back {
                    faults.push(format!("{what}: from {n} down {down:?} and up {up:?}"));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The same on a game's page, whose stage has more buttons.
#[test]
fn plugin_arrow_keys_reach_the_bar_from_a_games_page() {
    let mut faults = Vec::new();
    for (form, size) in WALKED {
        for look in LOOKS {
            let mut f = keys(form, size, look, "en", true);
            if crate::ui::frame::Form::of(&f.ctx) == crate::ui::frame::Form::Phone {
                continue;
            }
            // Nightjar's own look goes down to whichever button of the stage is nearest.
            let own = look.is_empty();
            let stage = |key: &str| key == "play" || own && ["favourite", "options"].contains(&key);
            for from in ["play", "favourite"] {
                focus(&mut f, from);
                let up = go(&mut f, Key::ArrowUp, 3, |key| key.starts_with("top-"));
                let down = go(&mut f, Key::ArrowDown, if own { 3 } else { 1 }, stage);
                if !up.last().unwrap().starts_with("top-") || !stage(down.last().unwrap()) {
                    faults.push(format!(
                        "{form} {size:?} {look}: from {from} up {up:?}, down {down:?}"
                    ));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The game the stage of Home shows.
fn shown(f: &Frames) -> String {
    f.l.hero
        .as_ref()
        .expect("a game on the stage")
        .title
        .clone()
}

fn rest(f: &mut Frames) {
    (0..3).for_each(|_| drop(f.settle()));
}

/// Four games of the first shelf: their focus keys and names.
fn first_shelf(f: &mut Frames) -> Vec<(String, String)> {
    first_game(f);
    let first = at(f);
    let mut keys = row(f, &first);
    keys.truncate(4);
    let mut found = Vec::new();
    for key in keys {
        focus(f, &key);
        rest(f);
        found.push((key, shown(f)));
    }
    found
}

/// The stage turns to the game that has the focus after a short rest, with its name, its artwork and Play.
#[test]
fn plugin_showcase_turns_to_the_game_with_the_focus() {
    for (form, size) in [
        ("desktop", [1920., 1080.]),
        ("tablet", [832., 750.]),
        ("phone", [412., 915.]),
    ] {
        let mut f = keys(form, size, "showcase", "en", false);
        let first = shown(&f);
        let games = first_shelf(&mut f);
        let names: Vec<_> = games.iter().map(|(_, name)| name.as_str()).collect();
        assert!(
            names.windows(2).all(|pair| pair[0] != pair[1]),
            "{form}: {names:?}"
        );
        assert!(names.contains(&first.as_str()), "{form} began with {first}");
        // Quick steps ask for nothing on their way.
        focus(&mut f, &games[0].0);
        rest(&mut f);
        f.frame(tap_key(Key::ArrowRight).to_vec());
        f.frame(tap_key(Key::ArrowRight).to_vec());
        assert_eq!(shown(&f), names[0], "{form}: not at once");
        rest(&mut f);
        assert_eq!(shown(&f), names[2], "{form}: where the focus rests");
        // Up before it rested: Play is for the game the player came from.
        f.frame(tap_key(Key::ArrowLeft).to_vec());
        f.frame(Vec::new());
        f.l.restore_key = Some("hero-play".into());
        rest(&mut f);
        assert_eq!(at(&f), "hero-play");
        assert_eq!(shown(&f), names[1], "{form}: Play is for the last game");
    }
    // The others have a card for the game to continue there, as Nightjar's own look has.
    let mut f = keys("desktop", [1920., 1080.], "almanac", "en", false);
    let first = shown(&f);
    first_game(&mut f);
    pad_press(&mut f, Key::ArrowRight);
    rest(&mut f);
    assert_eq!(shown(&f), first);
}

/// A pointer that rests on a game is at it. One on its way to Play is not at the games it crosses.
#[test]
fn plugin_showcase_turns_to_the_game_under_the_pointer() {
    let mut f = keys("desktop", [1920., 1080.], "showcase", "en", false);
    let names: Vec<_> = first_shelf(&mut f).into_iter().map(|game| game.1).collect();
    focus(&mut f, "hero-play");
    let first = first_game(&mut f);
    let second = in_row(&mut f, first, 2).expect("two games").center();
    let third = second + (second - first.center());
    f.l.follow = Default::default();
    f.l.input_source = crate::input_source::InputSource::None;
    f.settle();
    let start = shown(&f);
    let above = |x: f32| pos2(x, first.top() - 200.);
    for at in [third, second, above(second.x)] {
        f.frame(vec![egui::Event::PointerMoved(at)]);
    }
    rest(&mut f);
    assert_eq!(shown(&f), start, "only passing");
    f.frame(vec![egui::Event::PointerMoved(third)]);
    rest(&mut f);
    assert_eq!(shown(&f), names[2], "at the third game");
    f.frame(vec![egui::Event::PointerMoved(above(third.x))]);
    rest(&mut f);
    assert_eq!(shown(&f), names[2], "Play is for it now");
}

/// What stands under the stage keeps its place while the stage turns from game to game, whatever their names and facts need.
#[test]
fn plugin_showcase_keeps_its_height_from_game_to_game() {
    for (form, size) in super::placing::SIZES {
        for language in ["en", "de"] {
            let mut f = keys(form, size, "showcase", language, false);
            let games = first_shelf(&mut f);
            let heights: Vec<f32> = games
                .iter()
                .map(|(key, _)| {
                    focus(&mut f, key);
                    rest(&mut f);
                    let home = crate::ui::home::placed(&f.ctx).expect("a stage");
                    home.stage.height()
                })
                .collect();
            let what = format!("{form} {size:?} {language} {games:?} {heights:?}");
            assert!(heights.iter().all(|high| *high == heights[0]), "{what}");
        }
    }
}

/// On a phone Ledger's line stands over the destinations: Down goes through the games to it and on to them, never back to the top.
#[test]
fn plugin_down_goes_from_the_games_over_the_docked_line_to_the_destinations() {
    for size in [[412., 915.], [375., 667.]] {
        let mut f = keys("phone", size, "ledger", "en", false);
        assert!(crate::ui::frame::dock(&f.ctx) > 0., "{size:?}");
        first_game(&mut f);
        while !at(&f).starts_with("favourites:") && !at(&f).starts_with("top-") {
            let before = at(&f);
            pad_press(&mut f, Key::ArrowUp);
            if at(&f) == before {
                break;
            }
        }
        let place = |f: &Frames| {
            let id = f.ctx.memory(|m| m.focused()).expect("a focus");
            f.ctx
                .read_response(id)
                .expect("it is drawn")
                .rect
                .center()
                .y
        };
        let mut by = vec![at(&f)];
        let mut last = place(&f);
        while !(by.len() > 1 && at(&f).starts_with("top-")) {
            pad_press(&mut f, Key::ArrowDown);
            let now = at(&f);
            assert!(!by.contains(&now), "{size:?}: {now} again after {by:?}");
            // A list that scrolls keeps the row in one place, it never goes far up.
            assert!(
                place(&f) >= last - 130.,
                "{size:?}: {now} jumps up after {by:?}"
            );
            last = place(&f);
            by.push(now);
            assert!(by.len() < 80, "{size:?}: {by:?}");
        }
        assert_eq!(by[by.len() - 2], "hero-play", "{size:?}: {by:?}");
        let up = go(&mut f, Key::ArrowUp, 4, |key| key.contains(':'));
        assert!(
            up.len() > 1 && up.last().unwrap().contains(':'),
            "{size:?}: {up:?}"
        );
        assert!(
            up[..up.len() - 1]
                .iter()
                .all(|key| key.starts_with("hero-")),
            "{size:?}: {up:?}"
        );
    }
}

/// On a narrow page Options stands in a row under Play, and where the PC did not send its list Try again stands before it, with
/// Play off. Each of them is reached, and Down leads on from the last row.
#[test]
fn plugin_buttons_beside_and_under_play_are_reached() {
    let mut rows = 0;
    for look in LOOKS.into_iter().skip(1) {
        for (form, size, failed) in [
            ("phone", [187., 333.], false),
            ("phone", [320., 568.], true),
            ("tablet", [832., 750.], true),
            ("tv", [960., 540.], true),
        ] {
            let mut f = keys(form, size, look, "de", false);
            if failed {
                f.hosts.list[0].apps = crate::hosts::Apps::Failed("No answer".into());
            }
            f.settle();
            let ids = ["hero-play", "hero-retry", "hero-options"];
            let buttons: Vec<_> = ids
                .into_iter()
                .filter_map(|id| Some((id, part(&f, id)?)))
                .collect();
            assert_eq!(buttons.len(), 2 + usize::from(failed), "{look} {size:?}");
            let what = format!("{look} {form} {size:?}: {buttons:?}");
            let first = if failed { "hero-retry" } else { "hero-play" };
            let (mut seen, mut steps) = (vec![first.to_owned()], Vec::new());
            for n in 0..3 {
                let Some(start) = seen.get(n).cloned() else {
                    break;
                };
                for key in [Key::ArrowLeft, Key::ArrowRight, Key::ArrowDown] {
                    focus(&mut f, &start);
                    pad_press(&mut f, key);
                    let now = at(&f);
                    steps.push(format!("{start} {key:?} {now}"));
                    if ids.contains(&now.as_str()) && !seen.contains(&now) {
                        seen.push(now);
                    }
                }
            }
            assert_eq!(seen.len(), 2, "{what}: {steps:?}");
            let (play, last) = (buttons[0].1, buttons[buttons.len() - 1].1);
            let round = play.width() == play.height();
            let under = last.top() >= play.bottom() && !round && !failed;
            if under && crate::ui::frame::dock(&f.ctx) == 0. {
                rows += 1;
                focus(&mut f, "hero-play");
                pad_press(&mut f, Key::ArrowDown);
                assert!(
                    at(&f).starts_with("hero-"),
                    "{what}: Down passes to {}",
                    at(&f)
                );
                pad_press(&mut f, Key::ArrowDown);
                assert!(
                    !at(&f).starts_with("hero-"),
                    "{what}: and stays at {}",
                    at(&f)
                );
            }
        }
    }
    assert!(rows > 0, "no look had a second row");
}

/// Without a name for its PC a game cannot be a favourite: Left from Play passes the star that does nothing.
#[test]
fn plugin_left_from_a_round_play_never_loses_the_focus() {
    for size in [[1280., 800.], [412., 915.]] {
        let mut f = keys("desktop", size, "showcase", "en", true);
        f.hosts.list[0].record.unique_id = String::new();
        f.settle();
        focus(&mut f, "play");
        pad_press(&mut f, Key::ArrowLeft);
        let focused = f.ctx.memory(|m| m.focused());
        assert!(
            focused.is_some_and(|id| f.ctx.read_response(id).is_some_and(|r| r.enabled())),
            "{size:?}: {:?}",
            at(&f)
        );
        assert_ne!(focused, Some(Id::unique("game-star")), "{size:?}");
    }
}

/// Left of the first button is nothing on a TV with Showcase: its game's name is no stop on the way.
#[test]
fn plugin_left_of_favourite_stays_there_on_a_tv() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    focus(&mut f, "hero-star");
    for _ in 0..2 {
        pad_press(&mut f, Key::ArrowLeft);
        rest(&mut f);
        assert_eq!(at(&f), "hero-star");
    }
    pad_press(&mut f, Key::ArrowRight);
    assert_eq!(at(&f), "hero-play");
}

/// Without facts a game's name stands right over Play, and Play where it is with them.
#[test]
fn plugin_a_name_without_facts_is_close_to_play() {
    for (form, size) in [("tv", [960., 540.]), ("phone", [412., 915.])] {
        let mut f = keys(form, size, "showcase", "en", false);
        rest(&mut f);
        let play = part(&f, "hero-play").unwrap();
        let name = part(&f, "hero-cover").unwrap();
        f.hosts.facts = Default::default();
        let pc = &mut f.hosts.list[0];
        pc.info.as_mut().unwrap().current_game = 0;
        for game in &mut Arc::make_mut(pc.native.library.as_mut().unwrap()).games {
            game.running = false;
        }
        rest(&mut f);
        assert_eq!(part(&f, "hero-play").unwrap(), play, "{form}");
        let lower = part(&f, "hero-cover").unwrap();
        assert!(
            lower.center().y > name.center().y + 20.,
            "{form}: {lower:?}"
        );
        assert!(lower.bottom() < play.top(), "{form}: {lower:?}");
    }
}

/// On a TV the first row stands whole under Showcase's stage, over the hints: Down and Up move nothing.
#[test]
fn plugin_showcase_keeps_its_stage_when_the_focus_goes_to_the_first_row() {
    for (form, size) in [("tv", [960., 540.]), ("desktop", [1280., 800.])] {
        let mut f = keys(form, size, "showcase", "en", false);
        focus(&mut f, "hero-play");
        rest(&mut f);
        let play = part(&f, "hero-play").unwrap();
        for key in [Key::ArrowDown, Key::ArrowRight, Key::ArrowRight] {
            pad_press(&mut f, key);
            rest(&mut f);
            assert!(at(&f).contains(':'), "{form}: {}", at(&f));
            assert_eq!(f.l.page_scrolled, 0., "{form}: at {}", at(&f));
            assert_eq!(part(&f, "hero-play"), Some(play), "{form}");
        }
        let id = f.ctx.memory(|m| m.focused()).unwrap();
        let card = f.ctx.read_response(id).unwrap().rect;
        let foot = f.size.y - crate::ui::frame::planned_foot(&f.ctx);
        assert!(card.bottom() <= foot, "{form}: {card:?} over {foot}");
    }
}

/// A TV and a finger start on Play, a keyboard on the first game.
#[test]
fn plugin_showcase_starts_on_play_or_on_the_first_game() {
    for (form, size, game) in [
        ("tv", [960., 540.], false),
        ("desktop", [1280., 800.], true),
        ("desktop", [1920., 1080.], true),
        // The first row does not stand whole there.
        ("desktop", [852., 393.], false),
    ] {
        let f = keys(form, size, "showcase", "en", false);
        assert_eq!(at(&f).contains(':'), game, "{form} {size:?}: {}", at(&f));
        assert_eq!(f.l.page_scrolled, 0., "{form} {size:?}");
    }
}

/// Favourite and Options stand on both sides of Play, and the one with the focus says its name under it.
#[test]
fn plugin_showcase_has_favourite_and_options_beside_play_with_their_names() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [1280., 800.]),
        ("phone", [402., 874.]),
    ] {
        let mut f = keys(form, size, "showcase", "en", false);
        let ids = ["hero-star", "hero-play", "hero-options"];
        let [star, play, options] = ids.map(|id| part(&f, id).unwrap());
        assert!(star.right() < play.left() && play.right() < options.left());
        for (id, says) in ids
            .into_iter()
            .zip(["Add to favourites", "Resume", "Options"])
        {
            focus(&mut f, id);
            f.settle();
            let button = part(&f, id).unwrap();
            let under = f.placed.iter().any(|(text, at, _)| {
                text == says
                    && at.top() >= play.bottom()
                    && at.top() < play.bottom() + 30.
                    && (at.center().x - button.center().x).abs() < 1.
            });
            assert!(under, "{form}: no {says} under {id}, {:?}", f.drawn);
        }
        focus(&mut f, "hero-star");
        let sent = f.press(Key::Enter);
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::ToggleFavourite(_))),
            "{form}: Favourite does nothing"
        );
    }
}

/// About four wide cards stand beside each other in a window, however wide it is.
#[test]
fn plugin_showcase_has_four_cards_in_a_window() {
    for size in [[1280., 800.], [1920., 1080.], [2560., 1440.]] {
        let f = page("desktop", size, "showcase", "en", false);
        assert_eq!(f.l.look_cells(&f.ctx).unwrap().columns, 4, "{size:?}");
    }
}

/// The focus a page gives a controller to start from is not the finger's: Play keeps its word, whatever button has it.
#[test]
fn plugin_under_a_finger_only_play_has_its_word() {
    let mut f = keys("phone", [440., 956.], "showcase", "en", false);
    let mut context = crate::ui::safe_area::mobile_context(&f.ctx);
    (context.touch_device, context.finger) = (true, true);
    crate::ui::safe_area::set_mobile_context(&f.ctx, context);
    f.l.restore_key = Some("hero-options".into());
    rest(&mut f);
    assert_eq!(at(&f), "hero-options");
    let says = |word: &str| f.drawn.iter().any(|text| text == word);
    assert!(!says("Options"));
    assert!(says("Play") || says("Resume"));
}
