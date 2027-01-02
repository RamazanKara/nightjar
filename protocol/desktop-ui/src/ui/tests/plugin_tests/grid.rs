//! Showcase's All games: a grid of whole covers under a row of wide cards, and the way between the two.
use super::placing::part;
use super::walking::{at, focus, go, keys, rest};
use super::*;
use crate::config::HomeLayout;

const PAGES: [(&str, [f32; 2]); 4] = [
    ("tv", [960., 540.]),
    ("desktop", [1280., 800.]),
    ("desktop", [1920., 1080.]),
    ("phone", [412., 915.]),
];

/// Where the focus is.
fn place(f: &Frames) -> Rect {
    let id = f.ctx.memory(|m| m.focused()).expect("a focus");
    f.ctx.read_response(id).expect("it is drawn").rect
}

fn in_grid(key: &str) -> bool {
    key.starts_with("row:library:game:")
}

/// The cards of Your games.
fn in_row(key: &str) -> bool {
    ["continue:", "recent:", "favourite:"]
        .iter()
        .any(|shelf| key.starts_with(shelf))
}

/// Showcase with Your games right over All games, and the focus on its first card.
fn on_first_card(form: &str, size: [f32; 2]) -> Frames {
    let mut f = keys(form, size, "showcase", "en", false);
    f.l.favourites.clear();
    f.settle();
    focus(&mut f, "hero-play");
    go(&mut f, Key::ArrowDown, 1, in_row);
    assert!(in_row(&at(&f)), "{form}: {}", at(&f));
    f
}

/// The covers of the line the focus is in, from the first one on.
fn line(f: &mut Frames) -> Vec<Rect> {
    while let before = at(f)
        && go(f, Key::ArrowLeft, 1, |_| true)[0] != before
    {}
    let mut line = vec![place(f)];
    while let before = at(f)
        && go(f, Key::ArrowRight, 1, |_| true)[0] != before
    {
        line.push(place(f));
    }
    line
}

#[test]
fn plugin_all_games_are_whole_covers_under_a_row_of_wide_cards() {
    for ((form, size), columns) in PAGES.into_iter().zip([7, 8, 11, 3]) {
        let mut f = on_first_card(form, size);
        let card = place(&f);
        assert!(card.width() > 1.5 * card.height(), "{form}: {card:?}");
        go(&mut f, Key::ArrowDown, 1, in_grid);
        assert!(in_grid(&at(&f)), "{form}: {}", at(&f));
        rest(&mut f);
        assert!(f.drawn.iter().any(|text| text == "All games"), "{form}");
        assert!(!f.drawn.iter().any(|text| text == "Library"), "{form}");
        let covers = line(&mut f);
        assert_eq!(covers.len(), columns, "{form} {size:?}: {covers:?}");
        for cover in &covers {
            // Its name stands under it.
            assert!(cover.height() > 1.5 * cover.width(), "{form}: {cover:?}");
            assert_eq!(cover.top(), covers[0].top(), "{form}");
        }
        let (left, right) = crate::ui::frame::margins(&f.ctx);
        let (first, last) = (covers[0], covers[columns - 1]);
        assert!((first.left() - left).abs() <= 1., "{form}: {first:?}");
        assert!(
            (last.right() - (size[0] - right)).abs() <= 1.,
            "{form}: {last:?}"
        );
    }
}

/// The page that the heading opens and a PC's own have the same covers.
#[test]
fn plugin_every_grid_of_showcase_has_the_same_covers() {
    for (form, size) in PAGES {
        let mut f = on_first_card(form, size);
        go(&mut f, Key::ArrowDown, 1, in_grid);
        let home = place(&f).width();
        let pc = f.hosts.list[0].id;
        for screen in [Screen::AllGames, Screen::Apps(pc)] {
            f.l.go(screen);
            rest(&mut f);
            let covers = f.ctx.viewport(|v| {
                let drawn = v.prev_pass.widgets.layers();
                drawn
                    .flat_map(|(_, widgets)| widgets)
                    .map(|widget| widget.rect)
                    .filter(|rect| (rect.width() - home).abs() < 0.5 && rect.height() > 1.5 * home)
                    .count()
            });
            assert!(covers > 2, "{form} {screen:?}: none {home} wide");
        }
    }
}

