//! Where a look's parts stand in the room a page really has: its width, its height, the size of its letters and whether
//! the stage has half of a folded screen to itself. The name of the device does not matter. Android and the shared
//! interface ask here, so a look cannot leave the rules in `client/plugins/README.md`.

use super::*;
use serde::{Deserialize, Serialize};

/// The page between its margins and its bars, in dp.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Room {
    pub width: f32,
    pub height: f32,
    /// How much larger than usual the player's letters are.
    pub text: f32,
    /// The player's size of a cover against the usual one.
    pub cover: f32,
    /// Between two covers.
    pub gap: f32,
    /// Between the two columns under a game's stage; 0 where they stand under each other.
    pub aside: f32,
    /// What the button hints take of a page's foot while keys are in use: Home's first row ends over them.
    pub hints: f32,
    /// How much of the height is the place of a TV's hidden bar, which Home's stage in the middle takes too.
    pub over: f32,
    /// Home's stage in the middle has buttons on both sides of Play and larger games under it. Android's does not yet.
    pub beside: bool,
    /// A phone in the hands: held sideways it has the stage in the middle and not the strip.
    pub touch: bool,
    pub tv: bool,
    pub game: bool,
    pub part: Part,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            width: 379.0,
            height: 740.0,
            text: 1.0,
            cover: 1.0,
            gap: 16.0,
            aside: 0.0,
            hints: 0.0,
            over: 0.0,
            beside: false,
            touch: false,
            tv: false,
            game: false,
            part: Part::Whole,
        }
    }
}

/// What a room holds. Half open, the stage and the games have a half each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    #[default]
    Whole,
    Stage,
    Games,
}

/// How the picture, the words and the buttons stand to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    /// The picture over the words over the buttons.
    Above,
    /// The picture next to the words, the buttons under both.
    Under,
    /// The picture next to the words and their buttons.
    Beside,
    /// Everything in one line.
    Line,
    /// Words, Play and its label in the middle.
    Center,
    /// Words, then the buttons with a round Play at the end, in one slim line over the picture. Only with [`Room::beside`].
    Strip,
    /// Words over Play at the foot of the artwork, which is the whole page.
    Foot,
}

/// The one row of games under a stage at the foot of its artwork.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct Strip {
    /// A cover's width and height. They have no names under them, for the page names the game the player is at.
    pub cover: f32,
    pub high: f32,
    /// How many rows lie over each other: one, and in a half of a folded screen as many as it holds.
    pub lines: u8,
    /// What the covers take of the page, with the air under them.
    pub height: f32,
    /// How high the line of All games, Favourites and the order of the games is, right over the covers. At 0 they stand at the
    /// end of Play's line.
    pub line: f32,
    /// What is known of the game stands beside Play. Else it is under the name.
    pub facts: bool,
}

/// One column grid for a page: grids, shelves and results use the same columns.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct Cells {
    pub columns: u8,
    /// A cover's width.
    pub width: f32,
    pub height: f32,
    /// Lines for the words under a cover. A small one has two, which a name shares with what its game is doing.
    pub names: u8,
    /// A heading, its covers and their names.
    pub row: f32,
    /// A narrow page's shelf shows a part of the next cover, and its grid has whole columns.
    pub shelf: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct Place {
    pub order: Order,
    /// The most the picture may take.
    pub picture: [f32; 2],
    /// How large it gets where the words and buttons beside it are higher: it grows with them, and all begin and end together.
    pub grown: [f32; 2],
    /// The least height at which it is still worth its place.
    pub least: f32,
    /// The most the stage takes, its air above and below included, so the first row stands whole under it.
    pub most: f32,
    /// The least a stage in the middle takes.
    pub fill: f32,
    /// Above the stage, inside its panel, and between the picture and the words.
    pub top: f32,
    pub pad: f32,
    pub gap: f32,
    /// Between the words and the buttons, and under the stage.
    pub after: f32,
    pub foot: f32,
    /// The title in sp; the second size is for one that would need more than two lines.
    pub title: [f32; 2],
    /// The round Play in the middle.
    pub play: f32,
    /// Play takes what its line has left. Else it hugs its word.
    pub wide_play: bool,
    /// Name and Play in the middle of a phone held sideways: one line over the name, and no word under Play.
    pub slim: bool,
    /// The other buttons stand under Play instead of next to it.
    pub below: bool,
    /// Where the destinations are at the foot, Home's stage stands right over them, near the thumbs, and the games over it.
    pub dock: bool,
    /// Only where the artwork is the page.
    pub strip: Option<Strip>,
    pub cells: Cells,
}

