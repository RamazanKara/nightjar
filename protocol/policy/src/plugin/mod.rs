//! Offline, data-only looks shared by Nightjar's launchers. No filesystem, timers or drawing.

mod api;
mod colors;
mod parts;
mod read;
mod resolve;
mod state;

#[cfg(test)]
mod tests;

pub use api::*;
pub use parts::*;
pub use read::{Card, Chip, Palette, Plugin, Reason, read};
pub use resolve::resolve;

pub const FORMAT: u32 = 1;
pub const PARTS: u32 = 1;
pub const MAX_BYTES: usize = 16 * 1024;
pub const MAX_PALETTES: usize = 6;
pub const TRIAL_MS: u64 = 30_000;
pub const START_MS: u64 = 60_000;

/// The catalogue is local. Resolving a saved choice only opens the matching entry.
pub const BUNDLED: &[(&str, &[u8])] = &[
    (
        "showcase",
        include_bytes!("../../../../plugins/showcase/plugin.json"),
    ),
    (
        "almanac",
        include_bytes!("../../../../plugins/almanac/plugin.json"),
    ),
    (
        "high-score",
        include_bytes!("../../../../plugins/high-score/plugin.json"),
    ),
    (
        "pebble",
        include_bytes!("../../../../plugins/pebble/plugin.json"),
    ),
    (
        "ledger",
        include_bytes!("../../../../plugins/ledger/plugin.json"),
    ),
];

pub fn bundled(id: &str) -> Result<Plugin, Reason> {
    let (_, bytes) = BUNDLED
        .iter()
        .find(|(key, _)| *key == id)
        .ok_or(Reason::Missing)?;
    read(bytes).and_then(|p| {
        if p.id == id {
            Ok(p)
        } else {
            Err(Reason::Invalid)
        }
    })
}