/// Down goes from a card to the cover under it, not to the heading, and Up back to the same card.
#[test]
fn plugin_keys_go_from_your_games_into_the_grid_and_back() {
    for (form, size) in PAGES {
        let mut f = on_first_card(form, size);
        let mut cards = vec![at(&f)];
        while cards.len() < 4 && in_row(&go(&mut f, Key::ArrowRight, 1, |_| true)[0]) {
            if cards.contains(&at(&f)) {
                break;
            }
            cards.push(at(&f));
        }
        assert!(cards.len() > 1, "{form}: {cards:?}");
        for card in &cards {
            focus(&mut f, card);
            rest(&mut f);
            let over = place(&f);
            go(&mut f, Key::ArrowDown, 1, in_grid);
            let first = at(&f);
            assert!(in_grid(&first), "{form}: from {card} to {first}");
            let under = place(&f);
            assert!(
                over.x_range().intersects(under.x_range()),
                "{form}: {under:?} is not under {over:?}"
            );
            // Deeper and back to the first line, then by the heading where it stands over the cover.
            go(&mut f, Key::ArrowDown, 2, |_| false);
            assert!(in_grid(&at(&f)), "{form}: {}", at(&f));
            go(&mut f, Key::ArrowUp, 2, |_| false);
            assert_eq!(at(&f), first, "{form}");
            let up = go(&mut f, Key::ArrowUp, 2, in_row);
            assert_eq!(up.last(), Some(card), "{form}: {up:?}");
            assert!(
                up.len() == 1 || up[0] == "heading:row:library",
                "{form}: {up:?}"
            );
            assert_eq!(go(&mut f, Key::ArrowDown, 1, in_grid), [first], "{form}");
        }
        assert!(part(&f, "heading:row:library").is_some());
    }
}

/// With the focus on the first line the heading shows, and a few lines down whole covers do.
#[test]
fn plugin_the_line_with_the_focus_shows_whole() {
    for (form, size) in PAGES {
        let mut f = on_first_card(form, size);
        for step in 0..4 {
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
            let (cover, page) = (place(&f), crate::ui::frame::page_rect(&f.ctx));
            assert!(
                cover.top() >= page.top() && cover.bottom() <= page.bottom() + 1.,
                "{form} {step}: {cover:?} in {page:?}"
            );
            if step == 0 {
                let heading = part(&f, "heading:row:library").unwrap();
                assert!(heading.top() >= 0., "{form}: {heading:?}");
            }
        }
    }
}

/// The layout a player chose stays: wide cards in one row.
#[test]
fn plugin_a_chosen_layout_wins_over_the_grid() {
    let mut f = on_first_card("tv", [960., 540.]);
    assert_eq!(f.l.home_layout(), HomeLayout::Grid);
    let mut view = f.l.home_view();
    view.layout = HomeLayout::Rows;
    f.l.change_view(view, &mut Vec::new());
    rest(&mut f);
    go(&mut f, Key::ArrowDown, 2, in_grid);
    assert!(in_grid(&at(&f)), "{}", at(&f));
    let card = place(&f);
    assert!(card.width() > 1.5 * card.height(), "{card:?}");
}

/// The other looks keep the layout of their file, and one size of cover in rows and grids.
#[test]
fn plugin_other_looks_have_one_cover_for_rows_and_grids() {
    for look in ["almanac", "high-score", "ledger", "panorama"] {
        for (form, size) in PAGES {
            let f = keys(form, size, look, "en", false);
            let cells = f.l.look_cells(&f.ctx).unwrap();
            assert_eq!(
                f.l.grid_cover(&f.ctx),
                cells.width.floor(),
                "{look} {form} {size:?}"
            );
            let file = f.l.plugins.look.as_ref().unwrap().parts.home.library;
            assert_eq!(
                format!("{:?}", f.l.home_layout()),
                format!("{file:?}"),
                "{look}"
            );
        }
    }
}

/// On a TV the heading comes to the top with the first line, and nothing of Your games stays over it.
#[test]
fn plugin_all_games_come_to_the_top_of_a_tv() {
    let size = [960., 540.];
    let mut f = on_first_card("tv", size);
    focus(&mut f, "hero-play");
    rest(&mut f);
    assert_eq!(f.l.page_scrolled, 0.);
    // The foot of the first screen is empty: no cover begins there.
    let peeking = f.ctx.viewport(|v| {
        let drawn = v.prev_pass.widgets.layers();
        drawn
            .flat_map(|(_, widgets)| widgets)
            .filter(|w| w.rect.height() > 1.4 * w.rect.width())
            .filter(|w| (80. ..300.).contains(&w.rect.width()))
            .any(|w| w.rect.top() < size[1])
    });
    assert!(!peeking);
    go(&mut f, Key::ArrowDown, 1, in_row);
    go(&mut f, Key::ArrowRight, 1, in_row);
    rest(&mut f);
    let before = f.l.page_scrolled;
    for _ in 0..2 {
        go(&mut f, Key::ArrowDown, 1, in_grid);
        rest(&mut f);
        let placed = |f: &Frames, words: &str| {
            let found = f.placed.iter().find(|(text, _, _)| text == words);
            found.map(|(_, at, _)| *at)
        };
        let heading = placed(&f, "All games").expect("the heading");
        assert!((24. ..64.).contains(&heading.top()), "{heading:?}");
        assert!(place(&f).top() > heading.bottom());
        let cards = f.ctx.viewport(|v| {
            let drawn = v.prev_pass.widgets.layers();
            drawn
                .flat_map(|(_, widgets)| widgets)
                .filter(|w| w.rect.width() > 1.5 * w.rect.height() && w.rect.height() > 80.)
                .filter(|w| w.rect.width() < 300. && w.rect.bottom() > 2.)
                .map(|w| w.rect)
                .collect::<Vec<_>>()
        });
        assert!(cards.is_empty(), "{cards:?}");
        // Up is the first screen again, as it was.
        go(&mut f, Key::ArrowUp, 1, in_row);
        rest(&mut f);
        assert_eq!(f.l.page_scrolled, before);
    }
}

