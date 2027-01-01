//! A second view of the existing controls. The catalog, stored values, search results and
//! per-setting reset actions stay in their original sections. The page has groups of its own, whose rows come
//! from several sections: the sections are gone through once per entry of [`PASSES`].

use super::*;

pub(super) const QUICK_SETTINGS: &str = en("Quick settings");

const SMOOTHNESS: &str = en("Smoothness");
const PICTURE: &str = en("Picture");
const SOUND: &str = en("Sound");
const CONTROLS: &str = en("Controls");

/// Each pass takes rows from the full sections in draw order. Sound precedes Controls even
/// though the full Controller section comes first. The same groups and choices appear on Android.
pub(super) const PASSES: [(&str, &[&str]); 4] = [
    (SMOOTHNESS, &["simple_smoothness", "bitrate_kbps"]),
    (
        PICTURE,
        &[
            "simple_picture",
            "simple_screen",
            "simple_hdr",
            "simple_back",
        ],
    ),
    (SOUND, &["audio", "microphone"]),
    (CONTROLS, &["controllers", "touch_mode", "shortcut_panel"]),
];

/// The heading of the group a row stands in on this page; None for a row that is not on it.
pub(super) fn group(key: &str) -> Option<&'static str> {
    PASSES
        .iter()
        .find(|(_, keys)| keys.contains(&key))
        .map(|(group, _)| *group)
}
