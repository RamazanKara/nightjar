//! The rules a look cannot leave, at every size of window a page meets.

use super::*;

/// Width and height between margins and bars, in dp, as Nightjar's pages have them.
const ROOMS: &[(&str, f32, f32)] = &[
    ("cover screen", 379.0, 744.0),
    ("opened upright", 702.0, 632.0),
    ("opened sideways", 752.0, 604.0),
    ("half of the opened screen", 343.0, 620.0),
    ("the opened screen's upper half", 702.0, 300.0),
    ("flip phone, outer screen", 347.0, 240.0),
    ("the opened screen with everything larger", 540.0, 520.0),
    ("small phone", 288.0, 520.0),
    ("phone", 361.0, 640.0),
    ("phone sideways", 760.0, 285.0),
    ("tablet sideways", 1200.0, 656.0),
    ("tablet upright", 752.0, 1060.0),
    ("handheld", 805.0, 421.0),
    ("desktop", 1520.0, 880.0),
];
/// Half open: the half the stage has to itself.
const PANES: &[(&str, f32, f32)] = &[
    ("book", 343.0, 640.0),
    ("table", 752.0, 280.0),
    ("flip", 379.0, 390.0),
];

/// A custom recipe covering rounded typography, glow backdrop, grid library, square covers and panel.
fn custom_soft_look(form: Form) -> Look {
    const RECIPE: &[u8] = br##"{ "format": 1, "id": "soft-grid", "version": 1, "name": "Soft Grid", "author": "Test",
      "license": "CC0-1.0", "best": ["phone", "tablet"],
      "summary": "Soft colors, square covers in a grid.",
      "description": "Custom look covering rounded font, glow backdrop, grid library, square covers and panel.",
      "palettes": [{ "id": "lilac", "name": "Lilac",
        "night": { "canvas": "#17142B", "surface": "#231F3E", "control": "#332D57", "selected": "#433B70", "text": "#F8F6FF", "quiet": "#D2CBEC", "accent": "#A996FF" },
        "day":   { "canvas": "#F4F0FF", "surface": "#FFFFFF", "control": "#E7E0FB", "selected": "#DAD0F7", "text": "#231B45", "quiet": "#554B7D", "accent": "#6243E0" } }],
      "shape": { "control": "round", "surface": 32, "cover": 26, "line": 0 },
      "space": "roomy", "type": { "titles": "rounded", "text": "rounded" },
      "background": { "kind": "glow", "to": "#FFE3EC", "toNight": "#3A2350" }, "focus": { "ring": "accent", "grow": 1.04 }, "motion": "calm", "sounds": "wood",
      "home": { "stage": "beside", "picture": "square", "at": "start", "panel": true, "facts": "none", "rows": ["favourites", "library"], "library": "grid", "covers": "square", "names": "under" },
      "game": { "stage": "beside", "picture": "square", "at": "start", "panel": true, "facts": "chips", "blocks": ["about", "stream"] } }"##;
    read(RECIPE)
        .unwrap()
        .resolve(
            "",
            &Options {
                form,
                ..Options::default()
            },
        )
        .unwrap()
}

fn looks(form: Form) -> Vec<Look> {
    BUNDLED
        .iter()
        .map(|(id, _)| {
            bundled(id)
                .unwrap()
                .resolve(
                    "",
                    &Options {
                        form,
                        ..Options::default()
                    },
                )
                .unwrap()
        })
        .chain(std::iter::once(custom_soft_look(form)))
        .collect()
}

/// Half open: the half with the games.
const HALVES: &[(&str, f32, f32)] = &[
    ("book", 343.0, 700.0),
    ("table", 702.0, 300.0),
    ("table sideways", 752.0, 340.0),
];