/// Below this the page is one column.
const NARROW: f32 = 560.0;
/// The least and the most a page is laid out for. One that is smaller, as a window is while it is dragged, is cut or scrolls.
pub(super) const LEAST: f32 = 96.0;
pub(super) const MOST: f32 = 20_000.0;
/// A stage in the middle and a whole row under it need this height. In less the stage is a strip, this high.
const STRIP_BELOW: f32 = 390.0;
const STRIP: f32 = 68.0;
/// A phone held sideways whose page is lower than this has a smaller Play.
const SLIM_LOW: f32 = 330.0;
/// How much lower a heading is that is no button.
pub const PLAIN_HEAD: f32 = 14.0;
/// The most covers in a row.
const COLUMNS: u8 = 24;

/// Between the two. What is no number becomes the least, which `clamp` would leave as it is.
pub(super) fn within(value: f32, least: f32, most: f32) -> f32 {
    value.max(least).min(most)
}

impl Room {
    /// The room with numbers that can be worked with, whatever the window says.
    fn sane(&self) -> Self {
        let width = within(self.width, LEAST, MOST);
        Self {
            width,
            height: within(self.height, LEAST, MOST),
            text: within(self.text, 0.5, 4.0),
            cover: within(self.cover, 0.25, 4.0),
            gap: within(self.gap, 0.0, 32.0),
            aside: within(self.aside, 0.0, width * 0.5),
            hints: within(self.hints, 0.0, 200.0),
            over: within(self.over, 0.0, 200.0),
            ..*self
        }
    }

    /// One column of words over buttons as wide as the page.
    fn narrow(&self) -> bool {
        self.width < NARROW + 90.0 * (self.text - 1.0).max(0.0)
    }

    fn low(&self) -> bool {
        self.height < 440.0
    }

    /// A line's words need more of the page beside its buttons.
    fn narrow_line(&self) -> bool {
        self.width < NARROW + 260.0 * (self.text - 1.0).max(0.0)
    }

    /// Home's stage in the middle is a strip here: on a phone held sideways, or in a flat window.
    fn strip(&self, page: &Page) -> bool {
        self.flat(page) && !self.touch
    }

    /// The same room in a hand: name and Play stand in the middle, as on a TV, as low as they can.
    pub fn slim(&self, page: &Page) -> bool {
        self.flat(page) && self.touch
    }

    fn flat(&self, page: &Page) -> bool {
        page.stage == Stage::Center
            && self.beside
            && !self.tv
            && !self.game
            && self.part == Part::Whole
            && !self.narrow()
            && self.height < STRIP_BELOW
    }

    /// The stage fills this room.
    pub(super) fn alone(&self) -> bool {
        self.part == Part::Stage
    }
}

fn aspect(covers: Covers) -> f32 {
    match covers {
        Covers::Poster => 1.5,
        Covers::Wide => 9.0 / 16.0,
        Covers::Square => 1.0,
    }
}

/// How many lines the words under a cover have that is `width` wide: a name is no longer cut to its first word on a small one.
pub fn name_lines(names: Names, width: f32, text: f32) -> u8 {
    1 + u8::from(names == Names::Under && width < 160.0 * text.max(1.0))
}

