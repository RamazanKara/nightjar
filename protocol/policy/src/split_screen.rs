//! Split screen, the same on both clients: two streams from two different PCs share one screen,
//! side by side or one above the other (`docs/split-screen.md`).
//!
//! Split screen has a resolution and a bitrate of its own, the whole screen's. Each side streams
//! half of that resolution, and the bitrate is shared between the sides by a share the player
//! picks. Each side keeps every other setting, its frame rate too, from its own PC's profile,
//! and its own sound output and microphone. Each controller, and the keyboard and mouse
//! together, belong to one side. When one side ends, the other takes the whole screen.
//!
//! Pure logic: the clients ask it for sizes, rectangles, bitrates and who plays where, and do the
//! rest themselves.

use crate::bitrate;
use crate::games_outside::comparable;
use crate::resolution_scale::{MIN_HEIGHT, MIN_WIDTH};

/// How the screen is cut in two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Layout {
    /// A vertical cut: the first side on the left, the second on the right; each is half as wide.
    #[default]
    SideBySide,
    /// A horizontal cut: the first side above, the second below; each is half as tall.
    TopBottom,
}

impl Layout {
    /// The setting's stored value.
    pub const fn key(self) -> &'static str {
        match self {
            Layout::SideBySide => "side_by_side",
            Layout::TopBottom => "top_bottom",
        }
    }

    /// Reads [`Layout::key`]; anything else is the default.
    pub fn from_key(key: &str) -> Self {
        match key {
            "top_bottom" => Layout::TopBottom,
            _ => Layout::SideBySide,
        }
    }

    /// The other layout.
    pub const fn flipped(self) -> Self {
        match self {
            Layout::SideBySide => Layout::TopBottom,
            Layout::TopBottom => Layout::SideBySide,
        }
    }
}

/// One half of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    /// Left, or top.
    First,
    /// Right, or bottom.
    Second,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::First, Side::Second];

    pub const fn other(self) -> Self {
        match self {
            Side::First => Side::Second,
            Side::Second => Side::First,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Side::First => 0,
            Side::Second => 1,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        if index == 0 {
            Side::First
        } else {
            Side::Second
        }
    }

    /// The side's name for this layout, as both clients show it.
    pub const fn label(self, layout: Layout) -> &'static str {
        match (layout, self) {
            (Layout::SideBySide, Side::First) => "Left",
            (Layout::SideBySide, Side::Second) => "Right",
            (Layout::TopBottom, Side::First) => "Top",
            (Layout::TopBottom, Side::Second) => "Bottom",
        }
    }
}

/// The stream size of one side: half of the whole screen's size along the cut, less the divider
/// between the halves ([`divider_px`]), even, and never smaller than the smallest stream either
/// app starts. On a window the size of the whole screen each side's half ([`side_rects`]) is then
/// exactly its stream's size, so its picture is drawn one pixel to one pixel.
pub fn side_size(full: (u32, u32), layout: Layout) -> (u32, u32) {
    let (w, h) = full;
    let gap = divider_px((w as i32, h as i32)) as u32;
    let half = |len: u32| even_down(len.saturating_sub(gap) / 2);
    let (w, h) = match layout {
        Layout::SideBySide => (half(w), h),
        Layout::TopBottom => (w, half(h)),
    };
    (w.max(MIN_WIDTH), h.max(MIN_HEIGHT))
}

fn even_down(value: u32) -> u32 {
    value & !1
}

/// A rectangle of the window, in its pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x as f32
            && y >= self.y as f32
            && x < (self.x + self.w) as f32
            && y < (self.y + self.h) as f32
    }
}

/// The width of the black line between the sides, in window pixels for a window of this
/// short edge: about a 270th of it, at least 2 px, always even so both halves stay equal.
pub fn divider_px(window: (i32, i32)) -> i32 {
    let short = window.0.min(window.1).max(0);
    ((short / 270).max(2) + 1) & !1
}

/// Where each side draws in a window of this size: two equal halves, even in size, with at least
/// [`divider_px`] between them. The first rectangle is [`Side::First`]'s.
pub fn side_rects(window: (i32, i32), layout: Layout) -> [Rect; 2] {
    let (w, h) = (window.0.max(0), window.1.max(0));
    let gap = divider_px(window);
    let half = |len: i32| ((len - gap).max(0) / 2) & !1;
    match layout {
        Layout::SideBySide => {
            let half = half(w);
            [
                Rect {
                    x: 0,
                    y: 0,
                    w: half,
                    h,
                },
                Rect {
                    x: w - half,
                    y: 0,
                    w: half,
                    h,
                },
            ]
        }
        Layout::TopBottom => {
            let half = half(h);
            [
                Rect {
                    x: 0,
                    y: 0,
                    w,
                    h: half,
                },
                Rect {
                    x: 0,
                    y: h - half,
                    w,
                    h: half,
                },
            ]
        }
    }
}