fn each(mut f: impl FnMut(&str, &Look, &Page, Room, Place)) {
    for text in [1.0, 1.3, 2.0] {
        for game in [false, true] {
            for look in looks(Form::Phone) {
                let page = if game {
                    &look.parts.game
                } else {
                    &look.parts.home
                };
                if page.stage == Stage::Side {
                    continue;
                }
                let rooms = ROOMS.iter().map(|r| (r, false));
                for (&(name, width, height), alone) in rooms.chain(PANES.iter().map(|r| (r, true)))
                {
                    let part = if alone { Part::Stage } else { Part::Whole };
                    for beside in [false, true] {
                        let room = Room {
                            width,
                            height,
                            text,
                            game,
                            part,
                            beside,
                            ..Room::default()
                        };
                        let id = &look.choice.id;
                        let at = format!("{id} {name} {text} game={game} beside={beside}");
                        f(&at, &look, page, room, place(page, look.spacing, &room));
                    }
                }
            }
        }
    }
}

#[test]
fn a_whole_row_of_games_stands_under_every_stage_that_has_the_height_for_it() {
    each(|at, _, _, room, p| {
        if room.game || room.part != Part::Whole || room.height < 560.0 || room.text > 1.3 {
            return;
        }
        let row = p.strip.map_or(p.cells.row, |s| s.line + s.height);
        assert!(p.most + row <= room.height + 0.5, "{at}: {p:?}");
    });
}

#[test]
fn the_lower_half_of_a_folded_screen_shows_a_whole_row() {
    for look in looks(Form::Phone) {
        for &(name, width, height) in HALVES {
            let room = Room {
                width,
                height,
                part: Part::Games,
                ..Room::default()
            };
            let c = cells(&look.parts.home, look.spacing, &room);
            assert!(c.row <= height, "{} {name}: {c:?}", look.choice.id);
        }
    }
}

#[test]
fn a_line_stands_near_the_thumbs_on_a_tall_page_and_shows_a_cover_in_a_half_of_its_own() {
    each(|at, _, page, room, p| {
        let line = page.stage == Stage::Line;
        assert_eq!(
            p.dock,
            line && !room.game && room.part == Part::Whole && room.height >= 480.0,
            "{at}"
        );
        if line && room.part == Part::Stage {
            assert!(
                !matches!(p.order, Order::Line) && p.picture[0] >= 90.0,
                "{at}: {p:?}"
            );
        }
    });
}

#[test]
fn a_library_in_a_grid_looks_in_under_a_short_first_row() {
    let looks = looks(Form::Tablet);
    let look = looks
        .iter()
        .find(|l| l.parts.home.library == Library::Grid)
        .unwrap();
    for (width, height) in [(702.0, 632.0), (752.0, 604.0), (1200.0, 656.0)] {
        let p = place(
            &look.parts.home,
            look.spacing,
            &Room {
                width,
                height,
                ..Room::default()
            },
        );
        assert!(
            p.most + p.cells.row + 72.0 <= height + 0.5,
            "{width}: {p:?}"
        );
    }
}

#[test]
fn a_name_has_two_lines_under_a_small_cover_and_the_row_counts_them() {
    let mut small = 0;
    each(|at, _, page, room, p| {
        let c = p.cells;
        let under = page.names == Names::Under;
        assert_eq!(
            c.names == 2,
            under && c.width < 160.0 * room.text,
            "{at}: {c:?}"
        );
        // A list has its covers on All games and in a search only.
        if page.library == Library::List || !under {
            return;
        }
        small += u32::from(c.names == 2);
        let art = if page.library == Library::Grid {
            c.height
        } else {
            c.height * c.shelf / c.width
        };
        let words = c.row - 24.0 - 24.0 * room.text - art;
        assert!(
            words >= 8.0 + 20.0 * room.text * f32::from(c.names),
            "{at}: {words} for the words, {c:?}"
        );
    });
    assert!(small > 20);
}

#[test]
fn a_picture_takes_less_than_half_of_a_low_page() {
    each(|at, _, _, room, p| {
        if p.order == Order::Under && room.height < 440.0 {
            assert!(p.picture[1] <= 0.45 * room.height, "{at}: {p:?}");
        }
    });
}

