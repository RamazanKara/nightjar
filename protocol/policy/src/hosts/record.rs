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

const SIBLING_OF: &str = "nightjar_sibling_of";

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
}

fn app_key(uuid: &str, id: i32) -> String {
    if uuid.is_empty() {
        format!("id:{id}")
    } else {
        format!("uuid:{uuid}")
    }
}

impl SharedHostFields {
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