/// The side whose rectangle holds a point of the window, for a click or a touch. A point on the
/// divider belongs to the side it is nearer to.
pub fn side_at(window: (i32, i32), layout: Layout, x: f32, y: f32) -> Side {
    let past_middle = match layout {
        Layout::SideBySide => x >= window.0 as f32 / 2.0,
        Layout::TopBottom => y >= window.1 as f32 / 2.0,
    };
    if past_middle {
        Side::Second
    } else {
        Side::First
    }
}

/// The share of the bitrate the first side gets, in percent, as the slider offers it.
pub const SHARE_MIN: u8 = 10;
pub const SHARE_MAX: u8 = 90;
pub const SHARE_STEP: u8 = 5;
pub const SHARE_EVEN: u8 = 50;

/// A share the slider can hold: within its range and on a step.
pub fn normalize_share(percent: u8) -> u8 {
    let clamped = percent.clamp(SHARE_MIN, SHARE_MAX);
    let steps = (u32::from(clamped) + u32::from(SHARE_STEP) / 2) / u32::from(SHARE_STEP);
    (steps * u32::from(SHARE_STEP)) as u8
}

/// The whole screen's bitrate: the one chosen for split screen, or, when it is Automatic (0),
/// what a stream of the whole screen's size and rate starts at.
pub fn total_kbps(profile_kbps: u32, full: (u32, u32), fps: u32) -> u32 {
    if profile_kbps > 0 {
        profile_kbps
    } else {
        bitrate::default_kbps(full.0, full.1, fps)
    }
}

/// Each side's bitrate, first then second: the total shared by `first_share` percent, rounded so
/// the two always add up to the total.
pub fn side_kbps(total_kbps: u32, first_share: u8) -> [u32; 2] {
    let share = u64::from(normalize_share(first_share));
    let first = ((u64::from(total_kbps) * share + 50) / 100) as u32;
    [first, total_kbps - first]
}

/// What one side streams with: its size, rate and bitrate. Every other setting is its own PC's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SideStream {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

/// Both sides' streams for a whole screen of `full` pixels (split screen's resolution, or the
/// screen's own) at `fps`, with split screen's bitrate (0: Automatic).
pub fn plan(
    full: (u32, u32),
    fps: u32,
    profile_kbps: u32,
    layout: Layout,
    first_share: u8,
) -> [SideStream; 2] {
    let (width, height) = side_size(full, layout);
    let kbps = side_kbps(total_kbps(profile_kbps, full, fps), first_share);
    Side::BOTH.map(|side| SideStream {
        width,
        height,
        fps,
        bitrate_kbps: kbps[side.index()],
    })
}

/// What the side left playing streams with once the other side ended: the whole screen, and the
/// whole bitrate.
pub fn survivor(full: (u32, u32), fps: u32, profile_kbps: u32) -> SideStream {
    SideStream {
        width: full.0.max(MIN_WIDTH),
        height: full.1.max(MIN_HEIGHT),
        fps,
        bitrate_kbps: total_kbps(profile_kbps, full, fps),
    }
}

/// The side whose controllers drive the one Control Center both sides share: the side that opened
/// it, until it closes, whichever side it shows meanwhile.
pub fn panel_driver(driver: Option<Side>, shown: Side, open: bool) -> Option<Side> {
    open.then(|| driver.unwrap_or(shown))
}

/// Why two PCs cannot share the screen, if they cannot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairRefusal {
    /// No PC picked for a side.
    Missing(Side),
    /// The same PC on both sides: a PC streams one game to a device at a time.
    SamePc,
}

impl PairRefusal {
    /// The words both clients show for it.
    pub const fn en(self) -> &'static str {
        match self {
            PairRefusal::Missing(_) => "Pick a PC and a game for both sides.",
            PairRefusal::SamePc => {
                "Pick two different PCs: a PC streams one game to this device at a time."
            }
        }
    }
}

