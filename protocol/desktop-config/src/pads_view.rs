//! Pure controller snapshot and button-label style types shared between `nightjar-desktop-media`
//! and `nightjar-desktop-ui` without pulling `egui` or `sdl3-sys`.

use std::collections::BTreeMap;
use std::sync::Arc;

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
    pub index: u8,
    pub key: String,
    pub name: String,
    pub brand: PadBrand,
    /// Raw live `(buttons, axes)` reader for the Controllers → Controller test preview.
    pub read_raw: Option<RawPadReader>,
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
    player.map_or_else(
        || name.to_owned(),
        |n| crate::strings::trf("Player {}: {}", &[&(n + 1), &name]),
    )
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
    pub mappings: BTreeMap<String, Mapping>,
    pub swap_face_buttons: bool,
}

#[cfg(test)]
mod tests {
    use super::PadBrand;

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
