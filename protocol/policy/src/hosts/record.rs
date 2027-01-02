//! Shared host identity and record schemas plus alias normalization.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::full_chroma;

/// The longest alias a PC can be given on this device, in Unicode scalar values.
pub const ALIAS_MAX_CHARS: usize = 40;

/// Persisted client pairing identity (`identity.json`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityFile {
    pub unique_id: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
}

/// Without the key, so no log line can carry it.
impl std::fmt::Debug for IdentityFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityFile")
            .field("unique_id", &self.unique_id)
            .finish_non_exhaustive()
    }
}

/// Alias policy matching Android `HostNames` and Desktop `HostRecord::set_alias`.
pub struct HostNames;

impl HostNames {
    /// Trims `typed`, truncates to [`ALIAS_MAX_CHARS`] Unicode scalar values (never splitting a
    /// codepoint), trims any trailing space after truncation, and returns `None` if empty or equal
    /// to `own_name.trim()`.
    pub fn normalize_alias(typed: Option<&str>, own_name: Option<&str>) -> Option<String> {
        let typed = typed?;
        let trimmed = typed.trim();
        if trimmed.is_empty() {
            return None;
        }
        let capped: String = trimmed.chars().take(ALIAS_MAX_CHARS).collect();
        let alias = capped.trim();
        if alias.is_empty() || own_name.is_some_and(|own| alias == own.trim()) {
            return None;
        }
        Some(alias.to_owned())
    }
}

pub const SIBLING_OF: &str = "nightjar_sibling_of";

/// Only an explicitly marked local key can differ from the opaque serverinfo ID.
/// The suffix disambiguates keys and is never a route to the service.
pub fn server_id<'a>(key: &'a str, extra: &BTreeMap<String, serde_json::Value>) -> &'a str {
    if let Some((id, suffix)) = key.rsplit_once('#')
        && !id.is_empty()
        && extra.get(SIBLING_OF).and_then(serde_json::Value::as_str) == Some(id)
        && suffix.parse::<std::num::NonZeroU16>().is_ok()
    {
        return id;
    }
    key
}

/// Store a local registry key without treating a literal server ID ending in `#123` as a sibling.
pub fn set_host_key(
    unique_id: &mut String,
    extra: &mut BTreeMap<String, serde_json::Value>,
    key: String,
    id: &str,
) {
    if key == id {
        extra.remove(SIBLING_OF);
    } else {
        extra.insert(SIBLING_OF.into(), id.into());
    }
    *unique_id = key;
}

/// Persistent host fields shared across Desktop `HostRecord` and Android `HostEntry` in
/// `hosts.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SharedHostFields {
    /// Local registry key. Use [`server_id`] for serverinfo comparisons.
    pub unique_id: String,
    pub name: String,
    /// A name chosen on this device. The PC's own `name` keeps following what it reports.
    pub alias: Option<String>,
    /// Last address that answered, then the others it was known by.
    pub address: String,
    pub http_port: u16,
    pub https_port: u16,
    pub other_addresses: Vec<String>,
    /// System VPN addresses reported by a paired host in `/serverinfo` (e.g. Tailscale,
    /// WireGuard, ZeroTier). Kept separate from typed/manual addresses and `other_addresses`
    /// so vanished host VPN addresses disappear without ever dropping user-entered ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_vpn_addresses: Vec<String>,
    pub other_http_ports: Vec<u16>,
    pub pinned_address: Option<String>,
    pub remote_address: Option<String>,
    /// The certificate pinned at pairing (PEM); None while unpaired.
    pub server_certificate: Option<String>,
    pub mac: Option<String>,
    pub wake_macs: Vec<String>,
    pub wake_broadcasts: Vec<String>,
    pub own_wake_macs: Vec<String>,
    pub manual: bool,
    pub quit_on_leave: BTreeSet<String>,
    pub notices: BTreeSet<String>,
    pub full_chroma: full_chroma::Memory,
    /// The paired PC once offered to pair by PAKE over its own pinned connection: from then on
    /// it is paired again in no older way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pairs_by_pake: bool,
    pub internet_play: Option<String>,
    /// On how many days this device looked for the PC in its network since it last answered. Days
    /// on which the app was not used, or used elsewhere, say nothing about the PC, so they are not
    /// in it.
    #[serde(skip_serializing_if = "is_zero")]
    pub missed_days: u32,
    /// The last day that was counted, from 1970. An answer leaves it, so a PC that comes and goes
    /// is counted, and saved, once a day.
    #[serde(skip_serializing_if = "is_zero")]
    pub missed_day: u32,
    /// It was paired and lost its certificate: the player knows this PC.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub was_paired: bool,
}

