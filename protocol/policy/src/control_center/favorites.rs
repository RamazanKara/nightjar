//! Saved first page. An empty value follows the device's automatic row. Explicit rows
//! contain stable IDs only, never indices into a particular stream's offers.

use crate::stream_menu::{Place, TILES};
use serde::Serialize;

pub const MAX: usize = 7;
const DEFAULT: [&str; MAX] = [
    "keyboard",
    "screenshot",
    "overlay",
    "microphone",
    "mute_audio",
    "picture",
    "clipboard_send",
];

/// More and the entire footer are owned by the menu, outside the player's slots.
pub fn choices() -> impl Iterator<Item = &'static str> {
    TILES
        .iter()
        .filter(|t| t.place != Place::Footer)
        .map(|t| t.id)
        .chain(super::EXTRAS.iter().map(|t| t.id))
        .chain(["screenshot", "mute_audio"])
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Favorites {
    pub compact: bool,
    pub automatic: bool,
    pub pins: Vec<&'static str>,
    // Each future action follows this many visible pins. Never expose it to the UI.
    #[serde(skip)]
    unknown: Vec<(usize, String)>,
}

impl Favorites {
    pub fn parse(saved: &str) -> Self {
        let (compact, body) = match saved.split_once(':') {
            Some(("compact", body)) => (true, body),
            Some(("row", body)) => (false, body),
            _ => (false, "auto"),
        };
        let mut pins = Vec::new();
        let mut unknown = Vec::new();
        for token in body.split(',').take(64) {
            if let Some(id) = choices().find(|id| *id == token) {
                if pins.len() < MAX && !pins.contains(&id) {
                    pins.push(id);
                }
            } else if unknown.len() < 16
                && (1..=64).contains(&token.len())
                && token
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                && !matches!(token, "auto" | "more" | "close" | "add")
                && crate::stream_menu::tile(token).is_none()
                && !unknown.iter().any(|(_, id)| id == token)
            {
                unknown.push((pins.len(), token.to_owned()));
            }
        }
        let automatic = pins.is_empty() && !body.is_empty();
        if automatic {
            pins.extend(DEFAULT);
        }
        Self {
            compact,
            automatic,
            pins,
            unknown,
        }
    }

    pub fn encode(&self) -> String {
        if self.automatic && self.unknown.is_empty() && !self.compact {
            return String::new();
        }
        let layout = if self.compact { "compact" } else { "row" };
        let body = if !self.unknown.is_empty() {
            let mut ids = if self.automatic {
                Vec::new()
            } else {
                self.pins.clone()
            };
            for (at, id) in self.unknown.iter().rev() {
                ids.insert(*at, id.as_str());
            }
            ids.join(",")
        } else if self.automatic {
            "auto".to_owned()
        } else {
            self.pins.join(",")
        };
        format!("{layout}:{body}")
    }

    /// Setting a slot to an existing pin swaps them. An empty ID removes the slot.
    pub fn set(&mut self, slot: usize, id: &str) {
        if slot >= MAX || slot > self.pins.len() {
            return;
        }
        if id.is_empty() && slot < self.pins.len() {
            self.pins.remove(slot);
            for (at, _) in &mut self.unknown {
                if *at > slot {
                    *at -= 1;
                }
            }
        } else if let Some(at) = self.pins.iter().position(|pin| *pin == id) {
            if slot == self.pins.len() {
                return;
            }
            self.pins.swap(at, slot);
        } else if let Some(id) = choices().find(|pin| *pin == id) {
            if slot == self.pins.len() {
                self.pins.push(id);
            } else {
                self.pins[slot] = id;
            }
        } else {
            return;
        }
        self.automatic = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_actions_and_exits_never_displace_known_pins() {
        let row = Favorites::parse(
            "compact:new,disconnect,more,overlay,overlay,quit_game,onscreen_controls,privacy_curtain",
        );
        assert_eq!(
            row.encode(),
            "compact:new,overlay,onscreen_controls,privacy_curtain"
        );
        assert_eq!(Favorites::parse("row:future").encode(), "row:future");
        assert!(Favorites::parse("row:future").automatic);
        assert_eq!(Favorites::parse("row:").encode(), "row:");
        assert_eq!(Favorites::parse("compact:auto").encode(), "compact:auto");
    }
    #[test]
    fn future_pins_survive_edits_without_using_slots() {
        let mut row = Favorites::parse("row:new,keyboard,later,overlay,last");
        row.set(0, "overlay");
        row.compact = true;
        assert_eq!(row.encode(), "compact:new,overlay,later,keyboard,last");
        row.set(0, "");
        assert_eq!(row.encode(), "compact:new,later,keyboard,last");
        let saved = format!(
            "row:{},{}{}",
            "x".repeat(65),
            (0..20).map(|i| format!("v{i},")).collect::<String>(),
            DEFAULT.join(",")
        );
        let row = Favorites::parse(&saved);
        assert_eq!(row.pins, DEFAULT);
        assert_eq!(row.unknown.len(), 16);
        assert_eq!(row.unknown[0].1, "v0");
        assert_eq!(Favorites::parse(&row.encode()), row);
    }

    #[test]
    fn edit_swaps_replaces_removes_and_appends_up_to_the_limit() {
        let mut row = Favorites::parse("");
        row.set(0, "overlay");
        assert_eq!(row.pins[2], "keyboard");
        row.set(1, "save_clip");
        row.set(MAX, "record");
        assert_eq!(row.pins.len(), MAX);
        row.set(0, "");
        row.set(MAX - 1, "record");
        assert_eq!(row.pins[0], "save_clip");
        assert_eq!(row.pins[MAX - 1], "record");
        assert_eq!(Favorites::parse(&row.encode()), row);
    }
}
