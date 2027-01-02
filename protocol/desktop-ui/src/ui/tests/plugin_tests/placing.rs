//! What `client/plugins/README.md` promises of every look, measured on real launcher pages: one pair of edges, one grid,
//! the first row whole under the stage and nothing on a fold.
use super::*;
use crate::ui::safe_area::{Duo, MobileContext, set_mobile_context};
use nightjar_policy::plugin::{BUNDLED, Event, Library, Stage as Kind};

/// Phones, foldables opened and shut, halves of a split screen, tablets, handhelds, windows and a TV.
pub(super) const SIZES: [(&str, [f32; 2]); 14] = [
    ("phone", [412., 915.]),
    ("phone", [375., 667.]),
    ("flip", [379., 419.]),
    ("split", [375., 832.]),
    ("tablet", [750., 832.]),
    ("tablet", [832., 750.]),
    ("tablet", [834., 1194.]),
    ("tablet", [1024., 768.]),
    ("desktop", [852., 393.]),
    ("desktop", [1280., 720.]),
    ("desktop", [1280., 800.]),
    ("desktop", [1920., 1080.]),
    ("desktop", [3840., 1080.]),
    ("tv", [960., 540.]),
];

pub(super) fn page(form: &str, size: [f32; 2], look: &str, language: &str, game: bool) -> Frames {
    let mut f = scene(form, size, false);
    f.shots = false;
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    if language == "de" {
        f.l.settings.language = crate::config::Language::German;
    }
    if !look.is_empty() {
        let choice = choice(look);
        f.l.select_plugin(&f.ctx, Event::Use { choice });
    }
    f.l.toast = None;
    open(&mut f, game);
    f
}

fn open(f: &mut Frames, game: bool) {
    if game {
        f.l.go(Screen::Game {
            host: f.hosts.list[0].id,
            app: demo::FIRST_APP + 3,
        });
        f.settle();
        f.settle();
    } else {
        demo_page(f, demo::Page::Home);
    }
    f.settle();
}

pub(super) fn part(f: &Frames, id: &str) -> Option<Rect> {
    f.ctx.read_response(Id::unique(id)).map(|r| r.rect)
}

/// Gives every game this name.
fn rename(f: &mut Frames, title: &str) {
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.title = title.into();
    }
}

/// The edges between which a page stands, in window coordinates.
fn edges(f: &Frames) -> (f32, f32) {
    let (left, right) = frame::margins(&f.ctx);
    (left, f.size.x - right)
}

/// The first cover of the first shelf, or the first line of a list.
pub(super) fn first_game(f: &mut Frames) -> Rect {
    let on_game = |f: &Frames| {
        f.l.focused_key.as_deref().is_some_and(|key| {
            ["continue:", "favourite:", ":game:"]
                .iter()
                .any(|row| key.contains(row))
        })
    };
    // A line over a phone's destinations has the games over it.
    let key = if frame::dock(&f.ctx) > 0. {
        Key::ArrowUp
    } else {
        Key::ArrowDown
    };
    for _ in 0..12 {
        if on_game(f) {
            break;
        }
        pad_press(f, key);
    }
    assert!(on_game(f), "no game, at {:?}", f.l.focused_key);
    let id = f.ctx.memory(|m| m.focused()).unwrap();
    f.ctx.read_response(id).unwrap().rect
}

/// The `n`th cover of the row that begins with `first`, where the focus stands. None where the row is shorter.
pub(super) fn in_row(f: &mut Frames, first: Rect, n: usize) -> Option<Rect> {
    let mut at = first;
    for _ in 1..n {
        pad_press(f, Key::ArrowRight);
        let id = f.ctx.memory(|m| m.focused())?;
        let next = f.ctx.read_response(id)?.rect;
        if next.left() <= at.left() || (next.top() - at.top()).abs() > 1. {
            return None;
        }
        at = next;
    }
    Some(at)
}

#[test]
fn showcase_words_clear_the_bar_in_a_short_split_window() {
    for size in [[640., 300.], [411., 430.], [852., 393.]] {
        let mut f = page("phone", size, "showcase", "de", false);
        rename(&mut f, "The Long Road Beyond the Northern Mountains");
        f.settle();
        let placed = home::placed(&f.ctx).unwrap();
        let title = placed.title;
        let play = part(&f, "hero-play").unwrap();
        assert!(
            title.top() >= frame::bar_end(&f.ctx) - 0.5,
            "{size:?} {title:?}"
        );
        // In one slim line the name stands before Play.
        if placed.is_strip() {
            assert!(title.right() <= play.left(), "{size:?} {title:?}");
        } else {
            assert!(title.bottom() <= play.top());
        }
        assert!(play.bottom() <= f.size.y - frame::planned_foot(&f.ctx));
    }
}

