//! The streamed game's own Steam controller layout on this device, as Steam Remote Play has it.
//!
//! Steam uses the layout of the app in front, which is Nightjar. Its link
//! `steam://forceinputappid/<app>` names another app instead. Three things about it shape the rules
//! here:
//!
//! - It stays until Steam quits, whatever becomes of the program that asked. So it is given back at
//!   every way out ([`Layout::update`]), and [`Record`] says after Nightjar's end that it still has
//!   to be.
//! - `0` ("choose again") only counts from the next change of focus. So a layout that fits what is
//!   in front now goes before it ([`Place`]).
//! - A layout may drive a game's own actions instead of a gamepad's buttons. Only a game on this
//!   device could read those, and in a stream the controller would be dead. So the layout that Steam
//!   loaded is read ([`sends_input`]), and without a clear answer Nightjar's own comes back.
//!
//! Everything here is pure. The desktop's `steam_layout.rs` talks to Steam and reads its log.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Steam's number for its own menus.
const STEAM_MENU: u32 = 769;
/// Steam's number for the layout of the desktop.
const DESKTOP: u32 = 413_080;
/// Steam chooses by itself again.
const CHOOSE_AGAIN: u32 = 0;

/// A change of focus or game counts after this long. Following a link may itself take the focus from
/// the stream for a moment, and two games may change places within a second.
pub const SETTLE: Duration = Duration::from_millis(300);
/// Steam says within this time which layout it loaded, or it counts as unknown.
pub const ANSWER: Duration = Duration::from_millis(1500);

/// What the controller is for right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// The stream, in front and without a page of Nightjar's over it.
    Stream,
    /// Nightjar's own pages and menus.
    #[default]
    Nightjar,
    /// Steam's menu or sidebar, in Game Mode.
    SteamMenu,
    /// Another window on a desktop.
    Desktop,
}

/// The state of the stream and the setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// The setting is on.
    pub on: bool,
    pub place: Place,
    /// The streamed game's number in Steam's store.
    pub game: Option<u32>,
    /// One of the controllers here is Steam's virtual one. Without it Steam Input is off for
    /// Nightjar, which then reads the controller itself: a layout would only double every press.
    pub steam_pad: bool,
}

/// What came of a layout, for the player and the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Its game reads actions, not buttons: Nightjar's layout stays.
    NoButtons(u32),
    /// Another window or program controls the layout, or Steam is out of reach.
    Unavailable(u32),
    /// Steam did not say which layout it loaded: Nightjar's stays until the game's end.
    Unknown(u32),
}

/// Whose layout Steam uses because of Nightjar.
#[derive(Debug, Default)]
pub struct Layout {
    /// Nightjar's own number in Steam, as [`own_app`] finds it.
    own: Option<u32>,
    now: Now,
    /// The game that is wanted, and since when.
    wanted: Option<u32>,
    since: Option<Instant>,
    held: Option<Held>,
    /// Games whose layout is of no use here, or that Steam said nothing about.
    refused: Vec<u32>,
    /// Another program named an app: Steam is left alone until the game's end.
    foreign: bool,
    /// Every game named so far. Steam's log may still speak of the one before.
    named: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    app: u32,
    /// When Steam has to have said which layout it loaded. None once it did.
    answer_by: Option<Instant>,
}

impl Layout {
    pub fn new(own: Option<u32>) -> Self {
        Self {
            own,
            ..Self::default()
        }
    }

    /// The app Steam was told to use, for the [`Record`].
    pub fn held(&self) -> Option<u32> {
        self.held.map(|held| held.app)
    }

    /// The game's layout is of no use here ([`Record::refuses`]), or can't be asked for.
    pub fn refuse(&mut self, app: u32) {
        if !self.refuses(app) {
            self.refused.push(app);
        }
    }

    pub fn refuses(&self, app: u32) -> bool {
        self.refused.contains(&app)
    }

    /// Whether something is due by the clock alone, without news from the stream.
    pub fn waits(&self) -> bool {
        self.wanted != self.held() || self.held.is_some_and(|held| held.answer_by.is_some())
    }

    /// The numbers to name to Steam now, in this order.
    pub fn update(&mut self, now: Now, at: Instant) -> Vec<u32> {
        self.now = now;
        if now.game.is_none() {
            // The game or the stream is over: what this one found out is asked again.
            self.refused.clear();
            self.foreign = false;
        }
        let wanted = now.game.filter(|app| {
            now.on && now.place == Place::Stream && !self.foreign && !self.refuses(*app)
        });
        // A controller may come and go while the layout is held. Only its start needs one.
        let wanted = wanted.filter(|_| self.held.is_some() || now.steam_pad);
        if wanted != self.wanted || self.since.is_none() {
            self.wanted = wanted;
            self.since = Some(at);
        }
        if wanted == self.held() {
            return Vec::new();
        }
        // Steam's menu can't be used with the game's layout, and what is turned off goes at once.
        let settled = self.since.is_some_and(|since| at >= since + SETTLE);
        if !(settled || now.place == Place::SteamMenu || !now.on) {
            return Vec::new();
        }
        let Some(app) = wanted else {
            return self.give_back();
        };
        self.held = Some(Held {
            app,
            answer_by: Some(at + ANSWER),
        });
        if !self.named.contains(&app) {
            self.named.push(app);
        }
        vec![app]
    }