/// A TV's page is 540 dp high. The bar has 64 of them, the remote's hints 48.
#[test]
fn a_tvs_first_row_stands_whole_under_a_stage_in_the_middle() {
    for look in looks(Form::Tv) {
        let page = &look.parts.home;
        let room = Room {
            width: 864.0,
            height: 476.0,
            tv: true,
            ..Room::default()
        };
        if page.stage != Stage::Foot {
            continue;
        }
        let p = place(
            page,
            look.spacing,
            &Room {
                height: room.height - 48.0,
                ..room
            },
        );
        let strip = p.strip.unwrap();
        assert_eq!(strip.line, 0.0);
        assert_eq!(p.fill + strip.height, room.height - 48.0);
        let center = Page {
            covers: Covers::Wide,
            stage: Stage::Center,
            ..page.clone()
        };
        let p = place(&center, look.spacing, &room);
        assert!(
            p.fill + p.cells.row <= room.height - 48.0,
            "{}: {p:?}",
            look.choice.id
        );
    }
}

/// Only an app that puts buttons on both sides of Play on Home gets the sizes that go with them.
#[test]
fn a_stage_in_the_middle_is_as_before_without_buttons_beside_play() {
    let looks = looks(Form::Phone);
    let look = looks
        .iter()
        .find(|look| look.parts.home.stage == Stage::Center)
        .unwrap();
    let home = |width, height, beside| {
        let room = Room {
            width,
            height,
            beside,
            ..Room::default()
        };
        place(&look.parts.home, look.spacing, &room)
    };
    let [phone, window] = [[370.0, 740.0], [1200.0, 720.0]].map(|[w, h]| home(w, h, false));
    assert!(phone.below && window.below, "{phone:?}, {window:?}");
    assert_eq!((phone.play, window.cells.columns), (96.0, 5));
    let [phone, window] = [[370.0, 740.0], [1200.0, 720.0]].map(|[w, h]| home(w, h, true));
    assert!(!phone.below && !window.below, "{phone:?}, {window:?}");
    assert_eq!((phone.play, window.cells.columns), (88.0, 4));
}

/// A phone held sideways has the stage in one slim line, and the first row whole under it.
#[test]
fn a_stage_in_the_middle_is_a_strip_where_it_leaves_no_room_for_a_row() {
    let looks = looks(Form::Phone);
    let look = looks
        .iter()
        .find(|look| look.parts.home.stage == Stage::Center)
        .unwrap();
    let at = |room: Room| place(&look.parts.home, look.spacing, &room);
    // 667x375, 844x390, 932x430 and 956x440 without margins, bar and foot, and a window of 1000x420.
    for (width, height) in [
        (619.0, 265.0),
        (726.0, 277.0),
        (790.0, 317.0),
        (814.0, 327.0),
        (952.0, 310.0),
    ] {
        let room = Room {
            width,
            height,
            gap: 20.0,
            beside: true,
            ..Room::default()
        };
        let p = at(room);
        assert_eq!(p.order, Order::Strip, "{width}: {p:?}");
        assert!(p.most + p.cells.row <= height, "{width}: {p:?}");
        assert!(p.play + p.foot <= p.most && p.fill == p.most, "{p:?}");
        for other in [
            // Android.
            Room {
                beside: false,
                ..room
            },
            Room {
                part: Part::Stage,
                ..room
            },
            Room { game: true, ..room },
            Room { tv: true, ..room },
            Room {
                height: 420.0,
                ..room
            },
            Room {
                width: 380.0,
                ..room
            },
        ] {
            assert_eq!(at(other).order, Order::Center, "{other:?}");
        }
    }
}

#[test]
fn columns_end_where_the_page_ends() {
    each(|at, _, page, room, p| {
        let c = p.cells;
        let used = f32::from(c.columns) * (c.width + room.gap) - room.gap;
        assert!(
            (used - room.width).abs() < 0.5,
            "{at}: {used} of {}",
            room.width
        );
        assert!(c.columns >= 2, "{at}");
        if room.width >= 700.0 && page.stage != Stage::Line {
            assert_eq!(
                c.shelf, c.width,
                "{at}: a wide page's shelf leaves the grid"
            );
        } else {
            // Something of the next cover shows, and it is more than a sliver.
            let next = (room.width - (c.shelf + room.gap)) % (c.shelf + room.gap);
            assert!(
                next > 0.25 * c.shelf || room.width >= 560.0,
                "{at}: {next} of {}",
                c.shelf
            );
        }
    });
}