/// Returns how many rows of covers ended at the page's other edge. Every size is in one of the four tests:
/// together they took one test 150 s on an Intel Mac, with a limit of 180 s.
fn pages_stand_between_the_same_two_edges(sizes: &[(&str, [f32; 2])], game: bool) -> usize {
    let mut whole_rows = 0;
    for &(form, size) in sizes {
        for (look, _) in BUNDLED {
            for language in ["en", "de"] {
                let mut f = page(form, size, look, language, game);
                let what = format!("{look} {form} {size:?} {language} game={game}");
                let (left, right) = edges(&f);
                let recipe = f.l.plugins.look.clone().expect("a look");
                let recipe = if game {
                    &recipe.parts.game
                } else {
                    &recipe.parts.home
                };
                let ids = if game {
                    &["game-play", "game-star", "game-options", "game-cover"][..]
                } else {
                    &["hero-play", "hero-options", "hero-art"]
                };
                let parts: Vec<Rect> = ids.iter().filter_map(|id| part(&f, id)).collect();
                assert!(parts.len() >= 2, "{what}: {parts:?}");
                let all = parts.iter().copied().reduce(Rect::union).unwrap();
                assert!(
                    all.left() >= left - 0.5 && all.right() <= right + 0.5,
                    "{what}: {all:?} leaves {left}..{right}"
                );
                let top = frame::bar_end(&f.ctx);
                let foot = f.size.y - frame::planned_foot(&f.ctx);
                let play = parts[0];
                assert!(
                    play.top() >= top - 0.5,
                    "{what}: {play:?} under the bar, {top}"
                );
                assert!(
                    play.bottom() <= foot + 0.5,
                    "{what}: {play:?} not on the first screen, {foot}"
                );
                for (n, a) in parts.iter().enumerate() {
                    for b in parts.iter().skip(n + 1).filter(|b| *b != a) {
                        assert!(!a.shrink(0.5).intersects(*b), "{what}: {a:?} over {b:?}");
                    }
                }
                // Something of the stage begins at the edge, or as far in as its panel's air.
                if recipe.stage != Kind::Center {
                    let title = home::placed(&f.ctx).filter(|_| !game).map(|p| p.title);
                    let start = title.map_or(all.left(), |t| t.left().min(all.left()));
                    let pad = start - left;
                    let air = if recipe.panel || recipe.stage == Kind::Line {
                        12.0..=24.0
                    } else {
                        0.0..=0.5
                    };
                    assert!(
                        air.contains(&pad) || game && recipe.stage != Kind::Line && pad >= -0.5,
                        "{what}: starts {pad} in"
                    );
                }
                if game {
                    continue;
                }
                let cells = f.l.look_cells(&f.ctx).expect("a look's grid");
                let (docked, first) = (frame::dock(&f.ctx) > 0., first_game(&mut f));
                assert!(
                    (first.left() - left).abs() <= 1.0,
                    "{what}: {first:?} from {left}"
                );
                // Whole columns: the last cover of the row ends at the other edge, in a shelf as in a grid.
                if recipe.stage == Kind::Foot {
                    assert!(
                        (first.height() - 1.5 * first.width()).abs() <= 1.0,
                        "{what}: {first:?}"
                    );
                    assert!((play.left() - first.left()).abs() <= 1.0);
                    let gap = covers::cover_gap(frame::Form::of(&f.ctx));
                    let count = (right - left + gap) / (first.width() + gap);
                    if right - left >= 560.0 {
                        assert!((count - count.round()).abs() < 0.01, "{what}: {count}");
                        if let Some(last) = in_row(&mut f, first, count.round() as usize) {
                            assert!(
                                (right - last.right()).abs() <= 1.,
                                "{what}: {last:?} to {right}"
                            );
                            whole_rows += 1;
                        }
                    }
                } else if recipe.library != Library::List
                    && cells.shelf == cells.width
                    && let Some(last) = in_row(&mut f, first, usize::from(cells.columns))
                {
                    assert!(
                        (right - last.right()).abs() <= 1.,
                        "{what}: the row ends at {last:?}, the page at {right}"
                    );
                    whole_rows += 1;
                }
                assert!(!docked || play.top() > f.size.y * 0.6, "{what}: {play:?}");
            }
        }
    }
    whole_rows
}