/// Checks the two PCs, by their ids, before split screen starts.
pub fn check_pair<Id: PartialEq>(
    first: Option<&Id>,
    second: Option<&Id>,
) -> Result<(), PairRefusal> {
    match (first, second) {
        (None, _) => Err(PairRefusal::Missing(Side::First)),
        (_, None) => Err(PairRefusal::Missing(Side::Second)),
        (Some(a), Some(b)) if a == b => Err(PairRefusal::SamePc),
        _ => Ok(()),
    }
}

/// An input the screen selector places: a controller, by an id the client keeps for it while it
/// stays plugged in, or the keyboard and mouse together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    KeyboardMouse,
    Pad(u64),
}

/// Which side each input plays on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assignments {
    /// In the order the inputs arrived; the keyboard and mouse first.
    placed: Vec<(Input, Side)>,
}

impl Default for Assignments {
    fn default() -> Self {
        Self::new()
    }
}

impl Assignments {
    /// The keyboard and mouse on the first side, and no controller yet.
    pub fn new() -> Self {
        Self {
            placed: vec![(Input::KeyboardMouse, Side::First)],
        }
    }

    /// Places a controller that arrived, if it is new: on the side with fewer controllers, the
    /// first side on a tie, so the first two controllers start one on each side.
    pub fn add_pad(&mut self, id: u64) -> Side {
        if let Some(side) = self.side_of(Input::Pad(id)) {
            return side;
        }
        let side = if self.pads_on(Side::Second) < self.pads_on(Side::First) {
            Side::Second
        } else {
            Side::First
        };
        self.placed.push((Input::Pad(id), side));
        side
    }

    /// Forgets a controller that left.
    pub fn remove_pad(&mut self, id: u64) {
        self.placed.retain(|(input, _)| *input != Input::Pad(id));
    }

    /// Keeps only the controllers in `present`, and places those it did not know.
    pub fn follow_pads(&mut self, present: &[u64]) {
        self.placed.retain(|(input, _)| match input {
            Input::Pad(id) => present.contains(id),
            Input::KeyboardMouse => true,
        });
        for id in present {
            self.add_pad(*id);
        }
    }

    pub fn side_of(&self, input: Input) -> Option<Side> {
        self.placed
            .iter()
            .find(|(i, _)| *i == input)
            .map(|(_, side)| *side)
    }

    /// The side of a controller, placing it first if it is new.
    pub fn side_of_pad(&mut self, id: u64) -> Side {
        self.add_pad(id)
    }

    /// The keyboard and mouse's side.
    pub fn keyboard_mouse(&self) -> Side {
        self.side_of(Input::KeyboardMouse).unwrap_or(Side::First)
    }

    /// Moves an input to a side. Returns whether it moved.
    pub fn place(&mut self, input: Input, side: Side) -> bool {
        match self.placed.iter_mut().find(|(i, _)| *i == input) {
            Some((_, current)) if *current == side => false,
            Some((_, current)) => {
                *current = side;
                true
            }
            None => {
                self.placed.push((input, side));
                true
            }
        }
    }

    /// Every input with its side, keyboard and mouse first, then controllers as they came.
    pub fn all(&self) -> &[(Input, Side)] {
        &self.placed
    }

    /// The controllers a side plays with.
    pub fn pads(&self, side: Side) -> impl Iterator<Item = u64> + '_ {
        self.placed
            .iter()
            .filter_map(move |(input, s)| match input {
                Input::Pad(id) if *s == side => Some(*id),
                _ => None,
            })
    }

    pub fn pads_on(&self, side: Side) -> usize {
        self.pads(side).count()
    }

    /// A side that has nothing to play with: no controller and not the keyboard and mouse. The
    /// selector says so before the streams start, and the start goes on if the player wants.
    pub fn empty_side(&self) -> Option<Side> {
        Side::BOTH
            .into_iter()
            .find(|side| !self.placed.iter().any(|(_, s)| s == side))
    }

    /// After one side ended: every input plays on the side left.
    pub fn all_to(&mut self, side: Side) {
        for (_, s) in &mut self.placed {
            *s = side;
        }
    }
}

/// What the screen selector does with a press from an input. Each input moves itself: a
/// controller's left or right (up or down when the screen is cut across) moves that controller,
/// the keyboard's arrow keys move the keyboard and mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectorPress {
    /// Toward the first side.
    TowardFirst,
    /// Toward the second side.
    TowardSecond,
    /// Start both streams (or, during a stream, close the selector).
    Confirm,
    /// Back out of the selector.
    Back,
}