#[test]
fn a_wide_page_never_piles_a_picture_on_words_and_a_narrow_one_never_squeezes_them() {
    each(|at, _, page, room, p| {
        if room.width >= 700.0 {
            // Only a line goes on under its words, with large letters.
            let line = page.stage == Stage::Line && room.text > 1.0;
            assert!(
                line || !matches!(p.order, Order::Above | Order::Under),
                "{at}: {:?}",
                p.order
            );
            assert!(!p.wide_play, "{at}: Play is as wide as a page");
        }
        if matches!(p.order, Order::Beside | Order::Under) {
            let words = room.width - 2.0 * p.pad - p.picture[0] - p.gap;
            assert!(words >= 150.0, "{at}: {words} for the words, {p:?}");
        }
        let stands = p.picture[1] + 2.0 * p.pad + p.top + p.foot;
        assert!(
            page.stage == Stage::Center
                || page.stage == Stage::Line
                || stands <= p.most.max(180.0) + 1.0,
            "{at}: {stands} of {}",
            p.most
        );
    });
}

#[test]
fn turning_a_square_page_keeps_its_arrangement() {
    for look in looks(Form::Tablet) {
        for page in [&look.parts.home, &look.parts.game] {
            let of = |width, height| {
                let game = std::ptr::eq(page, &look.parts.game);
                place(
                    page,
                    look.spacing,
                    &Room {
                        width,
                        height,
                        game,
                        ..Room::default()
                    },
                )
            };
            let (up, side) = (of(702.0, 632.0), of(752.0, 604.0));
            assert_eq!(up.order, side.order, "{}", look.choice.id);
            assert_eq!(up.cells.columns, side.cells.columns, "{}", look.choice.id);
        }
    }
}

#[test]
fn nonsense_from_a_window_that_is_not_there_yet_stays_finite() {
    let look = &looks(Form::Phone)[0];
    for (width, height, text) in [
        (0.0, 0.0, 1.0),
        (1.0, 5000.0, 3.0),
        (5000.0, 1.0, 0.5),
        (-4.0, -4.0, 0.0),
    ] {
        for part in [Part::Whole, Part::Stage, Part::Games] {
            let room = Room {
                width,
                height,
                text,
                part,
                ..Room::default()
            };
            let p = place(&look.parts.home, look.spacing, &room);
            assert!(
                p.most.is_finite()
                    && p.picture.iter().all(|v| v.is_finite())
                    && p.cells.width.is_finite()
            );
            assert!(p.cells.columns >= 2 && p.play >= 48.0);
        }
    }
}

/// `cargo test … -- --ignored --nocapture plan_of` prints every number for the eye.
#[test]
#[ignore = "prints a table"]
fn plan_of_every_look() {
    each(|at, _, _, room, p| {
        if room.text > 1.0 {
            return;
        }
        println!(
            "{at:<62} {:?} pic {:?} most {:.0} of {:.0} col {} x {:.0} shelf {:.0} row {:.0} play {:.0}",
            p.order,
            p.picture,
            p.most,
            room.height,
            p.cells.columns,
            p.cells.width,
            p.cells.shelf,
            p.cells.row,
            p.play
        );
    });
}

#[test]
fn a_picture_beside_the_words_may_grow_with_them_but_leaves_them_half_of_the_page() {
    each(|what, _, _, room, place| {
        let (now, grown) = (place.picture, place.grown);
        assert!(
            grown[0] >= now[0] && grown[1] >= now[1],
            "{what}: {place:?}"
        );
        if place.order == Order::Beside {
            let inner = room.width - 2.0 * place.pad;
            assert!(grown[0] <= inner * 0.5, "{what}: {place:?}");
        } else {
            assert_eq!(grown, now, "{what}");
        }
    });
}

