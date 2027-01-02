//! Pure controller snapshot and button-label style types shared between `nightjar-desktop-media`
//! and `nightjar-desktop-ui` without pulling `egui` or `sdl3-sys`.

use std::collections::BTreeMap;
use std::sync::Arc;

use nightjar_policy::controller::player_order;

use crate::gamepad_types::{Mapping, PadSettings, Report};

/// Controller glyph family reported by SDL (`SDL_GetGamepadType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PadBrand {
    #[default]
    Xbox,
    PlayStation,
    Nintendo,
}

impl PadBrand {
    /// The colour the light goes back to once no game sets it. SDL never takes one back, not even as
    /// it closes the controller. `player` is SDL's number for it, from 0, or below 0 for none.
    pub fn resting_light(self, player: i32) -> [u8; 3] {
        // What SDL gives a PlayStation controller as it opens it (SetLedsForPlayerIndex in
        // SDL_hidapi_ps5.c, zlib license, Copyright (C) 1997-2026 Sam Lantinga): the console's
        // colours for players 1 to 4, then orange, teal and white.
        const PLAYERS: [[u8; 3]; 7] = [
            [0x00, 0x00, 0x40],
            [0x40, 0x00, 0x00],
            [0x00, 0x40, 0x00],
            [0x20, 0x00, 0x20],
            [0x20, 0x10, 0x00],
            [0x00, 0x10, 0x10],
            [0x10, 0x10, 0x10],
        ];
        match self {
            Self::PlayStation => PLAYERS[player.max(0) as usize % PLAYERS.len()],
            // The light of the HOME button, which is off, and of the Xbox button, which is white.
            Self::Nintendo => [0; 3],
            Self::Xbox => [0xFF; 3],
        }
    }

    /// `(left_click, right_click, start_label)` in the controller's own button names for
    /// controller-mouse toasts without depending on `egui`/`nightjar-desktop-ui`.
    pub fn mouse_toast_labels(
        brands: impl IntoIterator<Item = Self>,
        swapped: bool,
    ) -> (&'static str, &'static str, &'static str) {
        let style = brands
            .into_iter()
            .find_map(|b| match b {
                Self::PlayStation => Some(Self::PlayStation),
                Self::Nintendo => Some(Self::Nintendo),
                Self::Xbox => None,
            })
            .unwrap_or(Self::Xbox);
        match (style, swapped) {
            (Self::PlayStation, false) => ("×", "○", "Options"),
            (Self::PlayStation, true) => ("○", "×", "Options"),
            (Self::Nintendo, false) => ("B", "A", "+"),
            (Self::Nintendo, true) => ("A", "B", "+"),
            (Self::Xbox, false) => ("A", "B", "Start"),
            (Self::Xbox, true) => ("B", "A", "Start"),
        }
    }
}

pub type RawPadReader = Arc<dyn Fn() -> (u32, [i16; 6]) + Send + Sync>;

/// One connected controller as the launcher UI sees it.
#[derive(Clone)]
pub struct PadEntry {
    /// Which controller it is, whatever its number: the same while it is connected.
    pub id: u32,
    pub index: u8,
    pub key: String,
    pub name: String,
    pub brand: PadBrand,
    /// Raw live `(buttons, axes)` reader for the Controllers → Controller test preview.
    pub read_raw: Option<RawPadReader>,
}

impl PadsView {
    /// The list of players before a stream ([`player_rows`]).
    pub fn player_rows(&self) -> Vec<PlayerRow> {
        player_rows((self.pads.iter()).map(|pad| (pad.id, pad.index, pad.name.clone())))
    }
}

impl std::fmt::Debug for PadEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PadEntry")
            .field("index", &self.index)
            .field("key", &self.key)
            .field("name", &self.name)
            .field("brand", &self.brand)
            .finish()
    }
}

/// A controller in a list: its name with the player games know it as, "Player 1: Xbox Controller",
/// or the name alone while none is sent (`player` None). `player` counts from 0.
pub fn player_line(player: Option<u8>, name: &str) -> String {
    let name = player_order::short_name(name);
    player.map_or_else(
        || name.to_owned(),
        |n| crate::strings::trf("Player {}: {}", &[&(n + 1), &name]),
    )
}

