//! Showcase's Your games: the last three played, the favourites and the other recent games in one row.
use super::*;

/// Twelve games with these played, the last one first, and these starred, on Showcase's Home.
fn showcase(played: &[u32], starred: &[u32]) -> Frames {
    let mut f = home_with_games(12);
    (f.l.tv, f.l.apple_tv) = (true, true);
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.l.recents = (played.iter().zip((1..=100).rev()))
        .map(|(n, at)| crate::config::Recent {
            host: "Desk".into(),
            install_id: format!("install-{n}"),
            app_id: 1000 + n,
            title: format!("Game {n:02}"),
            at,
        })
        .collect();
    f.l.favourites = starred.iter().map(|n| star(*n)).collect();
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Use {
            choice: choice("showcase"),
        },
    );
    f.l.toast = None;
    f.settle();
    f.settle();
    f
}

fn star(n: u32) -> crate::config::Favourite {
    crate::config::Favourite {
        host: "Desk".into(),
        install_id: format!("install-{n}"),
        app_id: 1000 + n,
        title: format!("Game {n:02}"),
    }
}

fn toggle(f: &mut Frames, n: u32) {
    crate::config::toggle_favourite(&mut f.l.favourites, star(n));
    f.settle();
    f.settle();
}

fn number(key: &str) -> u32 {
    key.rsplit(':').next().unwrap().parse::<u32>().unwrap() - 1000
}

fn order(f: &Frames) -> Vec<u32> {
    f.l.walk.yours.iter().map(|(key, _)| number(key)).collect()
}

fn focus(f: &mut Frames, n: u32) {
    let id = f.hosts.list[0].id;
    f.l.restore_key = Some(format!("recent:{id}:{}", 1000 + n));
    f.settle();
    assert_eq!(at(f), n);
}

/// The game with the focus, which something on the page really has.
fn at(f: &Frames) -> u32 {
    assert!(f.ctx.memory(|m| m.focused()).is_some());
    number(f.l.focused_key.as_deref().unwrap())
}

#[test]
fn plugin_your_games_are_the_last_three_then_favourites_then_the_rest() {
    let f = showcase(&[5, 1, 7, 2, 9, 3], &[11, 3, 1, 10, 9]);
    // 1 is a favourite among the last three. 9 was played after 3, and 11 and 10 never, in their own order.
    assert_eq!(order(&f), [5, 1, 7, 9, 3, 11, 10, 2]);
    assert!(
        !f.drawn.iter().any(|text| text == "Favourites"),
        "{:?}",
        f.drawn
    );
}

#[test]
fn plugin_your_games_without_favourites_are_the_recent_ones() {
    assert_eq!(order(&showcase(&[5, 1, 7, 2, 9], &[])), [5, 1, 7, 2, 9]);
    assert_eq!(order(&showcase(&[], &[4, 2])), [4, 2]);
    assert_eq!(order(&showcase(&[6, 2], &[4, 2])), [6, 2, 4]);
}

#[test]
fn plugin_a_running_game_is_the_first_of_the_last_three() {
    let mut f = showcase(&[5, 1, 7, 2], &[3, 2]);
    let (app, pc) = (1002, &mut f.hosts.list[0]);
    pc.info.as_mut().unwrap().current_game = app;
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.running = game.app_id == app as u32;
    }
    f.settle();
    f.settle();
    assert_eq!(order(&f), [2, 5, 1, 3, 7]);
    assert!(f.l.walk.yours[0].0.starts_with("continue:"));
}

/// The star is said, too, and only for a favourite.
#[test]
fn plugin_a_favourite_in_your_games_has_its_star() {
    let mut f = showcase(&[5, 1, 7, 2], &[1]);
    f.ctx.enable_accesskit();
    f.settle();
    let said = |words: &str| read_out(&f).iter().any(|(text, _)| text == words);
    assert!(
        said("Game 01, Favourite") && said("Game 05"),
        "{:?}",
        read_out(&f)
    );
    focus(&mut f, 1);
    let star = f.press(Key::Delete);
    assert!(
        star.iter()
            .any(|c| matches!(c, Command::ToggleFavourite(s) if s.app_id == 1001))
    );
    focus(&mut f, 5);
    let none = f.press(Key::Delete);
    assert!(
        !none
            .iter()
            .any(|c| matches!(c, Command::ToggleFavourite(_)))
    );
}

/// A star that comes or goes moves its card, and the focus goes with it.
#[test]
fn plugin_the_focus_stays_with_a_game_that_moves_in_your_games() {
    let mut f = showcase(&[5, 1, 7, 2, 9, 3], &[11, 10]);
    assert_eq!(order(&f), [5, 1, 7, 11, 10, 2, 9, 3]);
    focus(&mut f, 3);
    toggle(&mut f, 3);
    assert_eq!(order(&f), [5, 1, 7, 3, 11, 10, 2, 9]);
    assert_eq!(at(&f), 3);
    toggle(&mut f, 3);
    assert_eq!(order(&f), [5, 1, 7, 11, 10, 2, 9, 3]);
    assert_eq!(at(&f), 3);
    // One that was never played leaves the row: the next one has the focus, after the last of them the one before.
    focus(&mut f, 11);
    toggle(&mut f, 11);
    assert_eq!(order(&f), [5, 1, 7, 10, 2, 9, 3]);
    assert_eq!(at(&f), 10);
    let mut f = showcase(&[5], &[4]);
    focus(&mut f, 4);
    toggle(&mut f, 4);
    assert_eq!(order(&f), [5]);
    assert_eq!(at(&f), 5);
}