/// Whatever stands at the page's right half begins in one line: the picture and the covers under it, or a game's second column.
#[test]
fn a_wide_picture_begins_where_a_column_under_it_does() {
    let mut met = 0;
    each(|what, look, page, room, _| {
        if page.picture != Picture::Wide || room.text > 1.0 || room.alone() && !room.game {
            return;
        }
        for cover in [0.75, 1.0, 1.3] {
            let aside = if room.game && room.width >= 680.0 {
                32.0
            } else {
                0.0
            };
            let room = Room {
                cover,
                aside,
                ..room
            };
            let place = place(page, look.spacing, &room);
            if place.order != Order::Beside {
                continue;
            }
            let width = place.picture[0];
            let left = room.width - width;
            let apart = if room.game {
                (left - (room.width + aside) / 2.0).abs()
            } else {
                let slot = (room.width + room.gap) / f32::from(place.cells.columns);
                (left / slot - (left / slot).round()).abs() * slot
            };
            // A page too low for that has a smaller picture on purpose. Then it is clearly not the same line.
            assert!(apart < 0.01 || apart > 12.0, "{what} {cover}: {apart}");
            // On a game's page that is only where it would be flatter than a film.
            assert!(
                aside == 0.0
                    || page.panel
                    || page.stage == Stage::Line
                    || apart < 0.01
                    || (room.width - aside) / 2.0 > 2.39 * place.picture[1],
                "{what} {cover}: {place:?}"
            );
            met += usize::from(apart < 0.01);
        }
    });
    assert!(met >= 20, "{met}");
}

/// High Score's picture was a strip of 417 by 95 there.
#[test]
fn a_wide_picture_stands_beside_the_words_where_it_would_be_a_strip_over_them() {
    let mut met = 0;
    each(|what, _, page, room, place| {
        if page.picture == Picture::Wide && place.order == Order::Above && !room.alone() {
            assert!(place.most >= room.width * 0.65, "{what}: {place:?}");
            met += 1;
        }
    });
    assert!(met >= 5, "{met}");
}

/// "Brightwater" has 71 dp at the usual size of a name and was broken over two lines at twice that.
#[test]
fn a_picture_is_never_a_strip() {
    each(|what, _, _, _, place| {
        let [width, height] = place.picture;
        if place.order == Order::Foot {
            assert_eq!(place.picture, [0.0; 2], "{what}: artwork fills the page");
            let strip = place.strip.unwrap();
            assert!(
                (strip.cover * 1.5 - strip.high).abs() < 1.0,
                "{what}: {strip:?}"
            );
        } else if place.order != Order::Center {
            assert!(width >= 40.0 && height >= 40.0, "{what}: {width}x{height}");
        }
    });
}

#[test]
fn in_a_low_half_large_letters_get_the_room_of_a_smaller_play() {
    // A player's existing center recipe still gets the original round button.
    let center = Page {
        covers: Covers::Wide,
        stage: Stage::Center,
        ..Page::default()
    };
    let play = |text| {
        let room = Room {
            width: 752.0,
            height: 239.0,
            text,
            part: Part::Stage,
            ..Room::default()
        };
        place(&center, 1.0, &room).play
    };
    assert_eq!([1.0, 1.3, 2.0].map(play), [80.0, 80.0, 60.0]);
}

#[test]
fn with_large_letters_a_cover_stays_as_wide_as_a_usual_word() {
    let mut met = 0;
    each(|what, _, page, room, place| {
        if page.names != Names::Under || room.text <= 1.0 {
            return;
        }
        let few = if room.width < 740.0 { 2 } else { 3 };
        let cells = place.cells;
        assert!(
            cells.width >= 74.0 * room.text || cells.columns <= few,
            "{what}: {cells:?}"
        );
        met += 1;
    });
    assert!(met >= 50, "{met}");
}