/// The columns, and covers small enough that the first row of games stands whole under the stage where there is room for both.
pub fn cells(page: &Page, spacing: f32, room: &Room) -> Cells {
    let room = &room.sane();
    let narrow = room.narrow();
    let tall = aspect(page.covers);
    let slim = room.slim(page);
    let target = room.cover
        * match page.covers {
            Covers::Poster | Covers::Square if room.tv => 110.0,
            Covers::Wide if room.tv => 204.0,
            Covers::Poster if room.low() => 112.0,
            Covers::Poster if narrow => 116.0,
            Covers::Poster => 142.0,
            Covers::Wide if room.strip(page) => 220.0,
            // Three beside each other, and the next one looks in.
            Covers::Wide if slim => (room.width + room.gap) / 3.0 - room.gap,
            Covers::Wide if room.low() => 176.0,
            Covers::Wide if narrow => 172.0,
            // About four beside each other, and never so high that the stage has no room.
            Covers::Wide if room.beside => ((room.width + room.gap) / 4.0 - room.gap)
                .min(room.height * 0.33 * 16.0 / 9.0)
                .max(284.0),
            Covers::Wide => 236.0,
            Covers::Square if room.low() => 124.0,
            Covers::Square => 168.0,
        };
    // With large letters a cover stays as wide as a usual word of its name.
    let word = if page.names == Names::Under && room.text > 1.0 && !room.tv {
        74.0 * room.text
    } else {
        0.0
    };
    let target = target.max(word);
    let line = |points: f32| points * room.text.max(1.0);
    // A name, and under a running game's its state.
    let state = matches!(page.rows.first(), Some(Row::Recent | Row::Yours));
    let words = |lines: u8| {
        if page.library == Library::List {
            0.0
        } else if page.names == Names::Over {
            // Nothing stands under such a cover but the air to the page's end.
            16.0
        } else {
            10.0 + f32::from(lines.max(1 + u8::from(state))) * line(20.0)
        }
    };
    // A shelf's heading stands closer to its covers than the one of a grid's or a list's section. On a TV and on a phone held
    // sideways the one of Your games is no button, and needs no room for a focus ring.
    let yours_first =
        room.beside && page.stage == Stage::Center && page.rows.first() == Some(&Row::Yours);
    let plain = (room.tv || slim) && yours_first;
    let head = if plain { 24.0 - PLAIN_HEAD } else { 24.0 }
        + line(24.0)
        + if page.library == Library::Rows {
            0.0
        } else {
            16.0
        };
    let of = |columns: u8| {
        let width = (room.width + room.gap) / f32::from(columns) - room.gap;
        let shelf = if narrow {
            // A shelf that ends in the middle of a cover says that it goes on.
            let shown = f32::from(columns.max(2))
                - if page.covers == Covers::Wide {
                    0.55
                } else {
                    0.4
                };
            ((room.width + room.gap) / shown - room.gap).min(width * 1.4)
        } else {
            width
        };
        let names = name_lines(page.names, width, room.text);
        let row = if page.library == Library::List {
            head + 3.0 * line(52.0)
        } else {
            // Your games are a shelf, also over a grid.
            let cover = if page.library == Library::Grid && !yours_first {
                width
            } else {
                shelf
            };
            head + cover * tall + words(names)
        };
        Cells {
            columns,
            width,
            height: width * tall,
            names,
            row,
            shelf,
        }
    };
    let least = if narrow { 2.0 } else { 3.0 };
    let fit = (room.width + room.gap) / (target + room.gap);
    // Rounded up, the covers would be smaller than the word again.
    let first = if target > word {
        fit.round()
    } else {
        fit.floor()
    }
    .clamp(least, f32::from(COLUMNS)) as u8;
    let mut best = of(first);
    // The lines of a list are as high in any number of columns.
    if room.tv || slim || room.alone() || room.game || page.library == Library::List {
        return best;
    }
    let bare = room.part == Part::Games;
    // Smaller covers only where they win the whole row. A window too low for that scrolls and keeps its covers large.
    let want = if bare {
        0.0
    } else {
        wanted(page, spacing, room)
    };
    let smallest = (target * if bare { 0.6 } else { 0.76 }).max(word);
    let mut columns = first;
    while best.row + want > room.height {
        columns += 1;
        best = of(columns);
        if best.width < smallest || columns > COLUMNS {
            return of(first);
        }
    }
    best
}

/// A stage's height before its picture has to give way.
fn wanted(page: &Page, spacing: f32, room: &Room) -> f32 {
    let text = room.text.max(1.0);
    match page.stage {
        Stage::Line if room.narrow_line() => 150.0 * text,
        Stage::Line => 96.0 * text + 24.0,
        Stage::Center if room.strip(page) => STRIP,
        Stage::Center if room.low() => 190.0,
        Stage::Center => 300.0,
        _ if room.low() => 176.0,
        _ if room.narrow() => 330.0,
        _ => 232.0 + 40.0 * (spacing - 1.0).max(0.0),
    }
}

