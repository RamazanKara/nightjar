//! Format 1, parts 1. Unknown names fall back independently so newer files stay usable.

use serde::{Deserialize, Serialize};

macro_rules! part {
    ($name:ident: $first:ident $(, $other:ident)*) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name {
            $($other,)*
            #[default]
            #[serde(other)]
            $first,
        }
    };
}

part!(Stage: Side, Center, Beside, Line, Foot);
part!(Picture: Wide, Cover, Square);
part!(At: Start, End);
part!(Facts: Line, Chips, Tiles, Table, None);
part!(Library: Rows, Grid, List);
part!(Covers: Poster, Wide, Square);
part!(Names: Under, Over);
part!(Bar: Visible, Hidden);
part!(Face: Figtree, System, Serif, Rounded, Mono, Pixel);
part!(Background: Plain, Glow, Floor);
part!(Ring: Text, Accent);
part!(Space: Regular, Compact, Roomy);
part!(Motion: Regular, Calm, Quick, None);
part!(Sounds: Calm, Facet, Glass, Wood, Arcade);

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Form {
    Phone,
    Tablet,
    #[default]
    Desktop,
    Tv,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Row {
    Recent,
    Favourites,
    Stores,
    Yours,
    All,
    Library,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Block {
    Stream,
    About,
    Ratings,
    Time,
    Alike,
}

/// Round control. The renderer caps it at half the height.
pub const ROUND: u16 = 999;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Shape {
    pub control: u16,
    pub surface: u8,
    pub cover: u8,
    pub line: u8,
}

impl Parts {
    /// The artwork is the look's page: its bar has no fields, Play is the colour of the words, and one row of games stands
    /// at the foot.
    pub fn art_is_page(&self) -> bool {
        self.home.stage == Stage::Foot
    }
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            control: 12,
            surface: 18,
            cover: 12,
            line: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Faces {
    pub titles: Face,
    pub text: Face,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Focus {
    pub ring: Ring,
    pub grow: f32,
}

impl Default for Focus {
    fn default() -> Self {
        Self {
            ring: Ring::Text,
            grow: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Backdrop {
    pub kind: Background,
    pub to: Option<Rgb>,
    #[serde(rename = "toNight")]
    pub to_night: Option<Rgb>,
    pub ink: Option<Rgb>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Page {
    pub stage: Stage,
    pub picture: Picture,
    pub at: At,
    pub panel: bool,
    pub facts: Facts,
    pub bar: Bar,
    pub about: bool,
    pub rows: Vec<Row>,
    pub library: Library,
    pub covers: Covers,
    pub names: Names,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Parts {
    pub shape: Shape,
    pub space: Space,
    #[serde(rename(deserialize = "type"))]
    pub faces: Faces,
    pub background: Backdrop,
    pub focus: Focus,
    pub motion: Motion,
    pub sounds: Sounds,
    pub home: Page,
    pub game: Page,
}

/// JSON input is exactly #RRGGBB. Output is an unsigned 24-bit RGB number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Rgb(pub u32);

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.strip_prefix('#')
            .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("expected #RRGGBB"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct Swatch {
    pub canvas: Rgb,
    pub surface: Rgb,
    pub control: Rgb,
    pub selected: Rgb,
    pub text: Rgb,
    pub quiet: Rgb,
    pub accent: Rgb,
}