/// Applies a press on the selector: returns whether the input moved.
pub fn selector_press(assignments: &mut Assignments, input: Input, press: SelectorPress) -> bool {
    match press {
        SelectorPress::TowardFirst => assignments.place(input, Side::First),
        SelectorPress::TowardSecond => assignments.place(input, Side::Second),
        SelectorPress::Confirm | SelectorPress::Back => false,
    }
}

/// Reads a direction on the selector for this layout: `dx` and `dy` are -1, 0 or 1 from a d-pad,
/// stick or arrow key. Side by side, only left and right move; top and bottom, only up and down.
pub fn direction_press(layout: Layout, dx: i32, dy: i32) -> Option<SelectorPress> {
    let along = match layout {
        Layout::SideBySide => dx,
        Layout::TopBottom => dy,
    };
    match along.signum() {
        -1 => Some(SelectorPress::TowardFirst),
        1 => Some(SelectorPress::TowardSecond),
        _ => None,
    }
}

/// From this many games on, the setup's list of a PC's games has a search: one game alone needs none.
pub const SEARCH_FROM: usize = 2;

/// The places in `titles` of the games a search in the setup's list leaves, in the list's order: those with
/// every word of `query` in their title, inside a word too, whatever its case, accents and punctuation;
/// letters with full stops between them are one word too ("S.T.A.L.K.E.R. 2"). A search without words
/// leaves them all.
pub fn find_games<S: AsRef<str>>(titles: &[S], query: &str) -> Vec<usize> {
    let query = comparable(query);
    // The open list asks for each picture that is drawn: without words there is nothing to compare.
    if query.split_whitespace().next().is_none() {
        return (0..titles.len()).collect();
    }
    titles
        .iter()
        .enumerate()
        .filter(|(_, title)| {
            let title = comparable(title.as_ref());
            let spelled = spelled_out(&title);
            query
                .split_whitespace()
                .all(|word| title.contains(word) || spelled.contains(word))
        })
        .map(|(at, _)| at)
        .collect()
}

/// `title`, as [`comparable`] gives it, with the single letters that follow each other joined to a word.
fn spelled_out(title: &str) -> String {
    let letter = |word: &str| {
        let mut chars = word.chars();
        chars.next().is_some_and(char::is_alphabetic) && chars.next().is_none()
    };
    let mut joined = String::with_capacity(title.len());
    let mut before = false;
    for word in title.split(' ') {
        let single = letter(word);
        if !joined.is_empty() && !(before && single) {
            joined.push(' ');
        }
        joined.push_str(word);
        before = single;
    }
    joined
}