/// The width of a picture that ends the line begins where a column under it does: whole covers on Home, the second column on
/// a game's page. None where no such width is close to the one it would have.
fn columns_near(page: &Page, room: &Room, cells: &Cells, width: f32) -> Option<f32> {
    // On a game's page the picture may get as flat as a film on a low page: 2.4 to 1.
    let most = width * if room.game { 1.35 } else { 1.25 };
    let near = |whole: &f32| *whole >= width * 0.8 && *whole <= most;
    if room.game {
        Some((room.width - room.aside) / 2.0).filter(|whole| room.aside > 0.0 && near(whole))
    } else if room.alone() || page.library == Library::List {
        None
    } else {
        (1..=cells.columns / 2)
            .map(|columns| f32::from(columns) * (cells.width + room.gap) - room.gap)
            .rfind(near)
    }
}

/// The line of All games, Favourites and the order, where the page is too narrow for it beside Play.
pub const SWITCH: f32 = 48.0;

/// One row of small covers, and what the page needs over it. They are as high in every shape: tall ones are narrower, and more fit.
pub fn strip(covers: Covers, room: &Room) -> Strip {
    let room = room.sane();
    let gap = room.gap;
    let tall = if covers == Covers::Poster { 1.5 } else { 1.0 };
    let (narrow, text) = (room.narrow(), room.text.max(1.0));
    let beside = room.width >= 640.0 + 300.0 * (text - 1.0) && room.part == Part::Whole;
    let facts = room.part != Part::Games && room.width >= 800.0 + 300.0 * (text - 1.0);
    let air = if room.tv {
        10.0
    } else {
        16.0_f32.max(room.hints)
    };
    let near = (room.cover
        * if room.tv {
            96.0
        } else if room.low() {
            88.0
        } else if narrow {
            104.0
        } else {
            (room.height * 0.145).clamp(112.0, 168.0)
        })
    .max(48.0 * tall);
    if room.part == Part::Games {
        // Half a screen of games: as many rows as it holds, as large as fills it.
        let free = room.height - SWITCH - air + gap;
        let lines = (free / (near + gap)).floor().clamp(1.0, 6.0);
        let high = (free / lines - gap).clamp(48.0 * tall, near * 1.4).floor();
        return Strip {
            cover: (high / tall).floor(),
            high,
            lines: lines as u8,
            height: lines * (high + gap) - gap + air,
            line: SWITCH,
            facts,
        };
    }
    // The name, Play and what stands between them stay on the first screen with some of the artwork over them.
    let words = 40.0 * text
        + 76.0
        + if beside { 0.0 } else { SWITCH }
        + if facts { 0.0 } else { 24.0 * text };
    let most = (room.height - words - if room.low() { 24.0 } else { 120.0 }).max(48.0 * tall);
    let near = near.min(most);
    // A row that ends in the middle of a cover says that it goes on. With the width for it the last whole one ends where the page does.
    let fits = (room.width + gap) / (near / tall + gap);
    let shown = if narrow {
        fits.floor().max(2.0) + 0.4
    } else {
        fits.round()
            .max(((room.width + gap) / (most / tall + gap)).ceil())
            .max(2.0)
    };
    // Not rounded: over a dozen covers it would leave the last one short of the page's edge.
    let cover = ((room.width + gap) / shown - gap).min(most / tall);
    let high = (cover * tall).floor();
    Strip {
        cover,
        high,
        lines: 1,
        height: high + air,
        line: if beside { 0.0 } else { SWITCH },
        facts,
    }
}

/// A stage at the foot of its artwork: everything that is pressed is in the lower part of the page.
fn foot(page: &Page, room: &Room, cells: Cells) -> Place {
    let strip = strip(page.covers, room);
    let (narrow, low) = (room.narrow(), room.low());
    let under = if room.alone() {
        0.0
    } else if page.library == Library::Rows {
        strip.line + strip.height
    } else {
        // The first games of a grid or a list, which goes on below.
        strip.line + cells.row.min(room.height * 0.4)
    };
    let gap = if room.tv {
        22.0
    } else if low {
        14.0
    } else {
        20.0
    };
    let most = (room.height - under).max(1.0);
    Place {
        order: Order::Foot,
        picture: [0.0; 2],
        grown: [0.0; 2],
        least: 0.0,
        most,
        fill: most,
        top: if low { 4.0 } else { 16.0 },
        pad: 0.0,
        gap,
        after: if low { 12.0 } else { 18.0 },
        // The covers stand a little closer to their own line than to Play.
        foot: if room.alone() {
            20.0
        } else if strip.line > 0.0 {
            8.0
        } else {
            gap
        },
        title: match () {
            () if room.tv => [40.0, 30.0],
            () if low || narrow => [30.0, 24.0],
            () => [40.0, 30.0],
        },
        play: 52.0,
        wide_play: narrow,
        slim: false,
        below: false,
        dock: false,
        strip: Some(strip),
        cells,
    }
}