#[test]
fn plugin_start_pages_stand_between_the_same_two_edges_on_small_screens() {
    let rows = pages_stand_between_the_same_two_edges(&SIZES[..7], false);
    assert!(rows >= 15, "{rows} rows had a cover in every column");
}

#[test]
fn plugin_start_pages_stand_between_the_same_two_edges_on_wide_screens() {
    let rows = pages_stand_between_the_same_two_edges(&SIZES[7..], false);
    assert!(rows >= 15, "{rows} rows had a cover in every column");
}

#[test]
fn plugin_game_pages_stand_between_the_same_two_edges_on_small_screens() {
    pages_stand_between_the_same_two_edges(&SIZES[..7], true);
}

#[test]
fn plugin_game_pages_stand_between_the_same_two_edges_on_wide_screens() {
    pages_stand_between_the_same_two_edges(&SIZES[7..], true);
}

#[test]
fn plugin_first_row_stands_whole_under_the_stage() {
    for (form, size) in SIZES.into_iter().filter(|(_, size)| size[1] >= 740.) {
        for (look, _) in BUNDLED {
            let f = page(form, size, look, "en", false);
            let what = format!("{look} {form} {size:?}");
            let stage = home::placed(&f.ctx).expect("a stage").stage;
            let docked = frame::dock(&f.ctx) > 0.;
            let start = if docked {
                frame::bar_end(&f.ctx)
            } else {
                stage.bottom()
            };
            let foot = if docked {
                stage.top()
            } else {
                f.size.y - frame::planned_foot(&f.ctx)
            };
            let row = home::placed(&f.ctx).unwrap().strip.map_or_else(
                || f.l.look_cells(&f.ctx).unwrap().row,
                |(s, _)| s.line + s.height,
            );
            assert!(
                start + row <= foot + 1.0,
                "{what}: a row of {row} between {start} and {foot}"
            );
        }
    }
}

/// Play on the line over the destinations has the first focus, which must not pull the page after it.
#[test]
fn plugin_page_with_its_stage_at_the_foot_starts_at_its_top() {
    for size in [[412., 915.], [375., 832.]] {
        let f = page("phone", size, "ledger", "en", false);
        assert!(frame::dock(&f.ctx) > 0., "{size:?}");
        let heading = f
            .placed
            .iter()
            .find(|(text, ..)| text == "Favourites")
            .unwrap_or_else(|| panic!("{size:?}: {:?}", f.drawn))
            .1;
        let bar = frame::bar_end(&f.ctx);
        assert!(
            heading.top() >= bar && heading.top() < bar + 40.,
            "{size:?}: {heading:?} under {bar}"
        );
    }
}

#[test]
fn plugin_names_under_small_covers_are_not_cut_to_their_first_word() {
    for (form, size) in [
        ("tv", [960., 540.]),
        ("desktop", [852., 480.]),
        ("phone", [412., 915.]),
    ] {
        for look in ["almanac", "high-score"] {
            let f = page(form, size, look, "en", false);
            // A stage's description may end in the middle of its sentence.
            let cut: Vec<_> = f
                .drawn
                .iter()
                .filter(|t| t.ends_with('\u{2026}') && t.chars().count() < 40)
                .collect();
            assert!(cut.is_empty(), "{look} {form} {size:?}: {cut:?}");
        }
    }
}