    /// Steam has all numbers now, which may have taken a while.
    pub fn asked(&mut self, at: Instant) {
        if let Some(by) = self.held.as_mut().and_then(|held| held.answer_by.as_mut()) {
            *by = (*by).max(at + ANSWER);
        }
    }

    fn give_back(&mut self) -> Vec<u32> {
        match self.held.take() {
            Some(_) => back_to(self.now.place, self.own),
            None => Vec::new(),
        }
    }

    /// Steam loaded a layout for `app`; `sends` is what [`sends_input`] says of its file.
    pub fn loaded(&mut self, app: u32, sends: Option<bool>) -> (Vec<u32>, Option<Outcome>) {
        let Some(held) = self.held.as_mut().filter(|held| held.app == app) else {
            return (Vec::new(), None);
        };
        match sends {
            Some(true) => {
                held.answer_by = None;
                (Vec::new(), None)
            }
            Some(false) => self.drop_game(Outcome::NoButtons(app)),
            None => self.drop_game(Outcome::Unknown(app)),
        }
    }

    /// Gives the layout back when Steam has not said in time which one it is.
    pub fn overdue(&mut self, at: Instant) -> (Vec<u32>, Option<Outcome>) {
        match self.held {
            Some(Held {
                app,
                answer_by: Some(by),
            }) if at >= by => self.drop_game(Outcome::Unknown(app)),
            _ => (Vec::new(), None),
        }
    }

    fn drop_game(&mut self, outcome: Outcome) -> (Vec<u32>, Option<Outcome>) {
        let (Outcome::NoButtons(app) | Outcome::Unknown(app) | Outcome::Unavailable(app)) = outcome;
        self.refuse(app);
        (self.give_back(), Some(outcome))
    }

    pub fn foreign(&self) -> bool {
        self.foreign
    }

    /// Steam follows the number `app` that some program named. Another one than Nightjar's means
    /// that the layout is no longer Nightjar's to give back, until Steam comes to a game that
    /// Nightjar had named a moment later.
    pub fn forced(&mut self, app: u32) {
        if self.named.contains(&app) {
            if self.foreign && self.held.is_none() {
                self.held = Some(Held {
                    app,
                    answer_by: None,
                });
            }
        } else if !fits_a_place(app, self.own) {
            self.held = None;
            self.foreign = true;
        }
    }
}

/// Whether `app` is a number that [`back_to`] names.
fn fits_a_place(app: u32, own: Option<u32>) -> bool {
    [Some(STEAM_MENU), Some(DESKTOP), own].contains(&Some(app))
}

/// The numbers that end a hold: the layout that fits what is in front now, then Steam's own choice.
pub fn back_to(place: Place, own: Option<u32>) -> Vec<u32> {
    let fits = match place {
        Place::SteamMenu => Some(STEAM_MENU),
        Place::Desktop => Some(DESKTOP),
        Place::Stream | Place::Nightjar => own,
    };
    fits.into_iter().chain([CHOOSE_AGAIN]).collect()
}

/// Nightjar's own number in the Steam that started it, by `SteamAppId` and `SteamGameId`. An entry
/// that was added by hand has its number in the upper half of the second alone.
pub fn own_app(app_id: Option<&str>, game_id: Option<&str>) -> Option<u32> {
    let number = |value: Option<&str>| value?.trim().parse::<u64>().ok().filter(|id| *id != 0);
    let from_game = |id: u64| match u32::try_from(id >> 32) {
        Ok(0) | Err(_) => u32::try_from(id).ok(),
        Ok(added) => Some(added),
    };
    number(game_id)
        .and_then(from_game)
        .or_else(|| number(app_id).and_then(|id| u32::try_from(id).ok()))
}

/// The number in Steam's store of a game in a Rubylight PC's library, by the UUID the PC makes from
/// it. For a PC that doesn't say which game runs.
pub fn library_game(uuid: &str) -> Option<u32> {
    // Older entries use the decimal form Rubylight also accepts in native::steam_app_id.
    if let Some((prefix, id)) = uuid.split_once('-')
        && prefix.eq_ignore_ascii_case("steam")
    {
        return id
            .parse()
            .ok()
            .filter(|app| rubylight_protocol::running_game::is_store_number(*app));
    }
    const STEAM: &str = "53544541-4d00-5000-8000-";
    let (start, number) = uuid.split_at_checked(STEAM.len())?;
    if !start.eq_ignore_ascii_case(STEAM) || number.len() != 12 {
        return None;
    }
    u32::from_str_radix(number, 16)
        .ok()
        .filter(|app| rubylight_protocol::running_game::is_store_number(*app))
}