pub fn place(page: &Page, spacing: f32, room: &Room) -> Place {
    let room = &room.sane();
    let cells = cells(page, spacing, room);
    if page.stage == Stage::Foot {
        return foot(page, room, cells);
    }
    let low = room.low();
    let strip = room.strip(page);
    let slim = room.slim(page);
    // A half to itself is too much for one line: there it shows the cover as the others do.
    let line = page.stage == Stage::Line && !room.alone();
    let narrow = room.narrow() || line && room.narrow_line();
    let center = page.stage == Stage::Center;
    let panel = page.panel || page.stage == Stage::Line;
    let cover = page.picture == Picture::Cover || page.stage == Stage::Line;
    // The library's own heading looks in under a short first row, so that a page with two favourites does not seem to end there.
    // Under a stage in the middle with buttons beside Play a part of the next heading does.
    let beside = center && room.beside && !room.game;
    let next = if room.tv || room.height < 600.0 {
        0.0
    } else if beside {
        40.0
    } else if narrow || page.library != Library::Grid {
        0.0
    } else {
        72.0
    };
    let under = if room.alone() {
        0.0
    } else {
        cells.row + room.hints.max(next)
    };
    // What the first row leaves. A page with room to spare still keeps the stage to its share.
    let share = match page.stage {
        _ if room.alone() => 1.0,
        Stage::Center if room.game => 0.62,
        Stage::Center => 0.72,
        _ if narrow => 0.66,
        _ => 0.54,
    };
    let left = if room.game {
        room.height
    } else {
        room.height - under
    };
    let most = if strip {
        STRIP
    } else if slim {
        // The words, Play and the air between them.
        if room.height < SLIM_LOW { 154.0 } else { 167.0 }
    } else {
        left.min(room.height * share)
            .min(if room.alone() { f32::MAX } else { 620.0 })
            .max(if line { 96.0 } else { 150.0 })
    };
    // Over the words of a page that is hardly higher than wide, a picture would be a flat strip.
    let tight = narrow && !cover && most < 300.0_f32.max(room.width * 0.65);
    let order = match page.stage {
        Stage::Center if strip => Order::Strip,
        Stage::Center => Order::Center,
        _ if line && narrow => Order::Under,
        _ if line => Order::Line,
        _ if !narrow => Order::Beside,
        _ if cover && !room.alone() && room.width >= 180.0 * room.text.max(1.3) => Order::Under,
        _ if tight => Order::Under,
        _ => Order::Above,
    };
    let top = match order {
        _ if room.tv => 2.0,
        _ if room.alone() && panel => 16.0,
        Order::Center | Order::Strip => 0.0,
        _ if narrow || low => 8.0,
        _ => 16.0,
    };
    let pad = match () {
        () if !panel => 0.0,
        () if line => 12.0,
        () if narrow || low || room.tv => 16.0,
        () => 24.0,
    };
    let foot = match order {
        _ if room.tv => 12.0,
        _ if room.alone() => 16.0,
        _ if low => 8.0,
        _ => 16.0,
    };
    let after = spacing
        * match order {
            _ if line => 14.0,
            _ if room.tv && room.text >= 1.5 => 6.0,
            _ if low || room.tv => 12.0,
            Order::Center => 20.0,
            _ => 18.0,
        };
    let gap = (spacing
        * match order {
            _ if line => 18.0,
            Order::Above => 18.0,
            Order::Under => 16.0,
            _ if low || room.tv => 28.0,
            _ => 36.0,
        })
    .round();
    let inner = room.width - 2.0 * pad;
    let tallest = (most - top - foot - 2.0 * pad).max(64.0);
    let (picture, grown) = if line {
        ([48.0, 72.0], [48.0, 72.0])
    } else {
        let ratio = match page.picture {
            _ if cover => 2.0 / 3.0,
            Picture::Square if order == Order::Above => 4.0 / 3.0,
            Picture::Square => 1.0,
            _ => 16.0 / 9.0,
        };
        // In the upper half of a screen large letters need the width: words in few lines, and the buttons in one row.
        let words = if room.alone() && low {
            (room.text / 1.3).max(1.0)
        } else {
            1.0
        };
        let widest = match order {
            Order::Above if cover => inner * 0.72,
            Order::Above => inner,
            // The words beside it keep a line that holds a word.
            Order::Under => {
                (inner * 0.42).min((inner - gap - 150.0_f32.max(135.0 * room.text)).max(64.0))
            }
            _ if page.picture == Picture::Wide => inner * 0.48 / words,
            _ => inner * 0.4 / words,
        };
        let highest = match order {
            // The buttons need the rest of a low page: Play stays on the first screen.
            Order::Under if low => tallest.min(102.0),
            Order::Above | Order::Under => tallest,
            _ if room.tv && page.picture == Picture::Wide => 197.0,
            // A card has an edge of its own around the picture, and a TV's first row stands whole over the button hints.
            _ if room.tv && panel && !room.game => 162.0,
            _ if room.tv => 176.0,
            _ => tallest.min(340.0),
        };
        let width = widest.min(highest * ratio);
        let wide =
            order == Order::Beside && page.picture == Picture::Wide && !panel && words == 1.0;
        if let Some(whole) = wide
            .then(|| columns_near(page, room, &cells, width))
            .flatten()
        {
            // It may be a little flatter than its art, so that it stays as low as the page asks.
            let height = (whole / ratio).min(highest);
            let grown = (whole / ratio).max(height * 1.2);
            ([whole, height.round()], [whole, grown.round()])
        } else {
            let grown = if order == Order::Beside {
                widest
            } else {
                width
            };
            let size = |width: f32| {
                let height = width / ratio;
                // Beside large letters on a narrow page a wide picture would be a strip: there it is a square.
                let strip = order == Order::Under && width < 96.0;
                let height = if strip { height.max(width) } else { height };
                [width.round(), height.round()]
            };
            (size(width), size(grown))
        }
    };
    let large_type = room.tv && !room.game && room.text >= 1.5;
    let over_bar = beside && room.tv && !large_type && room.over > 0.0;
    let title = match order {
        // A TV's stage shares the screen with one row and the remote's hints.
        _ if room.tv && large_type => [26.0, 22.0],
        _ if over_bar => [48.0, 32.0],
        _ if room.tv && !line => [42.0, 32.0],
        Order::Line => [22.0, 19.0],
        Order::Strip => [20.0, 18.0],
        _ if slim && room.height < SLIM_LOW => [30.0, 24.0],
        _ if slim => [34.0, 28.0],
        _ if line => [19.0, 17.0],
        Order::Center if low => [30.0, 24.0],
        Order::Center if narrow => [36.0, 28.0],
        Order::Center => [48.0, 36.0],
        _ if low => [30.0, 24.0],
        _ if narrow => [30.0, 24.0],
        // A square page has half of its width for the words.
        _ if room.width < 800.0 => [40.0, 30.0],
        _ => [48.0, 34.0],
    };
    let play = if room.tv {
        match () {
            () if large_type => 56.0,
            () if over_bar => 88.0,
            () => 84.0,
        }
    } else if strip {
        52.0
    } else if slim {
        if room.height < SLIM_LOW { 68.0 } else { 76.0 }
    } else if low && (most < 230.0 || most < 150.0 * room.text) {
        60.0
    } else if low || most < 330.0 {
        80.0
    } else if beside {
        88.0
    } else if narrow {
        96.0
    } else {
        104.0
    };
    Place {
        order,
        picture,
        grown,
        least: if line { 64.0 } else { picture[1].min(88.0) },
        most,
        fill: if !center || slim {
            0.0
        } else if room.alone() {
            most
        } else if room.tv {
            // The bar over it is not in this room, and the first row stands whole under it.
            let fill: f32 = if room.game {
                288.0
            } else if large_type {
                244.0
            } else if over_bar {
                // The air under a row may go under the hints, so that nothing of the next one shows.
                (room.height - cells.row + 5.0).max(0.0)
            } else {
                248.0
            };
            fill.min(room.height)
        } else {
            most
        },
        top,
        pad,
        gap,
        after: after.round(),
        foot,
        title,
        play,
        wide_play: matches!(order, Order::Above | Order::Under) && room.narrow(),
        slim,
        below: center && !beside && !room.tv && most >= 360.0,
        dock: line && !room.game && !room.tv && room.part == Part::Whole && room.height >= 480.0,
        strip: None,
        cells,
    }
}