/// How many missed days end the listing of a PC that was only ever discovered.
pub const MISSED_DAYS_TO_DROP: u32 = 30;
/// 1 December 2026. A clock before it was not set yet, as on a TV box that starts in 1970.
const FIRST_REAL_DAY: u32 = 20_788;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn app_key(uuid: &str, id: i32) -> String {
    if uuid.is_empty() {
        format!("id:{id}")
    } else {
        format!("uuid:{uuid}")
    }
}

impl SharedHostFields {
    /// The PC did not answer on `day`. True when that is a new missed day. A clock that jumps
    /// ahead adds one day, however far it goes, and one that goes back adds none.
    pub fn miss(&mut self, day: u32) -> bool {
        if day < FIRST_REAL_DAY || day <= self.missed_day {
            return false;
        }
        self.missed_day = day;
        self.missed_days = self.missed_days.saturating_add(1);
        true
    }

    pub fn answered(&mut self) {
        self.missed_days = 0;
    }

    pub fn can_wake(&self) -> bool {
        crate::wol::can_wake(self.mac.as_deref(), &self.wake_macs, &self.own_wake_macs)
    }

    pub fn set_alias(&mut self, text: &str) {
        self.alias = HostNames::normalize_alias(Some(text), None);
    }

    pub fn claim_notice(&mut self, notice: &str) -> bool {
        self.notices.insert(notice.to_owned())
    }

    pub fn reset_notice(&mut self, notice: &str) -> bool {
        self.notices.remove(notice)
    }

    pub fn quits_on_leave(&self, uuid: &str, id: i32) -> bool {
        if !uuid.is_empty() {
            return self.quit_on_leave.contains(&app_key(uuid, 0));
        }
        id > 0 && self.quit_on_leave.contains(&app_key("", id))
    }

    pub fn set_quit_on_leave(&mut self, uuid: &str, id: i32, enabled: bool) {
        let mut keys = Vec::new();
        if !uuid.is_empty() {
            keys.push(app_key(uuid, id));
        }
        if id > 0 {
            keys.push(app_key("", id));
        }
        for key in keys {
            if enabled {
                self.quit_on_leave.insert(key);
            } else {
                self.quit_on_leave.remove(&key);
            }
        }
    }
}

#[cfg(test)]
mod missed_day_tests {
    use super::{FIRST_REAL_DAY, SharedHostFields};

    /// nightjar#531: only days on which the app looked count, whatever the clock says.
    #[test]
    fn wrong_clocks_and_long_pauses_cannot_make_a_pc_look_long_gone() {
        let mut pc = SharedHostFields::default();
        let day = FIRST_REAL_DAY + 10;
        assert!(pc.miss(day));
        assert!(!pc.miss(day), "one a day");
        // A TV box that starts in 1970, or at the day it was built, until its clock is set.
        for boot in 1..=5 {
            assert!(!pc.miss(0));
            assert!(!pc.miss(day - 5));
            assert!(pc.miss(day + boot));
        }
        assert_eq!(pc.missed_days, 6);
        // Ahead by years, or the app was not opened for years: one day.
        assert!(pc.miss(day + 4_000));
        assert_eq!(pc.missed_days, 7);
        assert!(!pc.miss(day + 6), "back again: kept rather than dropped");
        pc.answered();
        assert_eq!(pc.missed_days, 0);
        assert!(!pc.miss(day + 4_000), "that day was counted");
        assert!(pc.miss(day + 4_001));
        assert_eq!(pc.missed_days, 1);
    }
}