/// Beside its buttons a line's words had four short lines on an opened foldable with letters twice as large.
#[test]
fn with_large_letters_a_line_has_its_buttons_under_the_words() {
    each(|what, _, page, room, place| {
        if page.stage != Stage::Line || room.part != Part::Whole {
            return;
        }
        let wide = room.width >= 560.0 + 260.0 * (room.text - 1.0);
        assert_eq!(place.order == Order::Line, wide, "{what}: {place:?}");
    });
}

/// Whatever is left of a window, down to nothing: every number is one, none is negative, and nothing is larger than its room.
#[test]
fn every_room_has_an_answer() {
    let sizes = [
        1.0, 20.0, 96.0, 200.0, 288.0, 560.0, 1280.0, 3840.0, 20_000.0,
    ];
    let odd = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -50.0, 0.0];
    let mut rooms: Vec<[f32; 2]> = Vec::new();
    for width in sizes {
        rooms.extend(sizes.map(|height| [width, height]));
    }
    rooms.extend(odd.iter().flat_map(|&v| [[v, 640.0], [360.0, v], [v, v]]));
    for form in [Form::Phone, Form::Desktop, Form::Tv] {
        for look in looks(form) {
            for (game, part, text) in [
                (false, Part::Whole, 1.0),
                (false, Part::Whole, 2.0),
                (false, Part::Stage, 2.0),
                (false, Part::Games, 1.0),
                (true, Part::Whole, 1.0),
                (true, Part::Whole, 2.0),
            ] {
                for &[width, height] in &rooms {
                    let page = if game {
                        &look.parts.game
                    } else {
                        &look.parts.home
                    };
                    let room = Room {
                        width,
                        height,
                        text,
                        game,
                        part,
                        tv: form == Form::Tv,
                        over: if form == Form::Tv { 60.0 } else { 0.0 },
                        beside: true,
                        ..Room::default()
                    };
                    let p = place(page, look.spacing, &room);
                    let at = format!("{} {room:?}: {p:?}", look.choice.id);
                    let c = p.cells;
                    let all = [
                        p.picture,
                        p.grown,
                        p.title,
                        [p.least, p.most],
                        [p.fill, p.top],
                        [p.pad, p.gap],
                        [p.after, p.foot],
                        [p.play, c.row],
                    ];
                    for value in all.into_iter().flatten() {
                        assert!(value.is_finite() && value >= 0.0, "{at}");
                    }
                    assert!(c.width >= 1.0 && c.height >= 1.0 && c.shelf >= 1.0, "{at}");
                    // The least page there is, for one that is smaller still.
                    let [wide, high] =
                        [width, height].map(|v| place::within(v, place::LEAST, place::MOST));
                    let columns = f32::from(c.columns);
                    assert!((1..=24).contains(&c.columns), "{at}");
                    assert!(
                        columns * (c.width + room.gap) <= wide + room.gap + 0.5,
                        "{at}"
                    );
                    assert!(c.shelf <= wide + 0.5, "{at}");
                    assert!(p.picture[0] <= wide - 2.0 * p.pad + 0.5, "{at}");
                    assert!(
                        p.least <= p.picture[1] + 0.5 || p.order == Order::Line,
                        "{at}"
                    );
                    let stands = room.tv && part == Part::Whole;
                    assert!(!stands || p.fill <= high, "{at}");
                }
            }
        }
    }
}

#[test]
fn foot_keeps_the_switch_with_the_games_and_handles_small_cover_sizes() {
    let page = Page {
        stage: Stage::Foot,
        ..Page::default()
    };
    for cover in [0.25, 0.8, 1.0, 1.25] {
        for &(_, width, height) in HALVES {
            let room = Room {
                width,
                height,
                cover,
                part: Part::Games,
                ..Room::default()
            };
            let strip = place(&page, 1.0, &room).strip.unwrap();
            assert!(strip.line + strip.height <= height);
            assert!(strip.lines >= 1 && strip.cover >= 48.0);
            let stage = place(
                &page,
                1.0,
                &Room {
                    part: Part::Stage,
                    ..room
                },
            );
            assert_eq!(stage.fill, height);
        }
    }
}