#[test]
fn plugin_stage_leaves_a_folding_iphones_fold_alone() {
    for (size, across) in [
        ([669., 951.], true),
        ([951., 669.], false),
        ([475., 335.], false),
    ] {
        for (look, _) in BUNDLED {
            for (game, art) in [(false, true), (true, true), (false, false)] {
                let mut f = page("tablet", size, look, "en", game);
                f.l.settings.home_artwork = art;
                rename(&mut f, "The Long Winter of the Old Lighthouse Keepers");
                super::offer_monitors(&mut f, &["Odyssey G9", "Living room TV"]);
                let fold = if across {
                    Rect::from_min_size(pos2(0., 455.5), vec2(size[0], 40.))
                } else {
                    let scale = size[0] / 951.;
                    Rect::from_min_size(pos2(455.5 * scale, 0.), vec2(40. * scale, size[1]))
                };
                let mobile = MobileContext {
                    touch_device: true,
                    duo: Some(Duo {
                        fold: Some(fold),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                set_mobile_context(&f.ctx, mobile.with_rail_room(f.size, false));
                f.settle();
                f.settle();
                let what = format!("{look} {size:?} game={game} art={art}");
                let ids: &[&str] = if game {
                    &[
                        "game-play",
                        "game-monitor",
                        "game-star",
                        "game-options",
                        "game-cover",
                    ]
                } else {
                    &["hero-play", "hero-cover", "hero-options", "hero-art"]
                };
                // The stage's words; covers under it may lie on a fold.
                let foot = ids.iter().filter_map(|id| part(&f, id));
                let foot = foot.map(|rect| rect.bottom()).fold(0., f32::max);
                for (text, at, _) in &f.placed {
                    assert!(
                        across
                            || !text.starts_with("The Long")
                            || at.bottom() > foot
                            || !at.shrink(0.5).intersects(fold),
                        "{what}: {text:?} {at:?} on the fold"
                    );
                }
                for &id in ids {
                    let Some(rect) = part(&f, id) else { continue };
                    // The title can be pressed a little past its words.
                    let past = if id == "hero-cover" { 8.5 } else { 0.5 };
                    assert!(
                        !rect.shrink2(vec2(past, 0.5)).intersects(fold),
                        "{what}: {id} {rect:?} on the fold {fold:?}"
                    );
                    assert!(
                        !across || rect.bottom() <= fold.top(),
                        "{what}: {id} {rect:?} under the fold"
                    );
                }
                if across && !game {
                    let first = first_game(&mut f);
                    assert!(first.bottom() > fold.bottom(), "{what}: {first:?}");
                }
            }
        }
    }
}

#[test]
fn plugin_squares_show_a_tall_cover_whole() {
    let frame = Rect::from_min_size(pos2(10., 20.), vec2(160., 160.));
    let art = vec2(600., 900.);
    crate::theme::own_palette();
    assert_eq!(covers::whole_in(art, frame), None, "Nightjar's own look");
    let _f = page("desktop", [1280., 800.], "high-score", "en", false);
    let whole = covers::whole_in(art, frame).expect("the whole cover");
    assert_eq!(whole.y_range(), frame.y_range());
    assert!((whole.width() / whole.height() - 2. / 3.).abs() < 0.01);
    assert_eq!(whole.center(), frame.center());
    assert_eq!(
        covers::whole_in(vec2(1920., 1080.), frame),
        None,
        "wide art fills it"
    );
    let poster = Rect::from_min_size(Pos2::ZERO, vec2(100., 148.));
    assert_eq!(covers::whole_in(art, poster), None, "a few points off");
}

#[test]
fn plugin_round_play_keeps_its_buttons_beside_or_under_it() {
    for (form, size) in SIZES {
        for runs in [false, true] {
            let mut f = page(form, size, "showcase", "de", true);
            super::walking::runs(&mut f, runs);
            let what = format!("{size:?} runs={runs}");
            let at = |id| part(&f, id).unwrap();
            let [play, star, options] = ["game-play", "game-star", "game-options"].map(at);
            assert!(
                (play.width() - play.height()).abs() < 0.5,
                "{what} {play:?}"
            );
            // Beside Play Quit game is past Options, in a row under it the last one.
            let mut last = options;
            if runs {
                let quit = at("game-quit");
                assert!(quit.left() > options.right(), "{what}: {quit:?}");
                assert!((quit.center().y - options.center().y).abs() < 0.5);
                if star.top() > play.bottom() {
                    last = quit;
                }
            }
            let middle = (star.left() + last.right()) * 0.5;
            assert!(
                (middle - play.center().x).abs() < 1.0,
                "{what}: {star:?} {last:?}"
            );
            assert!((star.center().y - options.center().y).abs() < 0.5);
            let (left, right) = edges(&f);
            assert!(
                (play.center().x - (left + right) * 0.5).abs() < 1.0,
                "{what}"
            );
        }
    }
}

/// A handheld's and an opened foldable's words and buttons are higher than the picture their page leaves room for: it ends
/// where they do.
#[test]
fn plugin_picture_is_as_high_as_the_words_beside_it() {
    let sizes = [
        ("desktop", [1280., 720.]),
        ("desktop", [1024., 576.]),
        ("desktop", [852., 480.]),
        ("tablet", [750., 832.]),
        ("tablet", [832., 750.]),
    ];
    for (form, size) in sizes {
        for look in ["almanac", "high-score"] {
            // The coloured edge under High Score's picture is part of it.
            let edge = if look == "high-score" { 6. } else { 0. };
            for game in [false, true] {
                let f = page(form, size, look, "en", game);
                let what = format!("{look} {size:?} game={game}");
                let [cover, title, play] = if game {
                    ["game-cover", "game-title", "game-play"]
                } else {
                    ["hero-art", "hero-cover", "hero-play"]
                }
                .map(|id| part(&f, id).unwrap_or_else(|| panic!("{what}: no {id}")));
                if cover.left() < play.right() && play.left() < cover.right() {
                    assert_eq!(form, "tablet", "{what}: {cover:?} is not beside {play:?}");
                    continue;
                }
                assert!(
                    cover.bottom() + edge >= play.bottom() - 1.,
                    "{what}: {cover:?} {play:?}"
                );
                assert!(
                    cover.top() <= title.top() + 2.,
                    "{what}: {cover:?} {title:?}"
                );
            }
        }
    }
}

/// A game may be called anything: the words give up lines before Play leaves the first screen of a small window.
#[test]
fn plugin_long_names_leave_play_on_the_first_screen() {
    for (form, size) in [
        ("flip", [379., 419.]),
        ("phone", [320., 480.]),
        ("split", [750., 416.]),
        ("desktop", [640., 360.]),
        ("tv", [640., 360.]),
    ] {
        for (look, _) in BUNDLED {
            for game in [false, true] {
                let mut f = page(form, size, look, "de", game);
                rename(&mut f, "The Lantern Keepers of the Long Northern Winter");
                f.settle();
                f.settle();
                let id = if game { "game-play" } else { "hero-play" };
                let play = part(&f, id).unwrap();
                let foot = f.size.y - frame::planned_foot(&f.ctx);
                assert!(
                    play.bottom() <= foot,
                    "{look} {form} {size:?} game={game}: {play:?} over {foot}"
                );
            }
        }
    }
}

/// A picture that ends the line begins where a cover under it does, on a game's page where the second column does.
#[test]
fn plugin_wide_picture_begins_where_a_column_under_it_does() {
    for (form, size) in [
        ("desktop", [1280., 720.]),
        ("deck", [1280., 720.]),
        ("deck", [1280., 800.]),
        ("desktop", [1024., 768.]),
        ("tablet", [750., 832.]),
        ("tv", [960., 540.]),
    ] {
        let mut f = page(form, size, "high-score", "en", false);
        let picture = part(&f, "hero-art").expect("a picture");
        let left = picture.left();
        let cells = f.l.look_cells(&f.ctx).expect("a grid");
        let mut at = first_game(&mut f);
        let mut lefts = vec![at.left()];
        while let Some(next) = in_row(&mut f, at, 2).filter(|_| lefts.len() < 5) {
            lefts.push(next.left());
            at = next;
        }
        assert!(
            lefts.iter().any(|x| (x - left).abs() <= 1.),
            "{form} {size:?}: {picture:?} {lefts:?} {cells:?}"
        );
        let f = page(form, size, "high-score", "en", true);
        let left = part(&f, "game-cover").expect("a picture").left();
        assert!(
            begins(&f, left).any(|text| text == third_fact(&f)),
            "{form} {size:?}: {left} {:?}",
            f.drawn
        );
    }
}

/// The words that begin at `left`, or in a box that does.
fn begins(f: &Frames, left: f32) -> impl Iterator<Item = &str> {
    f.placed
        .iter()
        .filter(move |(_, at, ..)| {
            [0., 12.]
                .iter()
                .any(|pad| (at.left() - left - pad).abs() <= 1.)
        })
        .map(|(text, ..)| text.as_str())
}

/// The name in the third box of a game's page.
fn third_fact(f: &Frames) -> &str {
    let names = ["Publisher", "Released", "Play time", "Story"];
    let row = text_at(f, names[0]).center().y;
    let mut at: Vec<_> = f
        .placed
        .iter()
        .filter(|(text, at, ..)| {
            names.contains(&text.as_str()) && (at.center().y - row).abs() < 2.0
        })
        .map(|(text, at, ..)| (at.left(), text.as_str()))
        .collect();
    at.sort_by(|a, b| a.0.total_cmp(&b.0));
    at.dedup_by(|a, b| a.1 == b.1);
    at.get(2).map_or("", |(_, text)| text)
}

/// The boxes over a game's two columns stand in the same two halves of the page.
#[test]
fn plugin_third_box_begins_where_the_second_column_does() {
    for look in ["high-score", "almanac"] {
        for (form, size) in [
            ("desktop", [1280., 720.]),
            ("deck", [1280., 800.]),
            ("tv", [960., 540.]),
        ] {
            let f = page(form, size, look, "en", true);
            // The stage has a button of that name.
            let options = f
                .placed
                .iter()
                .rfind(|(text, ..)| text == "Options")
                .expect("a second column");
            let words: Vec<_> = begins(&f, options.1.left()).collect();
            assert!(
                words.contains(&third_fact(&f)),
                "{look} {form}: {words:?} {:?}",
                f.drawn
            );
        }
    }
}

/// The first drawn text that begins with `start`.
fn text_at(f: &Frames, start: &str) -> Rect {
    let found = f.placed.iter().find(|(text, ..)| text.starts_with(start));
    found
        .unwrap_or_else(|| panic!("no {start} in {:?}", f.drawn))
        .1
}

#[test]
fn plugin_table_keeps_its_names_on_one_line() {
    for (form, size) in [
        ("desktop", [1280., 720.]),
        ("tv", [960., 540.]),
        ("phone", [412., 915.]),
    ] {
        let f = page(form, size, "ledger", "de", true);
        let (long, short) = (text_at(&f, "Kritiker"), text_at(&f, "Herausgeber"));
        assert!(long.height() <= short.height() + 1., "{form}: {long:?}");
        let value = text_at(&f, "85 / 100");
        assert!(value.left() >= long.right() + 8., "{form}: {value:?}");
    }
    // Next to a value of two lines a name stands on the first of them.
    let f = page("phone", [300., 700.], "ledger", "de", true);
    let (name, value) = (text_at(&f, "Herausgeber"), text_at(&f, "Helios"));
    assert!(value.height() > 1.8 * name.height(), "{value:?}");
    assert!((name.top() - value.top()).abs() <= 3., "{name:?} {value:?}");
}

/// The part under a look's tiles starts under the highest of them.
#[test]
fn plugin_tiles_have_air_under_them() {
    for (form, size) in [("tv", [960., 540.]), ("tablet", [750., 832.])] {
        for look in ["high-score", "almanac"] {
            let f = page(form, size, look, "de", true);
            let (value, next) = (text_at(&f, "Helios"), text_at(&f, "Info"));
            assert!(
                next.top() - value.bottom() >= 32.,
                "{look} {form}: {value:?} {next:?}"
            );
        }
    }
}

/// From the smallest window of a PC to a small phone with everything at 200 %: with the longest words every button is whole,
/// between the page's edges and clear of the others.
#[test]
fn plugin_buttons_keep_their_room_on_the_narrowest_pages() {
    let mut faults = Vec::new();
    for (form, size) in [
        ("phone", [320., 568.]),
        ("phone", [187., 333.]),
        ("phone", [160., 284.]),
        ("desktop", [720., 490.]),
        ("desktop", [288., 196.]),
    ] {
        for (look, _) in BUNDLED {
            for (game, problem, screens, runs) in [
                (false, false, false, false),
                (false, true, false, false),
                (true, false, true, false),
                (true, true, false, false),
                (true, true, true, false),
                (true, false, false, true),
                (true, false, true, true),
                (true, true, true, true),
            ] {
                let mut f = page(form, size, look, "de", game);
                if screens {
                    super::offer_monitors(&mut f, &["Odyssey G9", "Living room TV"]);
                }
                if runs {
                    super::walking::runs(&mut f, true);
                }
                if problem {
                    f.hosts.list[0].apps = crate::hosts::Apps::Failed("No answer".into());
                }
                f.settle();
                f.settle();
                let (left, right) = edges(&f);
                let ids = if game {
                    &[
                        "game-play",
                        "game-retry",
                        "game-monitor",
                        "game-star",
                        "game-options",
                        "game-quit",
                    ][..]
                } else {
                    &["hero-play", "hero-retry", "hero-options"]
                };
                let parts: Vec<_> = ids
                    .iter()
                    .filter_map(|id| Some((*id, part(&f, id)?)))
                    .collect();
                let what = format!(
                    "{look} {form} {size:?} problem={problem} screens={screens} runs={runs}"
                );
                for (n, (id, a)) in parts.iter().enumerate() {
                    if a.left() < left - 0.5 || a.right() > right + 0.5 {
                        faults.push(format!("{what}: {id} {a:?} leaves {left}..{right}"));
                    }
                    if a.width() < 24. {
                        faults.push(format!("{what}: {id} is {} wide", a.width()));
                    }
                    for (other, b) in &parts[n + 1..] {
                        if a.shrink(0.5).intersects(*b) {
                            faults.push(format!("{what}: {id} {a:?} over {other} {b:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// A tall cover in a square or wide frame leaves the frame's round corners free.
#[test]
fn plugin_whole_covers_stay_inside_round_corners() {
    let _f = page("desktop", [1280., 800.], "high-score", "en", false);
    for (width, art) in [
        (110., vec2(600., 900.)),
        (110., vec2(600., 800.)),
        (208., vec2(600., 800.)),
    ] {
        let frame = Rect::from_min_size(pos2(10., 20.), Vec2::splat(width));
        let whole = covers::whole_in(art, frame).expect("the whole cover");
        for r in [0., 6., 26., 200.] {
            let mesh =
                covers::soft_sides(egui::TextureId::default(), whole, frame, r, Color32::WHITE);
            let r = f32::min(r, width * 0.5);
            let inner = frame.shrink(r);
            for vertex in mesh.vertices.iter().filter(|v| v.color.a() > 0) {
                let out = vertex.pos - inner.clamp(vertex.pos);
                assert!(out.length() <= r + 0.01, "{width} {r}: {:?}", vertex.pos);
            }
            assert_eq!(
                mesh.calc_bounds().x_range(),
                whole.x_range(),
                "all of its width"
            );
        }
    }
}

/// A frame makes one blurred copy at most, so a page of covers scrolls on.
#[test]
fn plugin_soft_sides_are_made_one_in_a_frame() {
    let ctx = egui::Context::default();
    let cover = egui::ColorImage::filled([60, 90], Color32::RED);
    let arts: Vec<_> = (0..3)
        .map(|n| {
            let art = ctx.load_texture(format!("{n}"), cover.clone(), Default::default());
            crate::ambient::register_cover(&ctx, art.id(), &cover);
            art
        })
        .collect();
    for made in 1..=3 {
        let mut ready = 0;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let soft =
                |art: &&egui::TextureHandle| crate::ambient::soft_in_turn(ui.ctx(), art.id());
            ready = arts.iter().filter(|art| soft(art).is_some()).count();
        });
        output.textures_delta.clear();
        assert_eq!(ready, made);
    }
}

/// A row of Ledger's facts is as high as its longer half: a name of three lines does not run into the next row.
#[test]
fn plugin_a_long_name_in_a_table_stays_in_its_row() {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    crate::theme::own_palette();
    let names = ["Zeit bis zum vollständigen Abschluss", "Zweite Zeile"];
    let mut output = ctx.run_ui(Default::default(), |ui| {
        ui.set_max_width(190.);
        let fields = names.map(|name| (name, "85 / 100".to_owned()));
        crate::ui::game::table_of(ui, fields.to_vec());
    });
    output.textures_delta.clear();
    let texts: Vec<Rect> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.visual_bounding_rect()),
            _ => None,
        })
        .collect();
    let lines: Vec<f32> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::LineSegment { points, .. } => Some(points[0].y),
            _ => None,
        })
        .collect();
    assert_eq!((texts.len(), lines.len()), (4, 2), "{texts:?} {lines:?}");
    assert!(
        texts[0].height() > 30.,
        "a name of several lines: {texts:?}"
    );
    assert!(texts[0].bottom() < lines[0], "{texts:?} over {lines:?}");
}

/// Ledger's line at the foot takes nothing from the page that comes after Home, from its first picture on.
#[test]
fn plugin_a_page_after_home_has_the_foot_to_itself_at_once() {
    for work in [false, true] {
        let mut f = page("phone", [412., 915.], "ledger", "en", false);
        assert!(frame::dock(&f.ctx) > 0.);
        let host = f.hosts.list[0].id;
        f.l.go(if work {
            Screen::Apps(host)
        } else {
            Screen::Hosts
        });
        let clips = |f: &Frames| -> Vec<Rect> { f.shapes.iter().map(|s| s.clip_rect).collect() };
        f.frame(Vec::new());
        let first = clips(&f);
        f.settle();
        let foot = |clips: &[Rect]| {
            clips
                .iter()
                .map(|clip| clip.bottom())
                .filter(|y| *y < f.size.y - 1.)
                .fold(0., f32::max)
        };
        let (first, then) = (foot(&first), foot(&clips(&f)));
        // The page comes in by a few points.
        assert!(
            (first - then).abs() < 12.,
            "work={work}: {first}, then {then}"
        );
    }
}

/// Wide art fills the stage only while it stays sharp. Steam's usual banner is 1920 pixels wide and 620 high.
#[test]
fn plugin_wide_art_is_never_blown_up() {
    use crate::ui::stage::sharp_size;
    let banner = vec2(1920., 620.);
    // A full HD window at 100 %, whose stage is 800 points high.
    let size = sharp_size(banner, vec2(1920., 800.), 1.);
    assert_eq!(size.y, 800., "over all of it");
    // The window of a 4K monitor at 100 % and at 200 %: as wide as the page, twice its size.
    for density in [1., 2.] {
        let room = vec2(3840., 1700.) / density;
        let size = sharp_size(banner, room, density);
        assert_eq!(size * density, vec2(3840., 1240.), "{density}");
        // Steam's large one fills it.
        let size = sharp_size(banner * 2., room, density);
        assert_eq!(size.y, room.y, "{density}");
    }
    // A phone's pixels are too small to see.
    assert_eq!(sharp_size(banner, vec2(412., 560.), 3.).y, 560.);
    // The shop's 460 pixels stay small: a stage shows them as a colour.
    assert!(sharp_size(vec2(460., 215.), vec2(3840., 1700.), 1.).x < 1000.);
}

#[test]
fn panorama_bare_search_and_split_end_at_the_page_margin() {
    for (form, size, last, ink) in [
        ("phone", [412., 915.], "top-search-button", 8.),
        ("tablet", [1024., 768.], "top-split-screen", 9.),
    ] {
        for lang in ["en", "de"] {
            for zoom in [100, 130] {
                let mut f = page(form, size, "panorama", lang, false);
                f.l.auto_zoom = Some(zoom);
                f.size /= zoom as f32 / 100.;
                f.settle();
                f.settle();
                let (left, right) = frame::margins(&f.ctx);
                let picker = part(&f, "top-pc").unwrap();
                let button = part(&f, last).unwrap();
                let pixels = |points: f32| (points * zoom as f32 / 100.).round();
                assert_eq!(
                    pixels(f.size.x - button.center().x - ink),
                    pixels(right),
                    "{form} {lang} {zoom}% {button:?}, right {right}"
                );
                assert!(picker.right() <= button.left());
                if form == "phone" {
                    assert!((picker.left() + 12. - left).abs() <= 1.);
                }
            }
        }
    }
}

#[test]
fn panorama_grouped_captions_cover_the_printed_name() {
    // Desktop has its title printed at the foot of the demo art, just behind the caption.
    let mut f = scene("desktop", [1280., 800.], false);
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    f.l.select_plugin(
        &f.ctx,
        Event::Use {
            choice: choice("panorama"),
        },
    );
    f.l.toast = None;
    demo_page(&mut f, demo::Page::Home);
    f.settle();
    let mut view = f.l.home_view();
    view.group = HomeGroup::Installation;
    f.l.change_view(view, &mut Vec::new());
    f.settle();
    f.settle();
    let name = f.placed.iter().find(|(t, ..)| t == "Desktop").unwrap().1;
    let mut canvas = crate::shot::Canvas::new(1280, 800);
    canvas.update_textures(&f.textures);
    canvas.paint(&f.ctx.tessellate(f.shapes.clone(), 1.), 1.);
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        canvas.save(&std::path::Path::new(&dir).join("grouped.png"));
    }
    let y = name.top() as usize;
    for x in name.left() as usize..name.right() as usize {
        assert!(
            canvas.pixel(x, y - 3)[0] < 0.01,
            "second name above {name:?}"
        );
    }
}