/// One line of Steam's `controller_ui.txt` that matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// Steam follows a number that some program named.
    Forced(u32),
    /// Steam chose by itself.
    Chosen,
    /// The file of the layout it uses for an app.
    Loaded { app: u32, file: &'a str },
}

/// Reads one line of the log, without the time in front.
pub fn read_line(line: &str) -> Option<Line<'_>> {
    if let Some((_, app)) = line.split_once("OnFocusWindowChanged URL Forcing to window type:") {
        return match app.rsplit(',').next()?.trim().parse().ok()? {
            CHOOSE_AGAIN => Some(Line::Chosen),
            app => Some(Line::Forced(app)),
        };
    }
    if let Some((_, chosen)) = line.split_once("OnFocusWindowChanged to ") {
        // In front of a program with more rights Steam steps back. What was named stays named.
        return (!chosen.starts_with("Lizard Mode")).then_some(Line::Chosen);
    }
    let (_, loaded) = line.split_once("Loaded Config for ")?;
    let (_, app) = loaded.split_once(" for App ID ")?;
    let (app, controller) = app.split_once(", Controller ")?;
    let (_, file) = controller.split_once(": ")?;
    let file = file.trim();
    // A controller that Steam Input is off for goes past every layout.
    let empty = file.replace('\\', "/").to_ascii_lowercase();
    (!empty.ends_with("controller_base/empty.vdf")).then_some(Line::Loaded {
        app: app.parse().ok()?,
        file,
    })
}

/// The number some program named last in this part of the log, unless Steam chose by itself since.
pub fn still_forced(log: &str) -> Option<u32> {
    log.lines()
        .rev()
        .find_map(|line| match read_line(line)? {
            Line::Forced(app) => Some(Some(app)),
            Line::Chosen => Some(None),
            Line::Loaded { .. } => None,
        })
        .flatten()
}

/// Whether the layout in `file`, one of Steam's text files, sends buttons, keys or the mouse, and
/// leaves nothing to the actions of a game on this device. None when it is no layout.
pub fn sends_input(file: &str) -> Option<bool> {
    // Every key and value is in quotes, so the odd parts are what is between them. A quote inside
    // a title is escaped and only shifts the parts after it, which `\"` below undoes.
    let file = file.replace("\\\"", "'");
    let mut words = file.split('"').skip(1).step_by(2).peekable();
    if words.next()? != "controller_mappings" {
        return None;
    }
    let (mut sends, mut actions) = (false, false);
    while let Some(word) = words.next() {
        if word != "binding" {
            continue;
        }
        let kind = words.next().unwrap_or_default();
        sends |= [
            "xinput_button ",
            "key_press ",
            "mouse_button ",
            "mouse_wheel ",
        ]
        .iter()
        .any(|known| kind.starts_with(known));
        actions |= kind.starts_with("game_action");
    }
    Some(sends && !actions && !has_stick_actions(&file))
}

/// Whether a stick or trackpad drives an action: those are the pairs in a `gameactions` block.
fn has_stick_actions(file: &str) -> bool {
    file.split("\"gameactions\"").skip(1).any(|rest| {
        rest.trim_start()
            .strip_prefix('{')
            .and_then(|block| block.split('}').next())
            .is_some_and(|block| block.contains('"'))
    })
}

/// What Nightjar has to remember beyond its own end, in a small file.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Record {
    /// The app that Steam was told to use and not yet told to forget.
    pub held: Option<u32>,
    /// Games whose layout has no buttons: its file, and [the state](Self::refuses) it was found in.
    pub no_buttons: BTreeMap<u32, (String, String)>,
}

impl Record {
    /// Whether the game's layout is known to be of no use. `state` says when a layout's file and
    /// the player's choices of layouts changed last, so another layout is tried again.
    pub fn refuses(&self, app: u32, state: impl FnOnce(&str) -> String) -> bool {
        self.no_buttons
            .get(&app)
            .is_some_and(|(file, known)| state(file) == *known)
    }

    /// What to name to Steam for a Nightjar that ended without giving the layout back. Nothing if
    /// another program named an app since: `forced` is [`still_forced`] of Steam's log.
    pub fn left_over(&self, forced: Option<u32>, place: Place, own: Option<u32>) -> Vec<u32> {
        let ours = |app| Some(app) == self.held || fits_a_place(app, own);
        if self.held.is_some() && forced.is_none_or(ours) {
            back_to(place, own)
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests;
