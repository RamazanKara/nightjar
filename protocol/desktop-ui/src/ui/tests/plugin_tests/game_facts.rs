//! A game's page on Showcase: its art, its name, Play and one line of facts first, and About and Options one screen lower.
use super::placing::{SIZES, page, part};
use super::walking::{LOOKS, at, focus, go, keys, rest};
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
            let [play, star] = ["game-play", "game-star"].map(|id| part(&f, id).unwrap());
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
            if from == "play" && star.top() >= play.bottom() {
                // The others stand under it.
                let under = at(&f);
                let others = ["monitor", "favourite", "options"];
                assert!(others.contains(&under.as_str()), "{what}: {under}");
                assert_eq!(f.l.page_scrolled, 0., "{what}");
                pad_press(&mut f, Key::ArrowUp);
                assert_eq!(at(&f), "play", "{what}");
                focus(&mut f, &under);
                pad_press(&mut f, Key::ArrowDown);
                rest(&mut f);
            }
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
        go(&mut f, Key::ArrowDown, 2, |key| key == "stream");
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

/// With large texts the first screen can be higher than the window: back on it, all of its top shows.
#[test]
fn plugin_the_way_back_to_play_shows_the_top_of_a_high_first_screen() {
    for (form, size) in [
        ("phone", [246., 437.]),
        ("phone", [246., 380.]),
        ("phone", [246., 350.]),
        ("phone", [246., 320.]),
        ("desktop", [420., 380.]),
        ("desktop", [420., 350.]),
        ("desktop", [420., 320.]),
    ] {
        let mut f = keys(form, size, "showcase", "de", true);
        offer_monitors(&mut f, &["Odyssey G9", "Living room TV"]);
        f.hosts.list[0].info.as_mut().unwrap().current_game = 0;
        games(&mut f).iter_mut().for_each(|g| g.running = false);
        all_known(&mut f);
        focus(&mut f, "options");
        pad_press(&mut f, Key::ArrowDown);
        rest(&mut f);
        assert_eq!(at(&f), "stream", "{form} {size:?}");
        pad_press(&mut f, Key::ArrowUp);
        rest(&mut f);
        assert_eq!(at(&f), "play", "{form} {size:?}");
        assert_eq!(f.l.page_scrolled, 0., "{form} {size:?}");
    }
}

/// Where the line of facts has no room, the lines at the name say what they say on every page.
#[test]
fn plugin_a_low_page_keeps_its_facts_at_the_name() {
    let mut without = 0;
    for (form, size) in SIZES.into_iter().chain([
        ("desktop", [853., 480.]),
        ("desktop", [700., 400.]),
        ("phone", [874., 402.]),
        ("phone", [667., 375.]),
        ("phone", [317., 560.]),
    ]) {
        let mut f = page(form, size, "showcase", "en", true);
        f.hosts.list[0].info.as_mut().unwrap().current_game = 0;
        games(&mut f).iter_mut().for_each(|g| g.running = false);
        all_known(&mut f);
        let name = part(&f, "game-title").unwrap();
        let played = f.placed.iter().filter(|(text, at, _)| {
            text.contains("played") && at.bottom() <= name.top() + 1. && at.top() >= 0.
        });
        let (line, over) = (!line(&f).is_empty(), played.count() > 0);
        assert_ne!(line, over, "{form} {size:?}: {:?}", f.placed);
        without += usize::from(!line);
        if let Some(back) = part(&f, "back") {
            assert!(!name.intersects(back), "{form} {size:?}");
        }
        let play = part(&f, "game-play").unwrap();
        let foot = f.size.y - frame::planned_foot(&f.ctx);
        assert!(play.bottom() <= foot, "{form} {size:?}: {play:?}");
    }
    assert!(without > 0, "{without}");
}

/// The mark at the foot is a button for a finger, a mouse and a screen reader, clear of the facts in every language.
#[test]
fn plugin_the_mark_at_the_foot_goes_down() {
    use crate::config::Language;
    for (form, size) in [("phone", [412., 915.]), ("desktop", [1280., 800.])] {
        for language in [Language::English, Language::Japanese] {
            let mut f = page(form, size, "showcase", "en", true);
            f.l.settings.language = language;
            f.ctx.enable_accesskit();
            all_known(&mut f);
            let more = part(&f, "game-more").unwrap();
            assert!(more.width() >= 44. && more.height() >= 34., "{more:?}");
            let fact = f
                .ctx
                .read_response(Id::unique(("game-fact", 0usize)))
                .unwrap();
            assert!(fact.rect.bottom() <= more.center().y - 12., "{form}");
            let tree = f.access.as_ref().unwrap();
            let id = Id::unique("game-more").accesskit_id();
            let node = tree.nodes.iter().find(|(node, _)| *node == id).unwrap();
            assert!(node.1.label().is_some_and(|name| !name.is_empty()));
            f.click_at(more.center(), egui::PointerButton::Primary);
            rest(&mut f);
            assert!((f.l.page_scrolled - f.size.y).abs() < 1., "{form}");
        }
    }
}

/// Taller letters get the room they take.
#[test]
fn plugin_the_line_of_facts_has_the_height_of_its_words() {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut output = ctx.run_ui(Default::default(), |ui| {
        let low = [("Play time", "42 h".to_owned())];
        let high = [("Play time", "42 h\n42 h".to_owned())];
        let [low, high] = [&low, &high].map(|facts| game::front::room(ui, facts));
        assert!(high > low + 10., "{low} {high}");
    });
    output.textures_delta.clear();
}

/// A look with similar games under About: Up from them goes back to Play.
#[test]
fn plugin_up_from_similar_games_goes_to_play() {
    let look =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/showcase/plugin.json");
    let look = std::fs::read_to_string(look).unwrap();
    let mut look: serde_json::Value = serde_json::from_str(&look).unwrap();
    look["id"] = "alike".into();
    look["game"]["blocks"] = serde_json::json!(["stream", "about", "alike"]);
    let file = std::env::temp_dir().join(format!("nightjar-alike-{}.json", std::process::id()));
    std::fs::write(&file, look.to_string()).unwrap();
    let mut first: Option<String> = None;
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [1280., 800.]),
        ("phone", [412., 915.]),
    ] {
        let mut f = keys(form, size, "", "en", true);
        f.l.plugins.preview(file.clone());
        rest(&mut f);
        all_known(&mut f);
        for facts in Arc::make_mut(&mut f.hosts.facts).values_mut() {
            facts.genres = vec!["Adventure".into()];
        }
        rest(&mut f);
        focus(&mut f, "options");
        pad_press(&mut f, Key::ArrowDown);
        rest(&mut f);
        match &first {
            Some(card) => focus(&mut f, card),
            None => pad_press(&mut f, Key::ArrowLeft),
        }
        rest(&mut f);
        first.get_or_insert(at(&f));
        assert!(at(&f).starts_with("alike:"), "{form}: {}", at(&f));
        pad_press(&mut f, Key::ArrowRight);
        assert!(at(&f).starts_with("alike:"), "{form}: {}", at(&f));
        pad_press(&mut f, Key::ArrowUp);
        rest(&mut f);
        assert_eq!(at(&f), "play", "{form}");
        assert_eq!(f.l.page_scrolled, 0., "{form}");
    }
    std::fs::remove_file(file).unwrap();
}