/// The rules above for the Android app, which reaches them through JNI
/// (`protocol/android/src/split_screen.rs`): one JSON request in, one JSON answer out.
pub mod json {
    use super::{
        Assignments, Input, Layout, PairRefusal, SEARCH_FROM, SelectorPress, Side, check_pair,
        direction_press, find_games, panel_driver, side_kbps, side_rects, side_size, survivor,
        total_kbps,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum Request {
        /// Where each side draws in a window.
        Rects { window: (i32, i32), layout: String },
        /// What one side streams with, at its own PC profile's frame rate.
        Side {
            full: (u32, u32),
            layout: String,
            fps: u32,
            #[serde(default)]
            kbps: u32,
            share: u8,
            side: usize,
        },
        /// What the side left alone streams with once it has the whole screen.
        Survivor {
            full: (u32, u32),
            fps: u32,
            #[serde(default)]
            kbps: u32,
        },
        /// Whether two PCs may share the screen.
        Pair {
            first: Option<String>,
            second: Option<String>,
        },
        /// Which games a search leaves in a PC's list, and whether that list has a search at all.
        FindGames { titles: Vec<String>, query: String },
        /// The selector move a stick or D-pad push makes, if any.
        Direction { layout: String, dx: i32, dy: i32 },
        /// Who plays where after pads come or go, or after an input moved.
        Assign {
            #[serde(default)]
            placed: Vec<(String, usize)>,
            #[serde(default)]
            present: Option<Vec<u64>>,
            #[serde(default)]
            place: Option<(String, usize)>,
        },
        /// Whose controllers drive the one Control Center, now that it shows a side or closed.
        Panel {
            #[serde(default)]
            driver: Option<usize>,
            shown: usize,
            open: bool,
        },
    }

    fn input_key(input: Input) -> String {
        match input {
            Input::KeyboardMouse => "keyboard_mouse".into(),
            Input::Pad(id) => format!("pad:{id}"),
        }
    }

    fn input_of(key: &str) -> Option<Input> {
        match key {
            "keyboard_mouse" => Some(Input::KeyboardMouse),
            _ => key.strip_prefix("pad:")?.parse().ok().map(Input::Pad),
        }
    }

    fn assignments(placed: &[(String, usize)]) -> Assignments {
        let mut assignments = Assignments::new();
        for (key, side) in placed {
            if let Some(input) = input_of(key) {
                assignments.place(input, Side::from_index(*side));
            }
        }
        assignments
    }

    fn answer(request: Request) -> Value {
        match request {
            Request::Rects { window, layout } => {
                let rects = side_rects(window, Layout::from_key(&layout));
                json!({ "rects": rects.map(|r| [r.x, r.y, r.w, r.h]) })
            }
            Request::Side {
                full,
                layout,
                fps,
                kbps,
                share,
                side,
            } => {
                let (width, height) = side_size(full, Layout::from_key(&layout));
                let bitrate = side_kbps(total_kbps(kbps, full, fps), share)[side.min(1)];
                json!({ "width": width, "height": height, "bitrate_kbps": bitrate })
            }
            Request::FindGames { titles, query } => json!({
                "offered": titles.len() >= SEARCH_FROM,
                "found": find_games(&titles, &query),
            }),
            Request::Survivor { full, fps, kbps } => {
                let alone = survivor(full, fps, kbps);
                json!({ "width": alone.width, "height": alone.height, "bitrate_kbps": alone.bitrate_kbps })
            }
            Request::Pair { first, second } => match check_pair(first.as_ref(), second.as_ref()) {
                Ok(()) => json!({ "refusal": null }),
                Err(refusal) => json!({
                    "refusal": match refusal {
                        PairRefusal::Missing(Side::First) => "missing_first",
                        PairRefusal::Missing(Side::Second) => "missing_second",
                        PairRefusal::SamePc => "same_pc",
                    },
                    "text": refusal.en(),
                }),
            },
            Request::Panel {
                driver,
                shown,
                open,
            } => {
                let driver =
                    panel_driver(driver.map(Side::from_index), Side::from_index(shown), open);
                json!({ "driver": driver.map(Side::index) })
            }
            Request::Direction { layout, dx, dy } => {
                let press =
                    direction_press(Layout::from_key(&layout), dx, dy).map(|press| match press {
                        SelectorPress::TowardFirst => 0,
                        _ => 1,
                    });
                json!({ "side": press })
            }
            Request::Assign {
                placed,
                present,
                place,
            } => {
                let mut assignments = assignments(&placed);
                if let Some(present) = present {
                    assignments.follow_pads(&present);
                }
                if let Some((key, side)) = place
                    && let Some(input) = input_of(&key)
                {
                    assignments.place(input, Side::from_index(side));
                }
                let placed: Vec<(String, usize)> = assignments
                    .all()
                    .iter()
                    .map(|(input, side)| (input_key(*input), side.index()))
                    .collect();
                json!({ "placed": placed, "empty_side": assignments.empty_side().map(Side::index) })
            }
        }
    }

    /// A request that can't be read answers `{"error":"invalid","detail":…}`.
    pub fn call(request: &str) -> String {
        match serde_json::from_str::<Request>(request) {
            Ok(request) => answer(request).to_string(),
            Err(e) => json!({ "error": "invalid", "detail": e.to_string() }).to_string(),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::call;
        use serde_json::Value;

        fn ask(request: &str) -> Value {
            serde_json::from_str(&call(request)).unwrap()
        }

        #[test]
        fn android_reads_the_same_halves_and_bitrates_as_desktop() {
            let rects = ask(r#"{"op":"rects","window":[1920,1080],"layout":"side_by_side"}"#);
            assert_eq!(rects["rects"][0], serde_json::json!([0, 0, 958, 1080]));
            assert_eq!(rects["rects"][1], serde_json::json!([962, 0, 958, 1080]));
            let side = ask(
                r#"{"op":"side","full":[1920,1080],"layout":"top_bottom","fps":60,"kbps":40000,"share":60,"side":1}"#,
            );
            assert_eq!(side["width"], 1920);
            assert_eq!(side["height"], 538);
            assert_eq!(side["bitrate_kbps"], 16000);
            let alone = ask(r#"{"op":"survivor","full":[1920,1080],"fps":60,"kbps":40000}"#);
            assert_eq!(alone["bitrate_kbps"], 40000);
        }

        #[test]
        fn pairs_directions_and_assignments_follow_the_shared_rules() {
            assert_eq!(
                ask(r#"{"op":"pair","first":"a","second":"a"}"#)["refusal"],
                "same_pc"
            );
            assert_eq!(
                ask(r#"{"op":"pair","first":"a","second":null}"#)["refusal"],
                "missing_second"
            );
            assert!(ask(r#"{"op":"pair","first":"a","second":"b"}"#)["refusal"].is_null());
            assert_eq!(
                ask(r#"{"op":"direction","layout":"top_bottom","dx":5,"dy":-1}"#)["side"],
                0
            );
            assert!(
                ask(r#"{"op":"direction","layout":"side_by_side","dx":0,"dy":1}"#)["side"]
                    .is_null()
            );
            // Two new pads go one to each side, the first to the first side; then the keyboard moves to the second.
            let placed = ask(r#"{"op":"assign","present":[7,9],"place":["keyboard_mouse",1]}"#);
            assert_eq!(
                placed["placed"],
                serde_json::json!([["keyboard_mouse", 1], ["pad:7", 0], ["pad:9", 1]])
            );
            assert!(placed["empty_side"].is_null());
            assert_eq!(ask(r#"{"op":"what"}"#)["error"], "invalid");
        }

        #[test]
        fn the_control_center_keeps_its_driver_across_the_sides() {
            assert_eq!(ask(r#"{"op":"panel","shown":1,"open":true}"#)["driver"], 1);
            assert_eq!(
                ask(r#"{"op":"panel","driver":0,"shown":1,"open":true}"#)["driver"],
                0
            );
            assert!(ask(r#"{"op":"panel","driver":0,"shown":1,"open":false}"#)["driver"].is_null());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_side_that_opened_the_control_center_drives_it_until_it_closes() {
        assert_eq!(panel_driver(None, Side::First, false), None);
        let driver = panel_driver(None, Side::First, true);
        assert_eq!(driver, Some(Side::First));
        // It shows the other side now; who drives it stays.
        assert_eq!(panel_driver(driver, Side::Second, true), Some(Side::First));
        assert_eq!(panel_driver(driver, Side::Second, false), None);
    }

    #[test]
    fn halves_follow_the_cut_and_stay_even() {
        // Half, less the divider: 8 px at 2160 lines, 4 px at 1080.
        assert_eq!(side_size((3840, 2160), Layout::SideBySide), (1916, 2160));
        assert_eq!(side_size((3840, 2160), Layout::TopBottom), (3840, 1076));
        assert_eq!(side_size((1920, 1080), Layout::TopBottom), (1920, 538));
        assert_eq!(side_size((2880, 1920), Layout::SideBySide), (1436, 1920));
        // An odd half rounds down to even.
        assert_eq!(side_size((1366, 768), Layout::SideBySide), (682, 768));
        // Never under the smallest stream.
        assert_eq!(side_size((400, 300), Layout::TopBottom), (400, 240));
    }

    #[test]
    fn rectangles_split_the_window_with_an_even_divider() {
        let [a, b] = side_rects((3840, 2160), Layout::SideBySide);
        assert_eq!(divider_px((3840, 2160)), 8);
        assert_eq!(
            a,
            Rect {
                x: 0,
                y: 0,
                w: 1916,
                h: 2160
            }
        );
        assert_eq!(
            b,
            Rect {
                x: 1924,
                y: 0,
                w: 1916,
                h: 2160
            }
        );
        let [a, b] = side_rects((1280, 800), Layout::TopBottom);
        assert_eq!(divider_px((1280, 800)), 2);
        assert_eq!(
            a,
            Rect {
                x: 0,
                y: 0,
                w: 1280,
                h: 398
            }
        );
        assert_eq!(
            b,
            Rect {
                x: 0,
                y: 402,
                w: 1280,
                h: 398
            }
        );
        // Both halves are always the same size.
        for w in 300..340 {
            let [a, b] = side_rects((w, 200), Layout::SideBySide);
            assert_eq!(a.w, b.w);
            assert!(a.x + a.w <= b.x);
        }
    }

    #[test]
    fn a_window_the_size_of_the_screen_shows_each_stream_one_to_one() {
        for full in [
            (3840, 2160),
            (2560, 1440),
            (1920, 1080),
            (2880, 1920),
            (1280, 800),
            (1366, 768),
        ] {
            for layout in [Layout::SideBySide, Layout::TopBottom] {
                let (w, h) = side_size(full, layout);
                let rects = side_rects((full.0 as i32, full.1 as i32), layout);
                for r in rects {
                    assert_eq!((r.w as u32, r.h as u32), (w, h), "{full:?} {layout:?}");
                }
            }
        }
    }

    #[test]
    fn a_point_belongs_to_the_nearer_side() {
        let window = (1920, 1080);
        assert_eq!(
            side_at(window, Layout::SideBySide, 10.0, 500.0),
            Side::First
        );
        assert_eq!(
            side_at(window, Layout::SideBySide, 959.0, 500.0),
            Side::First
        );
        assert_eq!(
            side_at(window, Layout::SideBySide, 960.0, 500.0),
            Side::Second
        );
        assert_eq!(
            side_at(window, Layout::TopBottom, 1900.0, 100.0),
            Side::First
        );
        assert_eq!(
            side_at(window, Layout::TopBottom, 10.0, 1000.0),
            Side::Second
        );
        assert!(side_rects(window, Layout::SideBySide)[1].contains(1919.0, 1079.0));
    }

    #[test]
    fn the_bitrate_is_shared_and_adds_up() {
        assert_eq!(side_kbps(1_500_000, 50), [750_000, 750_000]);
        assert_eq!(side_kbps(1_500_000, 60), [900_000, 600_000]);
        assert_eq!(side_kbps(100_001, 50), [50_001, 50_000]);
        // The share stays on the slider's steps and range.
        assert_eq!(normalize_share(0), 10);
        assert_eq!(normalize_share(97), 90);
        assert_eq!(normalize_share(62), 60);
        assert_eq!(normalize_share(63), 65);
        assert_eq!(side_kbps(1000, 3), [100, 900]);
        for share in 0..=100 {
            let [a, b] = side_kbps(77_777, share);
            assert_eq!(a + b, 77_777);
        }
    }

    #[test]
    fn an_automatic_bitrate_is_the_whole_screens_default() {
        let full = (1920, 1080);
        assert_eq!(
            total_kbps(0, full, 60),
            bitrate::default_kbps(1920, 1080, 60)
        );
        let [a, b] = plan(full, 60, 0, Layout::SideBySide, 50);
        assert_eq!(
            a.bitrate_kbps + b.bitrate_kbps,
            bitrate::default_kbps(1920, 1080, 60)
        );
    }

    #[test]
    fn the_plan_halves_the_screen_and_keeps_the_rate() {
        let [a, b] = plan((3840, 2160), 120, 1_500_000, Layout::SideBySide, 50);
        assert_eq!(
            a,
            SideStream {
                width: 1916,
                height: 2160,
                fps: 120,
                bitrate_kbps: 750_000
            }
        );
        assert_eq!(b, a);
        let s = survivor((3840, 2160), 120, 1_500_000);
        assert_eq!(
            s,
            SideStream {
                width: 3840,
                height: 2160,
                fps: 120,
                bitrate_kbps: 1_500_000
            }
        );
    }

    #[test]
    fn two_different_pcs_are_needed() {
        assert_eq!(check_pair(Some(&1u64), Some(&2u64)), Ok(()));
        assert_eq!(
            check_pair(Some(&1u64), Some(&1u64)),
            Err(PairRefusal::SamePc)
        );
        assert_eq!(
            check_pair::<u64>(None, Some(&1)),
            Err(PairRefusal::Missing(Side::First))
        );
        assert_eq!(
            check_pair::<u64>(Some(&1), None),
            Err(PairRefusal::Missing(Side::Second))
        );
    }

    #[test]
    fn controllers_start_one_on_each_side() {
        let mut a = Assignments::new();
        assert_eq!(a.keyboard_mouse(), Side::First);
        assert_eq!(a.add_pad(10), Side::First);
        assert_eq!(a.add_pad(11), Side::Second);
        assert_eq!(a.add_pad(12), Side::First);
        assert_eq!(a.add_pad(13), Side::Second);
        // A known controller keeps its side.
        assert_eq!(a.add_pad(10), Side::First);
        assert_eq!(a.pads(Side::First).collect::<Vec<_>>(), vec![10, 12]);
        assert_eq!(a.empty_side(), None);
    }

    #[test]
    fn inputs_move_themselves_on_the_selector() {
        let mut a = Assignments::new();
        a.follow_pads(&[1, 2]);
        assert_eq!(a.side_of(Input::Pad(2)), Some(Side::Second));
        let press = direction_press(Layout::SideBySide, -1, 0).unwrap();
        assert!(selector_press(&mut a, Input::Pad(2), press));
        assert_eq!(a.side_of(Input::Pad(2)), Some(Side::First));
        // Moving past the edge does nothing.
        assert!(!selector_press(&mut a, Input::Pad(2), press));
        assert_eq!(a.empty_side(), Some(Side::Second));
        assert!(selector_press(
            &mut a,
            Input::KeyboardMouse,
            SelectorPress::TowardSecond
        ));
        assert_eq!(a.keyboard_mouse(), Side::Second);
        assert_eq!(a.empty_side(), None);
        // Up and down move only when the screen is cut across.
        assert_eq!(direction_press(Layout::SideBySide, 0, 1), None);
        assert_eq!(
            direction_press(Layout::TopBottom, 0, 1),
            Some(SelectorPress::TowardSecond)
        );
        assert_eq!(direction_press(Layout::TopBottom, 1, 0), None);
    }

    #[test]
    fn unplugged_controllers_leave_and_new_ones_are_placed() {
        let mut a = Assignments::new();
        a.follow_pads(&[1, 2, 3]);
        a.follow_pads(&[2, 3, 4]);
        assert_eq!(a.side_of(Input::Pad(1)), None);
        assert_eq!(a.side_of(Input::Pad(2)), Some(Side::Second));
        assert_eq!(a.side_of(Input::Pad(3)), Some(Side::First));
        // One on each side: the newcomer takes the first side on the tie.
        assert_eq!(a.side_of(Input::Pad(4)), Some(Side::First));
        a.all_to(Side::First);
        assert_eq!(a.pads_on(Side::Second), 0);
        assert_eq!(a.keyboard_mouse(), Side::First);
    }

    #[test]
    fn a_search_leaves_the_games_with_every_word_in_their_order() {
        let titles = [
            "The Witcher 3: Wild Hunt",
            "Hades",
            "Café Showdown",
            "Baldur's Gate 3",
            "Super Hades",
        ];
        let found = |query: &str| find_games(&titles, query);
        assert_eq!(found("hades"), [1, 4], "the list's own order");
        assert_eq!(found("wild WITCH"), [0], "any order, any case");
        assert_eq!(found("ades"), [1, 4], "inside a word");
        assert_eq!(found("cafe"), [2]);
        assert_eq!(found("baldurs"), [3]);
        assert_eq!(found("witcher: wild"), [0]);
        assert_eq!(found("hades witcher"), [0_usize; 0]);
        for nothing in ["", "  ", "!"] {
            assert_eq!(found(nothing), [0, 1, 2, 3, 4], "{nothing:?}");
        }
        assert_eq!(find_games(&["ハデス"], "デス"), [0]);
        // Letters with full stops between them, written with or without them.
        let spelled = [
            "S.T.A.L.K.E.R. 2: Heart of Chornobyl",
            "F.E.A.R.",
            "Fear & Hunger",
        ];
        assert_eq!(find_games(&spelled, "stalker 2"), [0]);
        assert_eq!(find_games(&spelled, "s.t.a.l.k"), [0]);
        assert_eq!(find_games(&spelled, "fear"), [1, 2]);
    }

    #[test]
    fn the_app_asks_which_games_a_search_leaves() {
        let ask = |titles: &[&str], query: &str| -> serde_json::Value {
            let request = serde_json::json!({"op": "find_games", "titles": titles, "query": query});
            serde_json::from_str(&json::call(&request.to_string())).unwrap()
        };
        let answer = ask(&["Racing", "Puzzle"], "puz");
        assert_eq!(answer, serde_json::json!({"offered": true, "found": [1]}));
        assert_eq!(ask(&["Racing"], "")["offered"], false, "one game alone");
    }

    #[test]
    fn layout_keys_round_trip() {
        for layout in [Layout::SideBySide, Layout::TopBottom] {
            assert_eq!(Layout::from_key(layout.key()), layout);
            assert_eq!(layout.flipped().flipped(), layout);
        }
        assert_eq!(Layout::from_key("anything"), Layout::SideBySide);
        assert_eq!(Side::First.label(Layout::TopBottom), "Top");
        assert_eq!(Side::Second.label(Layout::SideBySide), "Right");
    }
}
