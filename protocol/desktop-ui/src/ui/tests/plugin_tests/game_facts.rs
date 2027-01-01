//! A game's page on Showcase: its art, its name, Play and one line of facts first, and About and Options one screen lower.
use super::placing::{SIZES, page, part};
use super::walking::{LOOKS, at, focus, keys, rest};
use super::*;
use nightjar_policy::game_info::cache::Facts;

const NAMES: [&str; 5] = [
    "Play time",
    "Last played",
    "Time to beat",
    "Critic rating",
    "Released",
];

/// The names of the facts on the first screen and where they stand, from left to right.
fn line(f: &Frames) -> Vec<(&str, Rect)> {
    let mut line: Vec<_> = f
        .placed
        .iter()
        .filter(|(text, at, _)| NAMES.contains(&text.as_str()) && at.bottom() < f.size.y)
        .map(|(text, at, _)| (text.as_str(), *at))
        .collect();
    line.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    line
}

fn names(f: &Frames) -> Vec<&str> {
    line(f).into_iter().map(|(name, _)| name).collect()
}

fn games(f: &mut Frames) -> &mut Vec<rubylight_native_api::library::Game> {
    &mut Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap()).games
}

/// Everything the line can say is known of every game.
fn all_known(f: &mut Frames) {
    for game in games(f) {
        game.playtime_minutes = Some(2520);
        game.last_played = Some(home::unix_now());
    }
    f.hosts.list[0].native.playtime_minutes = Default::default();
    f.hosts.list[0].native.last_played = Default::default();
    let titles: Vec<_> = games(f).iter().map(|g| g.title.clone()).collect();
    for title in titles {
        let key = nightjar_policy::game_info::names::key(&title, None);
        Arc::make_mut(&mut f.hosts.facts).entry(key).or_default();
    }
    for facts in Arc::make_mut(&mut f.hosts.facts).values_mut() {
        facts.normally = Some(26 * 3600);
        facts.aggregated_rating = Some(94);
        facts.release_year = Some(2024);
    }
    rest(f);
}

fn shows(f: &Frames, words: &str) -> bool {
    f.drawn.iter().any(|text| text == words)
}

#[test]
fn plugin_showcase_opens_a_game_on_one_line_of_facts() {
    for (form, size) in SIZES {
        for title in [
            None,
            Some("The Lantern Keepers of the Long Northern Winter"),
        ] {
            let mut f = page(form, size, "showcase", "en", true);
            if let Some(title) = title {
                games(&mut f)
                    .iter_mut()
                    .for_each(|g| g.title = title.into());
            }
            all_known(&mut f);
            let what = format!("{form} {size:?} {title:?}");
            let line = line(&f);
            assert!(
                !line.is_empty() || size[1] < 480.,
                "{what}: no facts in {:?}",
                f.drawn
            );
            // What does not fit is left out from the end.
            let known: Vec<_> = line.iter().map(|(name, _)| *name).collect();
            assert_eq!(known, NAMES[..known.len()], "{what}");
            assert!(
                known.len() == 5 || size[0] < 560. || known.is_empty(),
                "{what}: {line:?}"
            );
            let (left, right) = frame::margins(&f.ctx);
            let foot = f.size.y - frame::planned_foot(&f.ctx);
            let buttons = ["game-play", "game-star", "game-options"]
                .map(|id| part(&f, id).unwrap())
                .into_iter()
                .reduce(Rect::union)
                .unwrap();
            assert!(buttons.bottom() <= foot, "{what}: {buttons:?}");
            for (name, at) in &line {
                assert!(at.top() > buttons.bottom(), "{what}: {name} {at:?}");
                assert!(at.bottom() <= foot, "{what}: {name} {at:?} over {foot}");
                assert!(
                    at.left() >= left && at.right() <= f.size.x - right,
                    "{what}: {name} {at:?}"
                );
                assert_eq!(at.top(), line[0].1.top(), "{what}");
            }
            for two in line.windows(2) {
                assert!(two[0].1.right() + 8. < two[1].1.left(), "{what}: {two:?}");
            }
            // The words keep clear of the way back.
            if let Some(back) = part(&f, "back") {
                let name = part(&f, "game-title").unwrap();
                assert!(!name.intersects(back), "{what}: {name:?} over {back:?}");
            }
            for below in ["About", "Stream settings"] {
                let first = f
                    .placed
                    .iter()
                    .any(|(text, at, _)| text == below && at.top() < f.size.y);
                assert!(!first, "{what}: {below} is on the first screen");
            }
        }
    }
}

#[test]
fn plugin_showcase_goes_down_to_a_games_options_and_back_to_play() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [1280., 800.]),
        ("desktop", [852., 393.]),
        ("tablet", [750., 832.]),
        ("phone", [412., 915.]),
    ] {
        let what = format!("{form} {size:?}");
        let mut f = keys(form, size, "showcase", "en", true);
        // A game that does not run can be asked for on a monitor, so it has one button more.
        f.hosts.list[0].info.as_mut().unwrap().current_game = 0;
        games(&mut f).iter_mut().for_each(|g| g.running = false);
        offer_monitors(&mut f, &["Odyssey G9", "Living room TV"]);
        rest(&mut f);
        for from in ["play", "monitor", "favourite", "options"] {
            focus(&mut f, from);
            rest(&mut f);
            assert_eq!(f.l.page_scrolled, 0., "{what} {from}");
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
            assert_eq!(at(&f), "stream", "{what} from {from}");
            let second = f.l.page_scrolled;
            assert!((second - f.size.y).abs() < 1., "{what}: at {second}");
            assert!(shows(&f, "About") && shows(&f, "Options"), "{what}");
            pad_press(&mut f, Key::ArrowUp);
            rest(&mut f);
            assert_eq!(at(&f), "play", "{what} from {from}");
            assert_eq!(f.l.page_scrolled, 0., "{what} from {from}");
        }
        // The rows under the first one are left one by one.
        pad_press(&mut f, Key::ArrowDown);
        pad_press(&mut f, Key::Enter);
        pad_press(&mut f, Key::ArrowDown);
        let second = at(&f);
        assert!(
            !["stream", "play"].contains(&second.as_str()),
            "{what}: {second}"
        );
        pad_press(&mut f, Key::ArrowUp);
        assert_eq!(at(&f), "stream", "{what} over {second}");
        pad_press(&mut f, Key::ArrowDown);
        pad_press(&mut f, Key::Escape);
        rest(&mut f);
        assert_eq!(at(&f), "play", "{what}: Back");
        assert_eq!(f.l.page_scrolled, 0., "{what}: Back");
        assert!(matches!(f.l.screen, Screen::Game { .. }), "{what}");
        pad_press(&mut f, Key::Escape);
        assert_eq!(f.l.screen, Screen::Home, "{what}: Back from Play");
    }
}

