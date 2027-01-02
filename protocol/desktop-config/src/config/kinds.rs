//! What the shared config files are made of: which of their fields are one choice, how the entries of
//! their lists are told apart, and what another version may have left in them.

use nightjar_policy::console::RECENT_LIMIT;
use serde_json::Value;

use super::HostRecord;
use super::files::Kind;
use super::merge::{IdChange, Rule};
use super::migrate::{split_ultra, strip_client_commands, tidy_layer, tidy_settings};
use super::store::{HOTKEYS_FILE, PAD_SHORTCUTS_FILE, each_profiles_settings};

/// Settings that one choice writes together, which two windows' changes must not mix. The rows of
/// the settings page with several keys are all here (a test in `settings.rs` holds them to it).
pub const SETTINGS_TOGETHER: &[&[&str]] = &[
    &["width", "height", "native_scale"],
    &["bitrate_kbps", "lower_bitrate"],
    &["vrr", "vrr_tear_free"],
    &["host_display", "virtual_display"],
    &["controllers", "multi_controller"],
    &["back_opens_menu", "back_as_guide"],
    &["native_touchpad", "exclusive_trackpad"],
    &["capture_system_keys", "system_keys_fullscreen_only"],
    &["overlay", "overlay_mode"],
    &["client_roaming", "roaming_metered"],
    &["second_screen_width", "second_screen_height"],
    &["open_on_start", "console_home"],
    &["play_audio_on_host", "mute_audio"],
    &[
        "client_command_start",
        "client_command_end",
        "client_command_wait",
    ],
];

/// Settings, or a layer of them.
const SETTINGS_RULE: Rule = Rule::Fields {
    named: &[],
    together: SETTINGS_TOGETHER,
};

pub(super) static SETTINGS: Kind = Kind {
    name: "settings.json",
    rule: SETTINGS_RULE,
    tidy: Some(tidy_settings),
    keep: Some(keep_newer_settings),
    stored: Some(split_ultra),
    check: None,
};

pub(super) static PROFILES: Kind = Kind {
    name: "profiles.json",
    rule: Rule::Fields {
        named: &[(
            "entries",
            Rule::Entries {
                id: |profile| profile["id"].to_string(),
                entry: &Rule::Fields {
                    named: &[("settings", SETTINGS_RULE)],
                    together: &[],
                },
                comes_back: |_, _| true,
                changes: None,
            },
        )],
        together: &[],
    },
    tidy: Some(tidy_profiles),
    keep: None,
    stored: Some(|profiles| {
        each_profiles_settings(profiles, |settings| {
            split_ultra(settings);
            strip_client_commands(settings);
        })
    }),
    check: None,
};

pub(super) static HOSTS: Kind = Kind {
    name: "hosts.json",
    rule: Rule::Entries {
        id: pc_id,
        entry: &Rule::Fields {
            named: &[
                ("settings", SETTINGS_RULE),
                ("app_settings", Rule::Each(&SETTINGS_RULE)),
                ("app_profiles", Rule::Emptied(&Rule::Each(&Rule::Whole))),
                // As in controllers.json, a scope's remap of a controller is one choice.
                ("controller_maps", Rule::Emptied(&Rule::Each(&SCOPE_MAPS))),
                ("quit_on_leave", NAMES),
                ("notices", NAMES),
                ("server_certificate", Rule::Given),
                ("internet_play", Rule::Given),
            ],
            together: &[
                &[
                    "address",
                    "http_port",
                    "https_port",
                    "other_addresses",
                    "other_http_ports",
                    "remote_address",
                    "local_endpoint",
                    "remote_endpoint",
                    "manual_endpoint",
                    "ipv6_endpoint",
                ],
                &["pinned_address", "pinned_endpoint"],
            ],
        },
        comes_back: paired_again,
        changes: Some(&PC_ANSWERS),
    },
    tidy: Some(tidy_hosts),
    keep: None,
    stored: Some(|hosts| each_hosts_settings(hosts, split_ultra)),
    check: None,
};

pub(super) static SHORTCUTS: Kind = Kind {
    name: "shortcuts.json",
    rule: Rule::Fields {
        named: &[(
            "data",
            Rule::Entries {
                id: |shortcut| shortcut["id"].to_string(),
                entry: &Rule::Whole,
                comes_back: |_, _| true,
                changes: None,
            },
        )],
        together: &[],
    },
    tidy: None,
    keep: None,
    stored: None,
    // Together the two windows' shortcuts may be more than the file takes.
    check: Some(|merged| crate::shortcuts::parse(&merged.to_string()).map(drop)),
};

/// Each controller combo and the shortcut it sends are one choice.
pub(super) static PAD_SHORTCUTS: Kind = Kind {
    name: PAD_SHORTCUTS_FILE,
    rule: Rule::Fields {
        named: &[(
            "data",
            Rule::Entries {
                id: |entry| entry["combo"].to_string(),
                entry: &Rule::Whole,
                comes_back: |_, _| true,
                changes: None,
            },
        )],
        together: &[],
    },
    tidy: None,
    keep: None,
    stored: None,
    check: Some(one_combo_each),
};

