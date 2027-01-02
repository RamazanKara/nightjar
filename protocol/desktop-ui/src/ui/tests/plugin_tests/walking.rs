//! Every look walked with the arrow keys, as a controller, a remote and a keyboard walk it: from any game up to Play and the
//! bar, and down again to where the player was.
use super::placing::{first_game, in_row, page, part};
use super::*;

/// What has the focus: the key the page keeps for it.
pub(super) fn at(f: &Frames) -> String {
    f.l.focused_key.clone().unwrap_or_default()
}

/// A page the player walks with keys.
pub(super) fn keys(form: &str, size: [f32; 2], look: &str, language: &str, game: bool) -> Frames {
    let mut f = page(form, size, look, language, game);
    if f.l.input_source == crate::input_source::InputSource::None {
        f.l.input_source = crate::input_source::InputSource::Keyboard;
        // The hints at the foot come with the first key.
        f.settle();
    }
    f
}

pub(super) fn focus(f: &mut Frames, key: &str) {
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
pub(super) fn go(
    f: &mut Frames,
    key: Key,
    most: usize,
    there: impl Fn(&str) -> bool,
) -> Vec<String> {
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
pub(super) const LOOKS: [&str; 6] = [
    "",
    "almanac",
    "high-score",
    "ledger",
    "panorama",
    "showcase",
];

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
                if f.l
                    .plugins
                    .look
                    .as_ref()
                    .is_some_and(|p| p.parts.art_is_page())
                {
                    assert_eq!(down, std::slice::from_ref(card), "{what}: no second shelf");
                    continue;
                }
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
pub(super) fn shown(f: &Frames) -> String {
    f.l.hero
        .as_ref()
        .expect("a game on the stage")
        .title
        .clone()
}

pub(super) fn rest(f: &mut Frames) {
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
    for look in ["showcase", "panorama"] {
        for (form, size) in [
            ("desktop", [1920., 1080.]),
            ("tablet", [832., 750.]),
            ("phone", [412., 915.]),
        ] {
            let mut f = keys(form, size, look, "en", false);
            let first = shown(&f);
            let games = first_shelf(&mut f);
            let names: Vec<_> = games.iter().map(|(_, name)| name.as_str()).collect();
            assert!(
                names.windows(2).all(|pair| pair[0] != pair[1]),
                "{look} {form}: {names:?}"
            );
            assert!(
                names.contains(&first.as_str()),
                "{look} {form} began with {first}"
            );
            // Quick steps ask for nothing on their way.
            focus(&mut f, &games[0].0);
            rest(&mut f);
            f.frame(tap_key(Key::ArrowRight).to_vec());
            f.frame(tap_key(Key::ArrowRight).to_vec());
            assert_eq!(shown(&f), names[0], "{look} {form}: not at once");
            rest(&mut f);
            assert_eq!(shown(&f), names[2], "{look} {form}: where the focus rests");
            // Up before it rested: Play is for the game the player came from.
            f.frame(tap_key(Key::ArrowLeft).to_vec());
            f.frame(Vec::new());
            f.l.restore_key = Some("hero-play".into());
            rest(&mut f);
            assert_eq!(at(&f), "hero-play");
            assert_eq!(
                shown(&f),
                names[1],
                "{look} {form}: Play is for the last game"
            );
        }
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
    for look in ["showcase", "panorama"] {
        let mut f = keys("desktop", [1920., 1080.], look, "en", false);
        let games = first_shelf(&mut f);
        // Down now returns to the last game. Start the pointer walk at the first one.
        focus(&mut f, &games[0].0);
        let names: Vec<_> = games.into_iter().map(|game| game.1).collect();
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
        assert_eq!(shown(&f), start, "{look}: only passing");
        f.frame(vec![egui::Event::PointerMoved(third)]);
        rest(&mut f);
        assert_eq!(shown(&f), names[2], "{look}: at the third game");
        f.frame(vec![egui::Event::PointerMoved(above(third.x))]);
        rest(&mut f);
        assert_eq!(shown(&f), names[2], "{look}: Play is for it now");
    }
}

/// What stands under the stage keeps its place while the stage turns from game to game, whatever their names and facts need.
#[test]
fn plugin_showcase_keeps_its_height_from_game_to_game() {
    for look in ["showcase", "panorama"] {
        for (form, size) in super::placing::SIZES {
            for language in ["en", "de"] {
                let mut f = keys(form, size, look, language, false);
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
                let what = format!("{look} {form} {size:?} {language} {games:?} {heights:?}");
                assert!(heights.iter().all(|high| *high == heights[0]), "{what}");
            }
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

#[test]
fn panorama_one_step_keeps_the_row_and_uses_loaded_pictures() {
    let mut f = keys("tv", [960., 540.], "panorama", "en", false);
    // Demo textures arrive directly. A real cache hit also records the version the PC supplied.
    let pc = &mut f.hosts.list[0];
    pc.art_versions = Arc::new(
        pc.art
            .keys()
            .map(|&app| (app, pc.cover_version(app).to_owned()))
            .collect(),
    );
    let first = first_game(&mut f);
    rest(&mut f);
    let title = shown(&f);
    assert_eq!(f.drawn.iter().filter(|s| **s == title).count(), 1);
    let mut commands = f.press(Key::ArrowRight);
    commands.extend(f.settle());
    commands.extend(f.settle());
    let second = first_game(&mut f);
    assert_ne!(shown(&f), title);
    assert_eq!(first.y_range(), second.y_range());
    assert!(second.left() > first.right());
    assert!(commands.iter().all(|c| !matches!(
        c,
        Command::RequestArt { .. } | Command::RequestHeroArt { .. }
    )));
    assert_eq!(f.drawn.iter().filter(|s| **s == shown(&f)).count(), 1);
}

#[test]
fn panorama_switch_and_icons_fit_a_narrow_screen() {
    for size in [[320., 676.], [288., 570.], [375., 416.]] {
        let f = keys("phone", size, "panorama", "de", false);
        let mut edge = 0.0;
        for key in [
            "home-all",
            "home-favourites",
            "home-everything",
            "home-view",
        ] {
            let at = part(&f, key).unwrap();
            assert!(
                at.left() >= edge - 0.5 && at.right() <= size[0] + 0.5,
                "{size:?} {key} {at:?} after {edge}"
            );
            assert!(at.width() >= 48.0 && at.height() >= 48.0);
            edge = at.right();
        }
    }
}

#[test]
fn panorama_half_open_arrows_follow_the_columns() {
    use crate::ui::safe_area::{Duo, MobileContext, set_mobile_context};
    let mut f = keys("tablet", [750., 1000.], "panorama", "en", false);
    let fold = Rect::from_min_size(pos2(0., 460.), vec2(750., 35.));
    set_mobile_context(
        &f.ctx,
        MobileContext {
            touch_device: true,
            duo: Some(Duo {
                fold: Some(fold),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    rest(&mut f);
    let first = first_game(&mut f);
    assert!(first.top() >= fold.bottom());
    pad_press(&mut f, Key::ArrowRight);
    let next = first_game(&mut f);
    assert!(
        next.left() > first.right() && next.top() == first.top(),
        "{first:?} to {next:?}"
    );
    pad_press(&mut f, Key::ArrowDown);
    let below = first_game(&mut f);
    assert!(below.left() == next.left() && below.top() > next.bottom());
    pad_press(&mut f, Key::ArrowUp);
    assert_eq!(first_game(&mut f), next);
    pad_press(&mut f, Key::ArrowUp);
    assert_eq!(at(&f), "home-all");
    pad_press(&mut f, Key::ArrowUp);
    assert_eq!(at(&f), "hero-play");
}

#[test]
fn panorama_keeps_a_hidden_session_in_reach_even_when_it_is_alone() {
    for alone in [false, true] {
        let mut f = keys("desktop", [1280., 800.], "panorama", "en", false);
        let id = f.hosts.list[0].id;
        let app = demo::FIRST_APP + 3;
        if alone {
            f.hosts.list.truncate(1);
            let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
            library.games.retain(|g| g.app_id == app);
            library.revision.push_str("-only");
        }
        f.l.hidden_games = crate::console::hide_keys(&f.l.library_sources(&f.hosts), id, app);
        rest(&mut f);
        let key = format!("continue:{id}:{app}");
        assert_eq!(
            f.drawn.iter().filter(|s| **s == shown(&f)).count(),
            1,
            "the hidden game keeps its cover"
        );
        focus(&mut f, "hero-play");
        pad_press(&mut f, Key::ArrowDown);
        assert_eq!(at(&f), key);
        if !alone {
            pad_press(&mut f, Key::ArrowRight);
            assert_ne!(at(&f), key);
            pad_press(&mut f, Key::ArrowLeft);
            assert_eq!(at(&f), key);
        }
        pad_press(&mut f, Key::ArrowUp);
        assert_eq!(at(&f), "hero-play");
    }
}

#[test]
fn panorama_view_replaces_the_favourites_strip() {
    for layout in [HomeLayout::Grid, HomeLayout::List, HomeLayout::Rows] {
        let mut f = keys("desktop", [1280., 800.], "panorama", "en", false);
        focus(&mut f, "home-favourites");
        pad_press(&mut f, Key::Enter);
        rest(&mut f);
        let mut view = f.l.home_view();
        view.layout = layout;
        if layout == HomeLayout::Rows {
            view.group = HomeGroup::Installation;
        }
        f.l.change_view(view, &mut Vec::new());
        rest(&mut f);
        assert!(part(&f, "home-favourites").is_none(), "{layout:?}");
        let card = first_game(&mut f);
        assert!(!at(&f).starts_with("favourite:"), "{}", at(&f));
        if layout == HomeLayout::Rows {
            assert!(
                f.placed.iter().any(|(text, rect, _)| {
                    !text.is_empty()
                        && card.contains(rect.center())
                        && rect.center().y > card.bottom() - 48.
                }),
                "missing caption {card:?}"
            );
        }
    }
}

#[test]
fn panorama_announces_the_game_before_the_actions_and_distinguishes_the_library() {
    let mut f = keys("desktop", [1280., 800.], "panorama", "en", false);
    f.ctx.enable_accesskit();
    rest(&mut f);
    let update = f.access.as_ref().unwrap();
    let nodes: std::collections::HashMap<_, _> =
        update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let mut order = Vec::new();
    let mut stack = vec![update.tree.as_ref().unwrap().root];
    while let Some(id) = stack.pop() {
        order.push(id);
        stack.extend(nodes[&id].children().iter().rev().copied());
    }
    let id = |key: &str| Id::unique(key).accesskit_id();
    let at = |key| order.iter().position(|node| *node == id(key)).unwrap();
    assert!(at("hero-cover") < at("hero-play") && at("hero-play") < at("home-all"));
    assert!(
        nodes[&id("hero-cover")]
            .label()
            .unwrap()
            .contains("Running on")
    );
    assert_eq!(nodes[&id("home-all")].label(), Some("All games"));
    assert_eq!(nodes[&id("home-everything")].label(), Some("Open library"));
}

#[test]
fn panorama_reuses_the_projection_when_walking_two_thousand_games() {
    let mut f = keys("tv", [960., 540.], "panorama", "en", false);
    let pc = &mut f.hosts.list[0];
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    let mut game = library.games[0].clone();
    game.running = false;
    game.game_id = None;
    for n in 0..2000 {
        game.app_id = 5000 + n;
        game.install_id = format!("sample-{n}");
        game.title = format!("Sample {n}");
        library.games.push(game.clone());
    }
    library.revision.push_str("-large");
    rest(&mut f);
    let original = f.l.strip_projection();
    assert!(original.0 >= 2000);
    first_game(&mut f);
    for _ in 0..5 {
        let before = at(&f);
        pad_press(&mut f, Key::ArrowRight);
        assert_ne!(before, at(&f));
        assert_eq!(f.l.strip_projection(), original);
    }
    let mut view = f.l.home_view();
    view.order = HomeOrder::Ascending;
    f.l.change_view(view, &mut Vec::new());
    rest(&mut f);
    assert_ne!(f.l.strip_projection(), original);
}

#[test]
fn panorama_game_profile_starts_at_play_and_returns_there() {
    use crate::config::{Overrides, Profile};
    for (form, size) in [
        ("phone", [393., 852.]),
        ("tablet", [750., 832.]),
        ("desktop", [1280., 800.]),
        ("tv", [960., 540.]),
    ] {
        let mut f = keys(form, size, "panorama", "en", false);
        f.l.profiles.entries = vec![Profile::new(1, "Couch", Overrides::default())];
        f.settle();
        assert!(part(&f, "hero-profile").is_none());
        let before = part(&f, "hero-play").unwrap();
        f.l.profiles.entries.push(Profile::new(
            2,
            "Living room, 120 fps",
            Overrides::default(),
        ));
        f.settle();
        let play = part(&f, "hero-play").unwrap();
        let button = part(&f, "hero-profile").unwrap();
        let options = part(&f, "hero-options").unwrap();
        assert_eq!(play.y_range(), button.y_range());
        assert_eq!(before.left(), play.left());
        assert!(
            play.right() < button.left() && button.right() < options.left(),
            "{form} {play:?} {button:?} {options:?}"
        );
        focus(&mut f, "hero-play");
        pad_press(&mut f, Key::ArrowRight);
        assert_eq!(at(&f), "hero-profile");
        pad_press(&mut f, Key::Enter);
        assert!(matches!(f.l.dialog, Dialog::GameProfile { .. }));
        assert!(f.drawn.iter().any(|s| s == "Living room, 120 fps"));
        assert!(f.drawn.iter().any(|s| s == "Manage profiles"));
        let commands = f.press(Key::Escape);
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, Command::SetGameProfile { .. }))
        );
        assert_eq!(at(&f), "hero-play");
        f.click_at(button.center(), egui::PointerButton::Primary);
        f.settle();
        f.press(Key::ArrowDown);
        let commands = f.press(Key::Enter);
        assert!(
            commands.iter().any(|c| matches!(
                c,
                Command::SetGameProfile {
                    profile: Some(1),
                    ..
                }
            )),
            "{form}"
        );
        assert_eq!(at(&f), "hero-play");
    }
}

#[test]
fn panorama_game_profile_gets_a_row_at_large_zoom() {
    use crate::config::{Overrides, Profile};
    let mut f = keys("phone", [360. / 1.3, 780. / 1.3], "panorama", "en", false);
    f.l.auto_zoom = Some(130);
    f.l.profiles.entries = vec![
        Profile::new(1, "Couch", Overrides::default()),
        Profile::new(2, "Desk", Overrides::default()),
    ];
    rest(&mut f);
    let play = part(&f, "hero-play").unwrap();
    let button = part(&f, "hero-profile").unwrap();
    let options = part(&f, "hero-options").unwrap();
    assert!(f.drawn.iter().any(|s| s == "Automatic"));
    assert!(button.top() > play.bottom());
    assert_eq!(button.height(), play.height());
    assert_eq!(button.left(), play.left());
    assert_eq!(button.right(), options.right());
    focus(&mut f, "hero-play");
    pad_press(&mut f, Key::ArrowRight);
    assert_eq!(at(&f), "hero-options");
    pad_press(&mut f, Key::ArrowLeft);
    assert_eq!(at(&f), "hero-play");
    pad_press(&mut f, Key::ArrowDown);
    assert_eq!(at(&f), "hero-profile");
    pad_press(&mut f, Key::ArrowLeft);
    assert_eq!(at(&f), "hero-profile");
    pad_press(&mut f, Key::ArrowUp);
    assert_eq!(at(&f), "hero-play");
    pad_press(&mut f, Key::ArrowDown);
    pad_press(&mut f, Key::Enter);
    pad_press(&mut f, Key::ArrowDown);
    let commands = f.press(Key::Enter);
    let Some(Command::SetGameProfile {
        host,
        app,
        profile: Some(1),
    }) = commands
        .iter()
        .find(|c| matches!(c, Command::SetGameProfile { .. }))
    else {
        panic!("no profile choice");
    };
    f.hosts.get_mut(*host).unwrap().record.save_app_profile(
        &app.uuid,
        app.id,
        &app.name,
        Some(&f.l.profiles.entries[0]),
    );
    rest(&mut f);
    assert!(f.drawn.iter().any(|s| s == "Couch"));
    assert_eq!(part(&f, "hero-profile"), Some(button));
}

#[test]
fn panorama_game_profile_focus_round_trip() {
    use crate::config::{Language, Overrides, Profile};
    for (form, width, height) in [
        ("phone", 393., 852.),
        ("desktop", 1280., 800.),
        ("tv", 1920., 1080.),
        ("desktop", 3840., 2160.),
        ("tv", 3840., 2160.),
    ] {
        let window = egui::vec2(width, height);
        let highest = crate::ui::viewport_scale::fitted(400, || Some(window));
        for zoom in [100, 200, highest] {
            for language in [Language::English, Language::German, Language::Russian] {
                let scale = zoom as f32 / 100.;
                let mut f = keys(
                    form,
                    [width / scale, height / scale],
                    "panorama",
                    "en",
                    false,
                );
                f.window = Some(window);
                f.l.settings.ui_zoom = zoom;
                f.l.settings.language = language;
                f.l.profiles.entries = vec![
                    Profile::new(1, "Desk", Overrides::default()),
                    Profile::new(2, "Couch", Overrides::default()),
                ];
                rest(&mut f);
                assert_eq!(f.ctx.zoom_factor(), scale, "{form} {zoom}");
                let play = part(&f, "hero-play").unwrap();
                let button = part(&f, "hero-profile").unwrap();
                let below = button.top() > play.bottom();
                let case = format!("{form} {language:?} {zoom} {play:?} {button:?}");
                focus(&mut f, "hero-play");
                pad_press(
                    &mut f,
                    if below {
                        Key::ArrowDown
                    } else {
                        Key::ArrowRight
                    },
                );
                assert_eq!(at(&f), "hero-profile", "{case}");
                pad_press(&mut f, Key::ArrowDown);
                let strip = at(&f).starts_with("home-");
                if strip {
                    pad_press(&mut f, Key::ArrowDown);
                }
                assert!(at(&f).contains(":game:"), "{case} {}", at(&f));
                pad_press(&mut f, Key::ArrowUp);
                if strip {
                    pad_press(&mut f, Key::ArrowUp);
                }
                if below {
                    assert_eq!(at(&f), "hero-profile", "{case}");
                    pad_press(&mut f, Key::ArrowUp);
                }
                assert_eq!(at(&f), "hero-play", "{case}");
                // The page can scroll as a whole to bring the covers into view.
                let offset = part(&f, "hero-play").unwrap().min - play.min;
                assert_eq!(
                    part(&f, "hero-profile"),
                    Some(button.translate(offset)),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn panorama_game_profile_menu_survives_a_row_but_not_its_pc_or_last_choice() {
    use crate::config::{Overrides, Profile};
    for (lose_pc, empty) in [(false, false), (true, false), (true, true)] {
        let mut f = keys("tv", [960., 540.], "panorama", "en", false);
        f.l.profiles.entries = vec![
            Profile::new(1, "A", Overrides::default()),
            Profile::new(2, "B", Overrides::default()),
            Profile::new(3, "C", Overrides::default()),
        ];
        rest(&mut f);
        focus(&mut f, "hero-profile");
        pad_press(&mut f, Key::Enter);
        for _ in 0..4 {
            pad_press(&mut f, Key::ArrowDown);
        }
        f.l.profiles.entries.pop();
        rest(&mut f);
        assert!(f.ctx.memory(|m| m.focused().is_some()));
        pad_press(&mut f, Key::Enter);
        assert_eq!(f.l.screen, Screen::Profiles);
        f.press(Key::Escape);
        rest(&mut f);
        focus(&mut f, "hero-profile");
        pad_press(&mut f, Key::Enter);
        if lose_pc {
            let Dialog::GameProfile { host, .. } = f.l.dialog else {
                panic!("no menu")
            };
            let i = f.hosts.list.iter().position(|h| h.id == host).unwrap();
            let removed = f.hosts.list.remove(i);
            if !empty {
                // A second PC still offers the game, so Home still has a Play button.
                f.hosts.list[0].native.library = removed.native.library;
                f.hosts.list[0].apps = removed.apps;
            }
        } else {
            f.l.profiles.entries.pop();
        }
        rest(&mut f);
        assert!(matches!(f.l.dialog, Dialog::None));
        if empty {
            assert!(part(&f, "hero-play").is_none());
            assert_eq!(at(&f), "empty-library-refresh");
        } else {
            assert_eq!(at(&f), "hero-play");
        }
    }
}

#[test]
fn panorama_game_profile_tracks_refresh_and_removal() {
    use crate::{config::Profile, hosts::Apps};
    let mut f = keys("tv", [960., 540.], "panorama", "en", false);
    f.l.profiles.entries = vec![
        Profile::new(1, "A", Default::default()),
        Profile::new(2, "B", Default::default()),
    ];
    rest(&mut f);
    focus(&mut f, "hero-profile");
    pad_press(&mut f, Key::Enter);
    let Dialog::GameProfile { host, ref app, .. } = f.l.dialog else {
        panic!("no menu")
    };
    let uuid = app.uuid.clone();
    let Apps::Loaded(apps) = &mut f.hosts.get_mut(host).unwrap().apps else {
        panic!()
    };
    let app = Arc::make_mut(apps)
        .iter_mut()
        .find(|a| a.uuid == uuid)
        .unwrap();
    app.name = "Renamed".into();
    rest(&mut f);
    assert!(matches!(&f.l.dialog, Dialog::GameProfile { app, .. } if app.name == "Renamed"));
    let Apps::Loaded(apps) = &mut f.hosts.get_mut(host).unwrap().apps else {
        panic!()
    };
    Arc::make_mut(apps).retain(|a| a.uuid != uuid);
    rest(&mut f);
    assert!(matches!(f.l.dialog, Dialog::None));
    // The cover remains, but its launch target is missing. Home offers Retry instead of Play.
    assert_eq!(at(&f), "hero-retry");
}

#[test]
fn panorama_game_profile_second_pc_has_its_own_row() {
    use crate::config::Profile;
    let mut f = keys("desktop", [1280., 800.], "panorama", "en", false);
    f.l.profiles.entries = vec![
        Profile::new(1, "A", Default::default()),
        Profile::new(2, "B", Default::default()),
    ];
    f.hosts.list[1].native.library = f.hosts.list[0].native.library.clone();
    f.hosts.list[1].apps = f.hosts.list[0].apps.clone();
    let second = f.hosts.list[1].id;
    f.l.go(Screen::Game {
        host: second,
        app: demo::FIRST_APP + 3,
    });
    rest(&mut f);
    focus(&mut f, "stream");
    pad_press(&mut f, Key::Enter);
    rest(&mut f);
    focus(&mut f, "game-profile");
    pad_press(&mut f, Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::GameProfile { host, .. } if host == second));
    f.press(Key::ArrowDown);
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(
        |c| matches!(c, Command::SetGameProfile { host, profile: Some(1), .. } if *host == second)
    ));
    assert_eq!(f.l.profiles.active, None);
}

/// Whether Quit game stands on the page.
fn quit_there(f: &Frames) -> bool {
    part(f, "game-quit").is_some()
}

/// The page's game runs on its PC, or no longer does.
pub(super) fn runs(f: &mut Frames, running: bool) {
    let Screen::Game { app, .. } = f.l.screen else {
        panic!("a game's page");
    };
    let pc = &mut f.hosts.list[0];
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    let mut now = 0;
    for game in &mut library.games {
        game.running = running && game.app_id == app;
        if game.running {
            now = app as i32;
        }
    }
    pc.info.as_mut().unwrap().current_game = now;
    f.settle();
    f.settle();
}

fn quits(command: &Command) -> bool {
    matches!(command, Command::QuitApp { .. } | Command::CloseGame(_))
}

/// Quit game stands beside a round Play only while the game runs, and the other looks keep it in Options.
#[test]
fn plugin_quit_game_stands_beside_a_round_play_while_the_game_runs() {
    for look in LOOKS {
        let mut f = keys("tv", [960., 540.], look, "en", true);
        runs(&mut f, false);
        assert!(!quit_there(&f), "{look}: nothing to quit");
        runs(&mut f, true);
        assert_eq!(
            quit_there(&f),
            matches!(look, "showcase" | "panorama"),
            "{look}"
        );
    }
}

/// Right from Play leads over Options to Quit game, which asks first. Cancel goes back to it.
#[test]
fn plugin_quit_game_asks_first_and_cancel_goes_back_to_it() {
    for (form, size) in [("tv", [960., 540.]), ("phone", [412., 915.])] {
        for screens in [false, true] {
            let what = format!("{form} screens={screens}");
            let mut f = keys(form, size, "showcase", "en", true);
            if screens {
                offer_monitors(&mut f, &["Odyssey G9", "Living room TV"]);
            }
            runs(&mut f, true);
            focus(&mut f, "play");
            let by = go(&mut f, Key::ArrowRight, 2, |key| key == "game-quit");
            assert_eq!(by, ["options", "game-quit"], "{what}");
            let mut commands = f.press(Key::Enter);
            commands.extend(f.settle());
            assert!(
                !commands.iter().any(quits),
                "{what}: nothing before the answer"
            );
            let asks = matches!(
                f.l.dialog,
                Dialog::ConfirmQuit { start: None, .. } | Dialog::ConfirmClose { .. }
            );
            assert!(asks, "{what}: {:?}", f.drawn);
            f.press(Key::Escape);
            f.settle();
            assert!(matches!(f.l.dialog, Dialog::None), "{what}");
            assert_eq!(at(&f), "game-quit", "{what}: after Cancel");
            assert!(
                f.ctx.memory(|m| m.has_focus(Id::unique("game-quit"))),
                "{what}"
            );
        }
    }
}

/// When the game ends its button goes, and the focus on it goes to Play: after a yes, by itself, and under the question.
#[test]
fn plugin_quit_game_leaves_the_focus_to_play_when_the_game_ends() {
    for way in ["yes", "itself", "question"] {
        let mut f = keys("tv", [960., 540.], "showcase", "en", true);
        runs(&mut f, true);
        focus(&mut f, "game-quit");
        if way != "itself" {
            f.press(Key::Enter);
            f.settle();
        }
        if way == "yes" {
            let commands = click_text(&mut f, "Quit game");
            assert!(commands.iter().any(quits));
            f.hosts.list[0].native.acting = true;
            f.settle();
            assert!(!quit_there(&f), "not twice");
            f.hosts.list[0].native.acting = false;
        }
        runs(&mut f, false);
        if way == "question" {
            f.press(Key::Escape);
            f.settle();
        }
        assert!(!quit_there(&f), "{way}");
        assert_eq!(at(&f), "play", "{way}");
        assert!(
            f.ctx.memory(|m| m.has_focus(Id::unique("game-play"))),
            "{way}"
        );
    }
}

/// A controller and a keyboard follow the same visible neighbours, even with a monitor
/// selector and the per-game profile row in Stream settings.
fn walk_showcase_quit(form: &str, window: [f32; 2]) {
    use crate::config::Profile;
    for zoom in [100, 130] {
        let scale = zoom as f32 / 100.;
        for language in ["en", "de", "ru"] {
            for monitors in [false, true] {
                for profiles in [false, true] {
                    let case = format!(
                        "{form} {zoom}% {language} monitors={monitors} profiles={profiles}"
                    );
                    let mut f = keys(form, window.map(|v| v / scale), "showcase", language, true);
                    if language == "ru" {
                        f.l.settings.language = crate::config::Language::Russian;
                    }
                    f.window = Some(window.into());
                    f.l.settings.ui_zoom = zoom;
                    if monitors {
                        offer_monitors(&mut f, &["Desk", "Living room TV"]);
                    }
                    if profiles {
                        f.l.profiles.entries = vec![
                            Profile::new(1, "Desk", Default::default()),
                            Profile::new(2, "Couch", Default::default()),
                        ];
                    }
                    runs(&mut f, false);
                    assert_eq!(f.ctx.zoom_factor(), scale, "{case}");
                    rest(&mut f);
                    let play = part(&f, "game-play").unwrap();
                    assert!(!quit_there(&f), "{case}");
                    runs(&mut f, true);
                    assert_eq!(at(&f), "play", "{case}");
                    rest(&mut f);
                    let now = part(&f, "game-play").unwrap();
                    assert_eq!(play, now, "{case}");
                    let below = part(&f, "game-star").unwrap().top() >= now.bottom();
                    assert_eq!(part(&f, "game-monitor").is_some(), monitors, "{case}");
                    let screen = Rect::from_min_size(Pos2::ZERO, f.size);
                    let mut buttons = vec![now];
                    for id in ["game-monitor", "game-star", "game-options", "game-quit"] {
                        if id == "game-monitor" && !monitors {
                            continue;
                        }
                        let rect = part(&f, id).unwrap();
                        assert!(
                            screen.contains_rect(rect)
                                && buttons.iter().all(|other| !other.intersects(rect)),
                            "{case}: {id} {rect:?} alongside {buttons:?}"
                        );
                        buttons.push(rect);
                    }
                    assert!(screen.contains_rect(now), "{case}");
                    walk_running_game(&mut f, below, monitors, &case);
                }
            }
        }
    }
}

fn walk_running_game(f: &mut Frames, below: bool, monitors: bool, case: &str) {
    use crate::input_source::InputSource;
    for source in [
        InputSource::Keyboard,
        InputSource::Pad(crate::glyphs::Style::Xbox),
    ] {
        f.l.input_source = source;
        let press = |f: &mut Frames, key| {
            if source == InputSource::Keyboard {
                f.press(key);
            } else {
                pad_press(f, key);
            }
        };
        let mut step = |key, expected| {
            press(f, key);
            assert_eq!(at(f), expected, "{case}: {source:?} {key:?}");
        };
        step(Key::ArrowRight, "options");
        step(Key::ArrowRight, "game-quit");
        step(Key::ArrowLeft, "options");
        if !below {
            step(Key::ArrowLeft, "play");
        }
        step(Key::ArrowLeft, "favourite");
        if monitors {
            step(Key::ArrowLeft, "monitor");
            step(Key::ArrowRight, "favourite");
        }
        if !below {
            step(Key::ArrowRight, "play");
        }
        step(Key::ArrowRight, "options");
        step(Key::ArrowRight, "game-quit");
        f.settle();
        let quit = part(f, "game-quit").unwrap();
        let label = f.placed.iter().any(|(word, rect, _)| {
            word == tr("Quit game")
                && rect.top() >= quit.bottom()
                && rect.x_range().intersects(quit.x_range())
        });
        assert!(label, "{case} {source:?}: no name under {quit:?}");
        press(f, Key::Enter);
        assert!(
            matches!(
                f.l.dialog,
                Dialog::ConfirmQuit { start: None, .. } | Dialog::ConfirmClose { .. }
            ),
            "{case}"
        );
        press(f, Key::Escape);
        assert!(matches!(f.l.dialog, Dialog::None), "{case}");
        assert_eq!(at(f), "game-quit", "{case}");
        runs(f, false);
        assert_eq!(at(f), "play", "{case}");
        runs(f, true);
    }
}

#[test]
fn showcase_quit_on_tv() {
    walk_showcase_quit("tv", [1920., 1080.]);
}

#[test]
fn showcase_quit_in_a_window() {
    walk_showcase_quit("desktop", [1280., 800.]);
}

#[test]
fn showcase_quit_on_deck() {
    walk_showcase_quit("deck", [1280., 800.]);
}

#[test]
fn showcase_quit_on_iphone() {
    walk_showcase_quit("phone", [393., 852.]);
}

#[test]
fn showcase_quit_on_tablet() {
    walk_showcase_quit("tablet", [1024., 768.]);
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

/// The first press starts the game on a computer as it does on a TV.
#[test]
fn plugin_showcase_starts_on_play() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [1280., 800.]),
        ("desktop", [1920., 1080.]),
        ("desktop", [852., 393.]),
    ] {
        let f = keys(form, size, "showcase", "en", false);
        assert_eq!(at(&f), "hero-play", "{form} {size:?}");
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

#[test]
fn showcase_profile_keeps_play_and_the_other_actions_in_reach() {
    use crate::config::{Language, Profile};
    for (form, width, height) in [
        ("phone", 393., 852.),
        ("tablet", 1024., 768.),
        ("desktop", 1280., 800.),
        ("tv", 1920., 1080.),
    ] {
        for zoom in [100, 130] {
            for language in [Language::German, Language::Russian] {
                let scale = zoom as f32 / 100.;
                let case = format!("{form} {language:?} {zoom}");
                let mut f = keys(
                    form,
                    [width / scale, height / scale],
                    "showcase",
                    "en",
                    false,
                );
                f.window = Some(egui::vec2(width, height));
                f.l.settings.ui_zoom = zoom;
                f.l.settings.language = language;
                f.l.profiles.entries = vec![
                    Profile::new(1, "Living room, 120 fps", Default::default()),
                    Profile::new(2, "Desk", Default::default()),
                ];
                rest(&mut f);
                assert_eq!(f.ctx.zoom_factor(), scale, "{case}");
                let ids = ["hero-play", "hero-profile", "hero-star", "hero-options"];
                let buttons = ids.map(|id| part(&f, id).unwrap());
                let screen = Rect::from_min_size(Pos2::ZERO, f.size);
                for (i, r) in buttons.iter().enumerate() {
                    assert!(
                        screen.contains_rect(*r) && !buttons[..i].iter().any(|b| b.intersects(*r)),
                        "{case} {buttons:?}"
                    );
                }
                let [play, profile, ..] = buttons;
                focus(&mut f, "hero-play");
                let below = profile.top() >= play.bottom();
                pad_press(
                    &mut f,
                    if below {
                        Key::ArrowDown
                    } else {
                        Key::ArrowRight
                    },
                );
                assert_eq!(at(&f), "hero-profile", "{case} {buttons:?}");
                pad_press(&mut f, Key::Enter);
                assert!(matches!(f.l.dialog, Dialog::GameProfile { .. }), "{case}");
                pad_press(&mut f, Key::ArrowDown);
                let commands = f.press(Key::Enter);
                let Some(Command::SetGameProfile {
                    host,
                    app,
                    profile: Some(1),
                }) = commands
                    .iter()
                    .find(|c| matches!(c, Command::SetGameProfile { .. }))
                else {
                    panic!("{case}: missing profile choice");
                };
                f.hosts.get_mut(*host).unwrap().record.save_app_profile(
                    &app.uuid,
                    app.id,
                    &app.name,
                    Some(&f.l.profiles.entries[0]),
                );
                rest(&mut f);
                assert_eq!(at(&f), "hero-play", "{case}");
                assert_eq!(buttons, ids.map(|id| part(&f, id).unwrap()), "{case}");
            }
        }
    }
}