/// An open menu has the arrow keys, and a finger's Back leaves the page wherever that is.
#[test]
fn plugin_showcases_second_screen_takes_no_other_keys() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", true);
    focus(&mut f, "options");
    pad_press(&mut f, Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    pad_press(&mut f, Key::ArrowDown);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    assert_eq!(f.l.page_scrolled, 0.);

    let mut f = page("phone", [412., 915.], "showcase", "en", true);
    focus(&mut f, "stream");
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
}

#[test]
fn plugin_showcase_resumes_a_running_game_from_its_first_screen() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [874., 402.]),
        ("phone", [402., 874.]),
    ] {
        let mut f = keys(form, size, "showcase", "en", true);
        all_known(&mut f);
        assert!(shows(&f, "Resume"), "{form}: {:?}", f.drawn);
        let on = format!("Running on {}", f.hosts.list[0].display_name());
        assert!(shows(&f, &on), "{form}: {:?}", f.drawn);
        assert!(shows(&f, "42 h") && shows(&f, "Today"), "{form}");
        assert_eq!(at(&f), "play", "{form}");
        let sent = f.press(Key::Enter);
        let starts = sent.iter().any(|c| matches!(c, Command::Launch { .. }));
        assert!(starts, "{form}: Play does nothing");
    }
}

#[test]
fn plugin_showcase_walks_the_page_of_a_game_that_is_not_installed() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [1280., 800.]),
        ("phone", [402., 874.]),
    ] {
        let mut f = keys(form, size, "showcase", "en", false);
        f.hosts.list[0].info.as_mut().unwrap().current_game = 0;
        for game in games(&mut f) {
            game.installed = Some(false);
            game.running = false;
        }
        let host = f.hosts.list[0].id;
        let app = demo::FIRST_APP + 3;
        f.l.open(Screen::Game { host, app });
        all_known(&mut f);
        let line = format!(
            "Not installed\u{a0}\u{b7} {}",
            f.hosts.list[0].display_name()
        );
        assert!(shows(&f, &line), "{form}: {:?}", f.drawn);
        assert!(names(&f).len() >= 3, "{form}: {:?}", f.drawn);
        // Play is off, so the first button beside it stands in for it.
        assert_eq!(at(&f), "favourite", "{form}");
        pad_press(&mut f, Key::ArrowDown);
        rest(&mut f);
        assert_eq!(at(&f), "stream", "{form}");
        for key in [Key::ArrowUp, Key::Escape] {
            pad_press(&mut f, key);
            rest(&mut f);
            assert_eq!(at(&f), "favourite", "{form} {key:?}");
            assert_eq!(f.l.page_scrolled, 0., "{form} {key:?}");
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
        }
    }
}

#[test]
fn plugin_showcase_leaves_out_the_facts_nobody_knows() {
    let mut f = page("desktop", [1280., 800.], "showcase", "en", true);
    all_known(&mut f);
    assert_eq!(names(&f), NAMES);
    let play = part(&f, "game-play").unwrap();
    for facts in Arc::make_mut(&mut f.hosts.facts).values_mut() {
        *facts = Facts {
            release_year: Some(2024),
            ..Default::default()
        };
    }
    rest(&mut f);
    assert_eq!(names(&f), ["Play time", "Last played", "Released"]);
    f.hosts.facts = Default::default();
    for game in games(&mut f) {
        (game.playtime_minutes, game.last_played) = (None, Some(0));
    }
    f.hosts.list[0].native.playtime_minutes = Default::default();
    f.hosts.list[0].native.last_played = Default::default();
    rest(&mut f);
    assert!(names(&f).is_empty(), "{:?}", names(&f));
    assert_eq!(part(&f, "game-play").unwrap(), play, "Play stays in place");
}

/// Every other look, and Nightjar's own, has About on the first screen of a large window as before.
#[test]
fn plugin_other_looks_keep_their_games_page_in_one_piece() {
    for look in LOOKS {
        let f = page("desktop", [1280., 800.], look, "en", true);
        let about = f.placed.iter().find(|(text, ..)| text == "About");
        let first = about.is_some_and(|(_, at, _)| at.bottom() < f.size.y);
        assert_eq!(first, look != "showcase", "{look}: {about:?}");
    }
}

#[test]
fn plugin_the_last_day_is_said_in_a_few_words() {
    let day = |at: u64| crate::console::played_day(at, 864_000, |at| (at / 86_400) as i64);
    assert_eq!(day(0), None);
    assert_eq!(day(864_000).as_deref(), Some("Today"));
    assert_eq!(day(777_600).as_deref(), Some("Yesterday"));
    assert_eq!(day(604_800).as_deref(), Some("3 days ago"));
}