pub(super) static HOTKEYS: Kind = Kind {
    name: HOTKEYS_FILE,
    rule: Rule::Fields {
        named: &[("bindings", FIELDS)],
        together: &[],
    },
    tidy: None,
    keep: Some(keep_unread_hotkeys),
    stored: None,
    check: Some(check_hotkeys),
};

/// Each controller's mapping is one choice: buttons of two windows' mappings would not fit together.
pub(super) static CONTROLLERS: Kind = Kind {
    name: "controllers.json",
    rule: FIELDS,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static FAVOURITES: Kind = Kind {
    name: "favourites.json",
    rule: GAMES,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static HIDDEN_GAMES: Kind = Kind {
    name: "hidden-games.json",
    rule: GAMES,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static RECENTS: Kind = Kind {
    name: "recent.json",
    rule: Rule::Entries {
        id: game_id,
        entry: &Rule::Whole,
        // It was played again here.
        comes_back: |_, _| true,
        changes: None,
    },
    tidy: None,
    keep: None,
    stored: None,
    check: Some(latest_first),
};

pub(super) static HDR_CALIBRATIONS: Kind = Kind {
    name: "hdr-calibration.json",
    rule: Rule::Fields {
        named: &[("displays", FIELDS)],
        together: &[],
    },
    tidy: None,
    keep: None,
    stored: None,
    check: Some(|merged| {
        nightjar_policy::hdr_calibration::CalibrationStore::from_json(&merged.to_string())
            .map(drop)
            .ok_or_else(|| "a newer Nightjar wrote it; it is left as it is".to_owned())
    }),
};

pub(super) static COLOR_LUTS: Kind = Kind {
    name: "color-luts.json",
    rule: Rule::Fields {
        named: &[(
            "displays",
            Rule::Each(&Rule::Fields {
                named: &[("sdr", LUT_SLOT), ("hdr", LUT_SLOT)],
                together: &[],
            }),
        )],
        together: &[],
    },
    tidy: None,
    keep: None,
    stored: None,
    check: Some(|merged| {
        nightjar_policy::color_lut::ColorLutStore::from_json(&merged.to_string())
            .map(drop)
            .ok_or_else(|| "a newer Nightjar wrote it; it is left as it is".to_owned())
    }),
};

pub(super) static OSC_LANDSCAPE: Kind = Kind {
    name: "osc_layout_landscape.json",
    rule: OSC_LAYOUT,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static OSC_BELOW: Kind = Kind {
    name: "osc_layout_below.json",
    rule: OSC_LAYOUT,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static OSC_BELOW_PORTRAIT: Kind = Kind {
    name: "osc_layout_below_portrait.json",
    rule: OSC_LAYOUT,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

pub(super) static OSC_PORTRAIT: Kind = Kind {
    name: "osc_layout_portrait.json",
    rule: OSC_LAYOUT,
    tidy: None,
    keep: None,
    stored: None,
    check: None,
};

/// A PC's or game's controller remaps, which are written only while there are any.
const SCOPE_MAPS: Rule = Rule::Emptied(&FIELDS);

/// Every field a choice of its own.
const FIELDS: Rule = Rule::Fields {
    named: &[],
    together: &[],
};

/// A list of names, each there or not.
const NAMES: Rule = Rule::Entries {
    id: |name| name.to_string(),
    entry: &Rule::Whole,
    comes_back: |_, _| true,
    changes: None,
};

/// A list of games, each there or not. One taken off in another window stays off.
const GAMES: Rule = Rule::Entries {
    id: game_id,
    entry: &Rule::Whole,
    comes_back: |_, _| false,
    changes: None,
};

/// A LUT's file, name and size are one choice, and whether it is on another.
const LUT_SLOT: Rule = Rule::Fields {
    named: &[],
    together: &[&["file_id", "label", "size"]],
};

/// Each on-screen control's place, size and whether it shows are one choice.
const OSC_LAYOUT: Rule = Rule::Fields {
    named: &[("controls", FIELDS)],
    together: &[],
};

/// Downgrade retention, as the stream hotkeys keep unread entries (`save_hotkeys`): keys a newer
/// Nightjar wrote that this version's `Settings` does not know are carried through the save instead
/// of being dropped, and a newer `settings_version` is kept. Retired keys are not carried:
/// `migrate_raw_settings` already folds or drops them at load.
fn keep_newer_settings(saved: &Value, now: &mut Value) {
    let (Some(map), Some(raw_map)) = (now.as_object_mut(), saved.as_object()) else {
        return;
    };
    let retired: std::collections::BTreeSet<&str> =
        nightjar_policy::settings_catalog_gen::DESKTOP_RETIRED_KEYS
            .iter()
            .map(|entry| entry.key)
            .collect();
    for (key, entry) in raw_map {
        if !map.contains_key(key) && !retired.contains(key.as_str()) {
            map.insert(key.clone(), entry.clone());
        }
    }
    let kept_version = raw_map.get("settings_version").and_then(Value::as_u64);
    let written_version = map
        .get("settings_version")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if let Some(kept) = kept_version.filter(|kept| *kept > written_version) {
        map.insert("settings_version".into(), kept.into());
    }
}

fn tidy_profiles(profiles: &mut Value) {
    each_profiles_settings(profiles, tidy_layer);
}

fn tidy_hosts(hosts: &mut Value) {
    each_hosts_settings(hosts, tidy_layer);
}

/// Every PC's and every game's own settings.
pub(super) fn each_hosts_settings(hosts: &mut Value, change: fn(&mut Value)) {
    for host in hosts.as_array_mut().into_iter().flatten() {
        if let Some(settings) = host.get_mut("settings") {
            change(settings);
        }
        let games = host.get_mut("app_settings").and_then(Value::as_object_mut);
        for settings in games.into_iter().flat_map(|games| games.values_mut()) {
            change(settings);
        }
    }
}

/// A PC by its ID, or by its address while nothing has answered there yet.
fn pc_id(pc: &Value) -> String {
    match pc["unique_id"].as_str() {
        None | Some("") => format!("{} {}", pc["address"], pc["http_port"]),
        Some(id) => id.to_owned(),
    }
}

/// A PC gets its ID with its first answer, in each window when that one asks it.
static PC_ANSWERS: IdChange = IdChange {
    unnamed: |pc| pc["unique_id"].as_str().is_none_or(str::is_empty),
    same: same_pc,
    blank: || serde_json::to_value(HostRecord::default()).unwrap_or_default(),
};

/// Whether `now` is the PC `was` after it answered: a window goes on with the PC's record then, and
/// also when another PC, or the same one set up anew, answers at its address.
fn same_pc(was: &Value, now: &Value) -> bool {
    let port = |pc: &Value| match pc["http_port"].as_u64() {
        None | Some(0) => u64::from(nightjar_policy::hosts::DEFAULT_HTTP_PORT),
        Some(port) => port,
    };
    let address = &was["address"];
    let others = now["other_addresses"].as_array().into_iter().flatten();
    address.as_str().is_some_and(|address| !address.is_empty())
        && port(was) == port(now)
        && others
            .chain([&now["address"], &now["remote_address"]])
            .any(|known| known == address)
}

/// A PC removed in another window stays away, although each poll here changes something about it:
/// its address, its name, the ID of one that had not answered yet. Pairing it here brings it back,
/// and so does another PC that answers in its place.
fn paired_again(was: &Value, now: &Value) -> bool {
    let certificate = &now["server_certificate"];
    let answered = was["unique_id"].as_str().is_some_and(|id| !id.is_empty());
    certificate.is_string() && *certificate != was["server_certificate"]
        || answered && was["unique_id"] != now["unique_id"]
}

/// The entries that are no chord this version reads, and the newer version that wrote them.
fn keep_unread_hotkeys(saved: &Value, now: &mut Value) {
    if saved["version"].as_u64() > now["version"].as_u64() {
        now["version"] = saved["version"].clone();
    }
    let kept = saved["bindings"].as_object().into_iter().flatten();
    for (id, entry) in kept.filter(|(_, entry)| !entry.is_string()) {
        if now["bindings"].get(id).is_none() {
            now["bindings"][id] = entry.clone();
        }
    }
}

fn check_hotkeys(merged: &mut Value) -> Result<(), String> {
    if merged["version"].is_u64() && merged["bindings"].is_object() {
        return Ok(());
    }
    Err(format!(
        "{HOTKEYS_FILE} is not in a form this version reads"
    ))
}

/// Two windows may have given one shortcut two combos: the file keeps the one it is read with.
fn one_combo_each(combos: &mut Value) -> Result<(), String> {
    let read = nightjar_policy::shortcuts::pad::PadShortcuts::parse(&combos.to_string())
        .map_err(|e| format!("{PAD_SHORTCUTS_FILE} is left as it is: {e}"))?;
    *combos = serde_json::to_value(read).map_err(|e| e.to_string())?;
    Ok(())
}

/// A game as `Favourite::same_game` and `Recent::same_game` tell it apart: by its install ID in any
/// case, else by its app number.
fn game_id(game: &Value) -> String {
    match game["install_id"].as_str() {
        None | Some("") => format!("{} {}", game["host"], game["app_id"]),
        Some(id) => format!("{} {}", game["host"], id.to_ascii_lowercase()),
    }
}

/// The games both windows played, as `remember` keeps the list.
fn latest_first(recents: &mut Value) -> Result<(), String> {
    if let Some(list) = recents.as_array_mut() {
        list.sort_by_key(|recent| std::cmp::Reverse(recent["at"].as_u64()));
        list.truncate(RECENT_LIMIT);
    }
    Ok(())
}