/// Remove from favourites in a card's menu leaves the focus on its game, or on the next one.
#[test]
fn plugin_the_menu_takes_a_star_off_in_your_games() {
    for (n, then) in [(1, 1), (11, 10)] {
        let mut f = showcase(&[5, 1, 7], &[1, 11, 10]);
        focus(&mut f, n);
        f.press(Key::F2);
        assert!(shows(&f, "Remove from favourites"), "{:?}", f.drawn);
        f.press(Key::ArrowDown);
        let sent = f.frame(tap_key(Key::Enter).to_vec());
        let star = sent.into_iter().find_map(|command| match command {
            Command::ToggleFavourite(star) => Some(star),
            _ => None,
        });
        crate::config::toggle_favourite(&mut f.l.favourites, star.expect("its star"));
        f.settle();
        f.settle();
        assert!(f.no_dialog());
        assert_eq!(at(&f), then, "{:?}", f.l.walk.yours);
    }
}

/// All games under the row have the stars, too, and Delete takes one off there.
#[test]
fn plugin_a_favourite_has_its_star_in_all_games() {
    let mut f = showcase(&[5], &[1]);
    f.ctx.enable_accesskit();
    for (n, starred) in [(1, true), (5, false)] {
        let app = 1000 + n;
        let mut cards = f.l.walk.yours.iter();
        let (_, game) = cards.find(|(key, _)| number(key) == n).unwrap();
        let key = format!("row:library:game:{game}");
        f.l.restore_key = Some(key.clone());
        f.settle();
        f.settle();
        assert_eq!(f.l.focused_key, Some(key.clone()));
        let words = format!("Game {n:02}{}", if starred { ", Favourite" } else { "" });
        assert!(
            read_out(&f).iter().any(|(text, _)| *text == words),
            "{words}: {:?}",
            read_out(&f)
        );
        let sent = f.press(Key::Delete);
        let off = |c: &Command| matches!(c, Command::ToggleFavourite(s) if s.app_id == app);
        assert_eq!(sent.iter().any(off), starred, "{n}");
        assert_eq!(f.l.focused_key, Some(key));
    }
}

#[test]
fn showcase_row_keeps_one_card_per_game_across_profiles_and_pcs() {
    use crate::config::{Profile, Recent};
    let mut f = showcase(&[5, 1, 7, 2], &[1, 3]);
    f.l.profiles.entries = vec![
        Profile::new(1, "Desk", Default::default()),
        Profile::new(2, "TV", Default::default()),
    ];
    let desk = &f.hosts.list[0];
    let mut den = Host::new(desk.id + 1, record("Den", true, true));
    den.reach = Reach::Online;
    den.info = desk.info.clone();
    den.native.library = desk.native.library.clone();
    f.hosts.list.push(den);
    f.l.recents.push(Recent {
        host: "Den".into(),
        install_id: "install-1".into(),
        app_id: 1001,
        title: "Game 01".into(),
        at: 5,
    });
    let pc = &mut f.hosts.list[0];
    let games = &mut Arc::make_mut(pc.native.library.as_mut().unwrap()).games;
    let mut copy = games[1].clone();
    copy.app_id = 1012;
    copy.install_id = "another-install".into();
    games.push(copy);
    f.l.favourites.push(crate::config::Favourite {
        install_id: "another-install".into(),
        app_id: 1012,
        ..star(1)
    });
    f.settle();
    let expected = vec![5, 1, 7, 3, 2];
    assert_eq!(order(&f), expected);
    focus(&mut f, 5);
    for key in [Key::ArrowRight, Key::ArrowRight, Key::ArrowLeft] {
        pad_press(&mut f, key);
        f.settle();
        assert_eq!(order(&f), expected);
    }
    assert_eq!(at(&f), 1);
}

#[test]
fn showcase_row_keeps_a_running_favourites_star_clear_at_large_zoom() {
    let mut f = showcase(&[5, 1, 7, 2], &[2]);
    f.window = Some(egui::vec2(1920., 1080.));
    f.size = f.window.unwrap() / 1.3;
    f.l.settings.ui_zoom = 130;
    let pc = &mut f.hosts.list[0];
    pc.info.as_mut().unwrap().current_game = 1002;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[2].running = true;
    f.settle();
    f.settle();
    assert_eq!(order(&f), [2, 5, 1, 7]);
    f.l.restore_key = Some(f.l.walk.yours[0].0.clone());
    f.settle();
    assert_eq!(at(&f), 2);
    let id = f.ctx.memory(|m| m.focused()).unwrap();
    let card = f.ctx.read_response(id).unwrap().rect;
    let mark = |radius| {
        f.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Circle(c) if c.radius == radius && card.contains(c.center) => {
                Some(Rect::from_center_size(c.center, Vec2::splat(2. * radius)))
            }
            _ => None,
        })
    };
    let star = mark(12.).expect("favourite star");
    let dot = mark(3.5).expect("running dot");
    let name = f
        .placed
        .iter()
        .find(|(text, rect, _)| text == "Game 02" && card.contains(rect.center()))
        .unwrap()
        .1;
    assert!(
        !star.intersects(dot) && !star.intersects(name),
        "{star:?} {dot:?} {name:?}"
    );
}

#[test]
fn showcase_row_defers_a_recency_refresh_until_the_player_leaves() {
    let mut f = showcase(&[5, 1, 7, 2], &[3]);
    focus(&mut f, 1);
    f.l.recents[3].at = 200;
    f.l.recents.rotate_right(1);
    f.settle();
    assert_eq!(order(&f), [5, 1, 7, 3, 2]);
    assert_eq!(at(&f), 1);
    pad_press(&mut f, Key::ArrowUp);
    f.settle();
    assert_eq!(order(&f), [2, 5, 1, 3, 7]);
}