/// On a TV the heading of Your games is no stop: Up from any card goes to Play. View is beside All games.
#[test]
fn plugin_a_tvs_your_games_has_a_plain_heading() {
    let mut f = on_first_card("tv", [960., 540.]);
    let there = |f: &Frames, key: &str| f.ctx.read_response(Id::unique(key)).map(|r| r.rect);
    assert!(there(&f, "heading:recent").is_none());
    assert!(there(&f, "home-view").is_none_or(|view| view.top() > 539.0));
    for _ in 0..4 {
        let card = at(&f);
        assert_eq!(go(&mut f, Key::ArrowUp, 1, |_| true), ["hero-play"]);
        assert_eq!(go(&mut f, Key::ArrowDown, 1, |_| true), [card]);
        go(&mut f, Key::ArrowRight, 1, |_| true);
    }
    focus(&mut f, "heading:row:library");
    assert_eq!(go(&mut f, Key::ArrowRight, 1, |_| true), ["home-view"]);
}

/// A pointer or a finger comes into all games without leaving a card, and the one that was left may be gone: Up goes to the
/// first card of Your games, which has scrolled off the window.
#[test]
fn plugin_up_from_the_grid_finds_your_games_without_a_card_to_go_back_to() {
    for (form, size) in PAGES {
        for left in [None, Some("recent:1:999999")] {
            let mut f = on_first_card(form, size);
            let card = at(&f);
            go(&mut f, Key::ArrowDown, 1, in_grid);
            let first = at(&f);
            go(&mut f, Key::ArrowDown, 2, |_| false);
            rest(&mut f);
            assert!(f.l.page_scrolled > 0., "{form}");
            f.l.walk.forget(left);
            go(&mut f, Key::ArrowUp, 4, |key| key == first);
            assert_eq!(at(&f), first, "{form}");
            f.l.walk.forget(left);
            let up = go(&mut f, Key::ArrowUp, 2, in_row);
            assert_eq!(up.last(), Some(&card), "{form} {left:?}: {up:?}");
        }
    }
}

/// With the games in groups Down goes on from the last line of one to the first of the next, and Up comes back.
#[test]
fn plugin_keys_walk_through_every_group_of_the_grid() {
    for (form, size) in PAGES {
        let mut f = on_first_card(form, size);
        let card = at(&f);
        let mut view = f.l.home_view();
        view.layout = HomeLayout::Grid;
        view.group = HomeGroup::Installation;
        let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
        for (n, game) in library.games.iter_mut().enumerate() {
            game.installed = Some(n % 3 != 0);
        }
        f.l.change_view(view, &mut Vec::new());
        rest(&mut f);
        focus(&mut f, &card);
        let group = |key: &str| key.split(":game:").next().unwrap().to_owned();
        // In the first column no line is too short for the way back.
        go(&mut f, Key::ArrowDown, 1, |_| true);
        go(&mut f, Key::ArrowLeft, 12, |_| false);
        let mut covers = vec![at(&f)];
        let down = go(&mut f, Key::ArrowDown, 40, |_| false);
        for key in down.into_iter().take_while(|key| key.contains(":game:")) {
            if covers.last() != Some(&key) {
                covers.push(key);
            }
        }
        let mut groups: Vec<_> = covers.iter().map(|key| group(key)).collect();
        groups.dedup();
        assert_eq!(groups.len(), 2, "{form}: {covers:?}");
        focus(&mut f, covers.last().unwrap());
        let up = go(&mut f, Key::ArrowUp, 40, in_row);
        let back: Vec<_> = up.iter().filter(|key| key.contains(":game:")).collect();
        let came: Vec<_> = covers.iter().rev().skip(1).collect();
        assert_eq!(back, came, "{form}: {up:?}");
        assert_eq!(up.last(), Some(&card), "{form}");
    }
}