/// A controller in the list of players, where a press changes its number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerRow {
    /// [`PadEntry::id`].
    pub id: u32,
    /// From 0.
    pub player: u8,
    pub name: String,
    /// The number a press gives it ([`player_order::change`]); None for Player 1.
    pub to: Option<u8>,
}

impl PlayerRow {
    /// "Player 2: Xbox Controller".
    pub fn title(&self) -> String {
        player_line(Some(self.player), &self.name)
    }

    /// What a press does: "Make Player 1". None for Player 1, whose line only says who it is.
    pub fn action(&self) -> Option<String> {
        self.to
            .map(|to| crate::strings::trf("Make Player {}", &[&(to + 1)]))
    }
}

/// The list of `controllers` (id, number from 0, name), Player 1 on top. Empty with fewer than two:
/// then there is nobody to change with.
pub fn player_rows(controllers: impl IntoIterator<Item = (u32, u8, String)>) -> Vec<PlayerRow> {
    let mut all: Vec<_> = controllers.into_iter().collect();
    all.sort_by_key(|&(_, player, _)| player);
    let taken = all.iter().fold(0u16, |mask, &(_, player, _)| {
        mask | 1u16.checked_shl(player.into()).unwrap_or(0)
    });
    if all.len() < 2 || taken.count_ones() as usize != all.len() {
        return Vec::new();
    }
    all.into_iter()
        .map(|(id, player, name)| PlayerRow {
            id,
            player,
            name,
            to: player_order::change(player, 0),
        })
        .collect()
}

impl PadEntry {
    pub fn preview(&self, mapping: &Mapping, settings: impl Into<PadSettings>) -> Report {
        let (buttons, axes) = self.read_raw.as_ref().map_or((0, [0; 6]), |read| read());
        mapping.apply(buttons, axes, settings.into())
    }
}

/// Pure snapshot of connected controllers and saved mappings passed inside `ui::View`.
#[derive(Clone, Debug, Default)]
pub struct PadsView {
    pub pads: Vec<PadEntry>,
    /// During play, the exact list the stream menu allows, including an empty one.
    pub stream_players: Option<Vec<PlayerRow>>,
    pub mappings: BTreeMap<String, Mapping>,
    pub swap_face_buttons: bool,
    /// Human-readable feedback route per controller (`PadEntry::id`), shown in Controller test
    /// when a platform overrides or falls back from SDL's standard path (for example DualSense
    /// adaptive triggers, waveform haptics and speaker on LG webOS).
    pub feedback_routes: BTreeMap<u32, String>,
}

#[cfg(test)]
mod tests {
    use super::{PadBrand, player_rows};

    #[test]
    fn a_line_says_what_a_press_does() {
        let list = |players: &[u8]| -> Vec<(String, Option<String>)> {
            player_rows(
                (1..)
                    .zip(players)
                    .map(|(id, &n)| (id, n, format!("Pad {id}"))),
            )
            .iter()
            .map(|row| (row.title(), row.action()))
            .collect()
        };
        let line = |title: &str, press: bool| {
            let action = press.then(|| "Make Player 1".to_owned());
            (title.to_owned(), action)
        };
        assert_eq!(
            list(&[2, 0, 1]),
            [
                line("Player 1: Pad 2", false),
                line("Player 2: Pad 3", true),
                line("Player 3: Pad 1", true),
            ]
        );
        assert_eq!(
            list(&[1, 2]),
            [line("Player 2: Pad 1", true), line("Player 3: Pad 2", true),],
            "Player 1 left"
        );
        assert!(list(&[0]).is_empty(), "nobody to change with");
        assert!(list(&[]).is_empty());
    }

    #[test]
    fn a_light_goes_back_to_what_the_controller_shows_by_itself() {
        let playstation = |player| PadBrand::PlayStation.resting_light(player);
        assert_eq!(playstation(0), [0, 0, 0x40], "player 1 is blue");
        assert_eq!(playstation(1), [0x40, 0, 0], "player 2 is red");
        assert_eq!(playstation(-1), playstation(0), "no number yet");
        assert_eq!(playstation(7), playstation(0), "they start over");
        assert_eq!(PadBrand::Nintendo.resting_light(0), [0; 3]);
        assert_eq!(PadBrand::Xbox.resting_light(0), [255; 3]);
    }
}
