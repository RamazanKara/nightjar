//! The Rubylight native API v1 (`/api/native/v1`, docs/native-api.md in the host repo): the
//! host's library, session state and actions, and Radeon state. Same pinned HTTPS and client
//! certificate as the classic calls; gate them on `Feature::NativeApi`.
//!
//! Every non-2xx answer carries an `ApiError` body, kept in [`Error::Api`] together with the
//! HTTP status. Clients branch on `ErrorCode` and fall back to the status for
//! `ErrorCode::Unknown`. A 404 from a path under the prefix that has no error body means the
//! host has no native API at all (an older Rubylight, Sunshine, Apollo).

use super::device_approval::FEATURE_PAIRING_APPROVE;
use super::native_api::capabilities::Capabilities;
use super::native_api::library::{Game, GameUpdate, Library};
pub use super::native_api::session::{MovedTo, PlayingOn};
use super::native_api::session::{Owner, Session, State};
use super::session_guests::{FEATURE_GUEST_INVITES, FEATURE_SESSION_GUESTS};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

pub const FEATURE_LIBRARY_UNADDED: &str = "library.unadded";
pub const FEATURE_LIBRARY_ADD: &str = "library.add";
pub const FEATURE_SESSION_CONTINUE_HERE: &str = "session.continue_here";
pub const FEATURE_USB: &str = "usb";

/// Fields on a library entry beyond the pinned `rubylight_native_api::library::Game`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameExtra {
    #[serde(default = "default_true")]
    pub added: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launchable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hero: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landscape: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for GameExtra {
    fn default() -> Self {
        Self {
            added: true,
            launchable: None,
            hero: None,
            logo: None,
            landscape: None,
        }
    }
}

/// The library entry returned by `POST /api/native/v1/library/add`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedGame {
    pub game: Game,
    pub extra: GameExtra,
}

/// The part of `GET /session` Continue here reads. Both are absent where the host does not say
/// them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamMove {
    #[serde(default)]
    pub playing_on: Option<PlayingOn>,
    #[serde(default)]
    pub moved_to: Option<MovedTo>,
    /// The running game is this device's.
    #[serde(default)]
    pub owns_game: bool,
    /// The press that took this device's stream failed, and the game is another device's.
    #[serde(default)]
    pub press_failed: bool,
}

/// The file, USB and shared folder permissions, which the pinned `Permissions` does not carry
/// yet. A host without the feature leaves them out: false.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
pub struct FilePermissions {
    #[serde(default)]
    pub file_upload: bool,
    #[serde(default)]
    pub file_download: bool,
    /// The 3.0 permissions read anything but a bool as refused, so a host that gets them wrong
    /// loses only them, not the file permissions beside them.
    #[serde(default, deserialize_with = "bool_or_false")]
    pub usb: bool,
    /// The device has at least one folder grant.
    #[serde(default, deserialize_with = "bool_or_false")]
    pub shared_folders: bool,
    /// The device may restart and shut down the PC (its own grant on the host).
    #[serde(default, deserialize_with = "bool_or_false")]
    pub restart_shutdown: bool,
    /// The device may put the PC to sleep or hibernate it (`allow_sleep` on the host).
    #[serde(default, deserialize_with = "bool_or_false")]
    pub sleep: bool,
    /// The device may approve new devices, and nothing else (its own grant on the host).
    #[serde(default, deserialize_with = "bool_or_false")]
    pub pairing_approve: bool,
}

fn bool_or_false<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(deserializer)?
        .as_bool()
        .unwrap_or(false))
}

/// `GET /capabilities` with the fields of newer hosts, read from the same body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeCapabilities {
    pub capabilities: Capabilities,
    pub files: FilePermissions,
}

impl NativeCapabilities {
    /// Whether a device that resumes another device's game joins it as a guest, and the guests
    /// list, approval prompt and Join are offered.
    pub fn offers_session_guests(&self) -> bool {
        self.capabilities
            .features
            .iter()
            .any(|f| f == FEATURE_SESSION_GUESTS)
    }

    /// Whether the PC makes invites to play over the internet. Its guests list and join prompts
    /// are then read too, even with `guest_join` off: a friend's device paired from an invite
    /// always waits for the player to let it in.
    pub fn offers_guest_invites(&self) -> bool {
        self.capabilities
            .features
            .iter()
            .any(|f| f == FEATURE_GUEST_INVITES)
    }

    /// Whether the guests of a game, and the joins that wait for an answer, are read from this PC:
    /// it has guests, or friends that an invite brings.
    pub fn has_guests_to_read(&self) -> bool {
        self.offers_session_guests() || self.offers_guest_invites()
    }

    /// Whether this PC can approve new devices at all, for this device or another.
    pub fn offers_pairing_approve(&self) -> bool {
        self.capabilities
            .features
            .iter()
            .any(|f| f == FEATURE_PAIRING_APPROVE)
    }

    /// Whether this device may list and approve devices waiting to pair on this PC: with
    /// "Approve new devices" or Host control.
    pub fn may_approve_pairing(&self) -> bool {
        self.offers_pairing_approve()
            && (self.files.pairing_approve || self.capabilities.permissions.host_control)
    }

    /// Whether this device may make invites to play over the internet: the PC offers them
    /// (`session.guest-invites`) and this device holds "Approve new devices" or Host control.
    pub fn may_invite(&self) -> bool {
        self.capabilities
            .features
            .iter()
            .any(|f| f == FEATURE_GUEST_INVITES)
            && (self.files.pairing_approve || self.capabilities.permissions.host_control)
    }

    /// Whether the host offers `feature` in its feature list.
    pub fn has_feature(&self, feature: &str) -> bool {
        self.capabilities.features.iter().any(|f| f == feature)
    }

    /// Whether Continue here may take a stream from another device: View + Launch + feature.
    pub fn offers_continue_here(&self) -> bool {
        self.capabilities.permissions.view
            && self.capabilities.permissions.launch
            && self.has_feature(FEATURE_SESSION_CONTINUE_HERE)
    }

    /// Whether USB forwarding is offered: both `usb` feature and `permissions.usb` grant, and
    /// nothing missing on a host that says so.
    pub fn offers_usb_forwarding(&self) -> bool {
        use rubylight_native_api::usb::UsbHostState;
        self.files.usb
            && self.has_feature(FEATURE_USB)
            && self
                .capabilities
                .usb
                .as_ref()
                .is_none_or(|usb| matches!(usb.state, UsbHostState::Ready | UsbHostState::Unknown))
    }

    /// Whether paired Work controller workspace sync is offered: the current native
    /// `workstation.workspaces.v1` listing and live View streams permission. Other gaming grants
    /// alone never enable it.
    pub fn offers_workstation_workspaces(&self) -> bool {
        self.capabilities.api_version == 1
            && self.capabilities.permissions.view
            && self.has_feature(rubylight_native_api::feature::WORKSTATION_WORKSPACES)
    }

    /// Whether paired Work session control is offered: the current native
    /// `workstation.control.v1` listing and live View streams permission. Other gaming grants
    /// alone never enable it; the host's answer says which routes the live Work grant allows.
    pub fn offers_workstation_control(&self) -> bool {
        self.capabilities.api_version == 1
            && self.capabilities.permissions.view
            && self.has_feature(rubylight_native_api::feature::WORKSTATION_CONTROL)
    }
}

/// Whether `session` represents an active host session (not idle/stopping/unknown).
pub fn session_is_active(session: &Session) -> bool {
    matches!(
        session.state,
        State::Preparing | State::Launching | State::Streaming | State::Suspended
    )
}

/// Whether `session` is currently suspended.
pub fn session_is_suspended(session: &Session) -> bool {
    session.state == State::Suspended
}

/// Whether an active session is held by another device.
pub fn session_held_by_other_device(session: &Session) -> bool {
    session_is_active(session) && session.owner == Owner::OtherDevice
}

impl<'de> Deserialize<'de> for NativeCapabilities {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Files {
            permissions: FilePermissions,
        }
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let files = Files::deserialize(&value).map_err(D::Error::custom)?;
        // Capabilities deserializes the 3.0 permissions strictly as bools; strip non-bools here so
        // malformed 3.0 fields read as refused (`false`) without rejecting older fields beside them.
        if let Some(perms) = value
            .get_mut("permissions")
            .and_then(serde_json::Value::as_object_mut)
        {
            for key in [
                "usb",
                "shared_folders",
                "coop_join",
                "restart_shutdown",
                "sleep",
                "pairing_approve",
            ] {
                if perms.get(key).is_some_and(|v| !v.is_boolean()) {
                    perms.remove(key);
                }
            }
        }
        Ok(Self {
            capabilities: Capabilities::deserialize(value).map_err(D::Error::custom)?,
            files: files.permissions,
        })
    }
}

impl NativeCapabilities {
    /// Parses `GET /capabilities` while skipping any non-string entries inside `features` (used by
    /// Android callers that tolerate mixed feature lists alongside `NativeCapabilities::deserialize`).
    pub fn parse_lenient(value: &serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut clean = value.clone();
        if let Some(obj) = clean.as_object_mut() {
            if !obj.get("api_version").is_some_and(|v| v.as_u64().is_some()) {
                obj.insert("api_version".into(), serde_json::Value::from(0u64));
            }
            match obj.get_mut("features") {
                Some(serde_json::Value::Array(items)) => items.retain(|item| item.is_string()),
                Some(_) | None => {
                    obj.insert("features".into(), serde_json::Value::Array(Vec::new()));
                }
            }
            let host = obj.entry("host").or_insert_with(|| serde_json::json!({}));
            if !host.is_object() {
                *host = serde_json::json!({});
            }
            if let Some(host_obj) = host.as_object_mut() {
                for key in ["name", "version", "unique_id"] {
                    if !host_obj.get(key).is_some_and(|v| v.is_string()) {
                        host_obj.insert(key.into(), serde_json::Value::String(String::new()));
                    }
                }
            }
            let perms = obj
                .entry("permissions")
                .or_insert_with(|| serde_json::json!({}));
            if !perms.is_object() {
                *perms = serde_json::json!({});
            }
            if let Some(perm_obj) = perms.as_object_mut() {
                for key in ["list", "view", "launch", "host_control"] {
                    perm_obj
                        .entry(key)
                        .or_insert(serde_json::Value::Bool(false));
                }
            }
        }
        Self::deserialize(clean)
    }
}

/// `GET /library` with each game's `last_played`, `playtime_minutes`, `collections`, and
/// `extra` (`added`, `launchable`, `hero`/`logo`/`landscape` artwork) read from the same body.
/// The writer in `library_json` puts these fields back into their games so Java and the
/// disk cache receive the same format as a host response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeLibrary {
    pub library: Library,
    /// When each game was last played, by install id: seconds since the epoch, `0` when the
    /// host says never played. A game the host says nothing about (an older host, a manual app)
    /// is not in it.
    pub last_played: BTreeMap<String, u64>,
    /// How long each game has been played, by install id, in minutes: `0` when the host says
    /// never played. A game the host says nothing about is not in it.
    pub playtime_minutes: BTreeMap<String, u64>,
    /// The collections each game is in, by install id, as the host names them. A game in none (and
    /// every game of an older host) is not in it.
    pub collections: BTreeMap<String, Vec<String>>,
    /// Per-game additions (`added`, `launchable`, `hero`/`logo`/`landscape`), indexed parallel to
    /// `library.games`.
    pub extra: Vec<GameExtra>,
}

impl NativeLibrary {
    /// Extra metadata for game `index`, defaulting cleanly if `extra` is shorter (e.g. manual construction).
    pub fn extra_for(&self, index: usize) -> GameExtra {
        self.extra.get(index).cloned().unwrap_or_default()
    }

    /// Whether game `index` is added to the host's library (`true` by default).
    pub fn added_at(&self, index: usize) -> bool {
        self.extra.get(index).is_none_or(|e| e.added)
    }
}

impl From<Library> for NativeLibrary {
    fn from(library: Library) -> Self {
        let mut last_played = BTreeMap::new();
        let mut playtime_minutes = BTreeMap::new();
        let mut collections = BTreeMap::new();
        for game in &library.games {
            if let Some(at) = game.last_played {
                last_played.insert(game.install_id.clone(), at);
            }
            if let Some(minutes) = game.playtime_minutes {
                playtime_minutes.insert(game.install_id.clone(), minutes);
            }
            if !game.collections.is_empty() {
                collections.insert(game.install_id.clone(), game.collections.clone());
            }
        }
        let extra = vec![GameExtra::default(); library.games.len()];
        Self {
            library,
            last_played,
            playtime_minutes,
            collections,
            extra,
        }
    }
}

fn non_empty_str(value: Option<&serde_json::Value>) -> Option<&str> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

type NormalizedGame = (GameExtra, Option<u64>, Option<u64>, Vec<String>);

fn normalize_game_value(
    game: &mut serde_json::Value,
    require_title: bool,
) -> Result<NormalizedGame, String> {
    let fields = game
        .as_object_mut()
        .ok_or_else(|| "game entry must be an object".to_owned())?;
    let added = fields
        .get("added")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let install_id = non_empty_str(fields.get("install_id"));
    if added && install_id.is_none() {
        return Err("added game is missing install_id".to_owned());
    }
    if !added && install_id.is_none() {
        fields.insert(
            "install_id".into(),
            serde_json::Value::String(String::new()),
        );
    }
    let app_id_ok = fields
        .get("app_id")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|id| u32::try_from(id).is_ok());
    if !app_id_ok {
        if !added || fields.get("app_id").is_none_or(|v| v.is_null()) {
            fields.insert("app_id".into(), 0.into());
        } else {
            return Err("invalid app_id".to_owned());
        }
    }
    if !require_title && !fields.get("title").is_some_and(|v| v.is_string()) {
        fields.insert("title".into(), serde_json::Value::String(String::new()));
    }
    if !fields.contains_key("running") || !fields["running"].is_boolean() {
        fields.insert("running".into(), false.into());
    }
    if !fields.contains_key("game_id") || !fields["game_id"].is_string() {
        fields.insert("game_id".into(), serde_json::Value::Null);
    }
    if !fields.contains_key("installed") || !fields["installed"].is_boolean() {
        fields.insert("installed".into(), serde_json::Value::Null);
    }
    match fields.get_mut("store") {
        Some(serde_json::Value::Object(store)) => {
            if let Some(source) = non_empty_str(store.get("source")) {
                if store["source"] != source {
                    store.insert("source".into(), source.into());
                }
                if !store.get("id").is_some_and(|v| v.is_string()) {
                    store.insert("id".into(), serde_json::Value::String(String::new()));
                }
                if !store.get("name").is_some_and(|v| v.is_string()) {
                    store.insert("name".into(), serde_json::Value::String(String::new()));
                }
            } else {
                fields.insert("store".into(), serde_json::Value::Null);
            }
        }
        _ => {
            fields.insert("store".into(), serde_json::Value::Null);
        }
    }

    let (hero, logo, landscape) = match fields.get_mut("artwork") {
        Some(serde_json::Value::Object(art)) => {
            let cover = non_empty_str(art.get("cover"));
            let hero = non_empty_str(art.get("hero")).map(str::to_owned);
            let logo = non_empty_str(art.get("logo")).map(str::to_owned);
            let landscape = non_empty_str(art.get("landscape")).map(str::to_owned);
            if let Some(c) = cover {
                if art["cover"] != c {
                    art.insert("cover".into(), c.into());
                }
            } else {
                art.remove("cover");
            }
            if !art.get("version").is_some_and(serde_json::Value::is_string) {
                art.insert("version".into(), serde_json::Value::String(String::new()));
            }
            (hero, logo, landscape)
        }
        _ => {
            fields.insert("artwork".into(), serde_json::json!({ "version": "" }));
            (None, None, None)
        }
    };

    let launchable = fields
        .get("launchable")
        .and_then(serde_json::Value::as_bool);
    let last_played = fields
        .get("last_played")
        .and_then(serde_json::Value::as_u64);
    let playtime_minutes = fields
        .get("playtime_minutes")
        .and_then(serde_json::Value::as_u64);
    let collections: Vec<String> = fields
        .get("collections")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|name| {
            name.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .collect();

    if fields.get("last_played").is_some_and(|v| !v.is_u64()) {
        fields.remove("last_played");
    }
    if fields.get("playtime_minutes").is_some_and(|v| !v.is_u64()) {
        fields.remove("playtime_minutes");
    }
    // An update this cannot read says nothing; it never costs the whole library.
    if fields
        .get("update")
        .is_some_and(|update| GameUpdate::deserialize(update).is_err())
    {
        fields.remove("update");
    }
    if fields.contains_key("collections") {
        if collections.is_empty() {
            fields.remove("collections");
        } else {
            fields.insert("collections".into(), collections.clone().into());
        }
    }

    let extra = GameExtra {
        added,
        launchable,
        hero,
        logo,
        landscape,
    };
    Ok((extra, last_played, playtime_minutes, collections))
}

impl<'de> Deserialize<'de> for NativeLibrary {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json(serde_json::Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

impl NativeLibrary {
    /// Cache files and Android callbacks already contain a parsed JSON library.
    /// Normalize it in place instead of deserializing a second JSON tree.
    pub fn from_json(mut value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut last_played = BTreeMap::new();
        let mut playtime_minutes = BTreeMap::new();
        let mut collections = BTreeMap::new();
        let games = value
            .get_mut("games")
            .and_then(serde_json::Value::as_array_mut);
        let mut extra = Vec::with_capacity(games.as_ref().map_or(0, |games| games.len()));
        for game in games.into_iter().flatten() {
            let (game_extra, lp, pt, cols) =
                normalize_game_value(game, true).map_err(serde_json::Error::custom)?;
            extra.push(game_extra);
            let Some(id) = game
                .get("install_id")
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(at) = lp {
                last_played.insert(id.to_owned(), at);
            }
            if let Some(minutes) = pt {
                playtime_minutes.insert(id.to_owned(), minutes);
            }
            if !cols.is_empty() {
                collections.insert(id.to_owned(), cols);
            }
        }
        Ok(Self {
            library: Library::deserialize(value)?,
            last_played,
            playtime_minutes,
            collections,
            extra,
        })
    }
}

/// Parses a `POST /api/native/v1/library/add` reply: either a bare game object, `{"game": {...}}`,
/// or a full library listing `{"games": [...]}` containing `game_id`.
///
/// Returns `Ok(None)` when the reply says the game is still unadded (`added == false`), or
/// `Err` when an added reply lacks `install_id` or `app_id`.
pub fn parse_added(value: &serde_json::Value, game_id: &str) -> Result<Option<AddedGame>, String> {
    if let Some(games) = value.get("games").and_then(serde_json::Value::as_array) {
        for entry in games {
            let same_game = entry
                .get("game_id")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| id == game_id);
            let added = entry
                .get("added")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            if same_game && added {
                return parse_added_object(entry);
            }
        }
        return Ok(None);
    }
    let entry = value.get("game").unwrap_or(value);
    parse_added_object(entry)
}

fn parse_added_object(raw: &serde_json::Value) -> Result<Option<AddedGame>, String> {
    let mut entry = raw.clone();
    if entry.get("added").and_then(serde_json::Value::as_bool) == Some(false) {
        return Ok(None);
    }
    let install_id = non_empty_str(entry.get("install_id"));
    let app_id = entry
        .get("app_id")
        .and_then(serde_json::Value::as_u64)
        .filter(|&id| id > 0 && u32::try_from(id).is_ok());
    if install_id.is_none() || app_id.is_none() {
        return Err("added entry missing install_id or app_id".to_owned());
    }
    let (extra, _, _, _) = normalize_game_value(&mut entry, false)?;
    let game = Game::deserialize(entry).map_err(|e| e.to_string())?;
    Ok(Some(AddedGame { game, extra }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_and_unadded_and_extra_art_round_trip() {
        let json = r#"{
            "revision":"r1",
            "games":[
                {"install_id":"i1","app_id":5,"title":"Portal"},
                {"install_id":"i2","app_id":6,"title":"Hades","game_id":"epic:h","added":true,"launchable":false,"last_played":1761300000,"playtime_minutes":125,"collections":["VR","  ","Couch"],"artwork":{"cover":"/c/i2","version":"v3","hero":"/h/i2","logo":"/l/i2","landscape":"/w/i2"}},
                {"install_id":null,"title":"Celeste","game_id":"gog:c","store":{"source":"gog","id":"c","name":"GOG"},"installed":true,"added":false}
            ]
        }"#;
        let lib: NativeLibrary = serde_json::from_str(json).unwrap();
        assert_eq!(lib.library.games.len(), 3);
        assert!(lib.added_at(0));
        assert_eq!(lib.extra_for(1).launchable, Some(false));
        assert_eq!(lib.extra_for(1).hero.as_deref(), Some("/h/i2"));
        assert_eq!(lib.extra_for(1).logo.as_deref(), Some("/l/i2"));
        assert_eq!(lib.extra_for(1).landscape.as_deref(), Some("/w/i2"));
        assert_eq!(lib.collections.get("i2").unwrap(), &vec!["VR", "Couch"]);
        assert!(!lib.added_at(2));
        assert_eq!(lib.library.games[2].install_id, "");
        assert_eq!(lib.library.games[2].app_id, 0);

        let re_encoded = serde_json::to_string(&lib).unwrap();
        let reparsed: NativeLibrary = serde_json::from_str(&re_encoded).unwrap();
        assert_eq!(lib, reparsed);
    }

    #[test]
    fn library_writer_overlays_metadata_and_preserves_null_and_absent_fields() {
        let mut lib = NativeLibrary::from_json(serde_json::json!({
            "revision": "r1",
            "games": [
                {"install_id": "id", "app_id": 1, "title": "Game", "last_played": 1,
                 "playtime_minutes": 60, "collections": ["Old"],
                 "artwork": {"version": "v", "hero": "/old", "cover": "/cover"}},
                {"install_id": null, "added": false, "title": "Not added"},
                {"install_id": "legacy", "app_id": 3, "title": "Legacy",
                 "artwork": {"version": "v", "hero": "/base"}}
            ]
        }))
        .unwrap();
        lib.last_played.insert("id".into(), 5);
        lib.playtime_minutes.clear();
        lib.collections.clear();
        lib.extra[0].hero = Some("/new".into());
        lib.extra[0].logo = Some("/logo".into());
        lib.extra[0].launchable = Some(false);
        lib.extra.truncate(2);
        let written = serde_json::to_value(&lib).unwrap();
        assert_eq!(
            written["games"][0],
            serde_json::json!({
                "install_id": "id", "app_id": 1, "title": "Game", "game_id": null,
                "added": true, "store": null, "installed": null, "running": false,
                "launchable": false, "last_played": 5, "playtime_minutes": 60,
                "artwork": {"version": "v", "cover": "/cover", "hero": "/new", "logo": "/logo"}
            })
        );
        let unadded = &written["games"][1];
        assert_eq!(unadded.get("install_id"), Some(&serde_json::Value::Null));
        assert!(unadded.get("launchable").is_none());
        assert_eq!(written["games"][2]["added"], true);
        assert_eq!(written["games"][2]["artwork"]["hero"], "/base");
    }

    #[test]
    fn a_games_update_survives_the_cache_and_nonsense_is_dropped() {
        use super::super::native_api::library::UpdateState;
        let lib = NativeLibrary::from_json(serde_json::json!({
            "revision": "r1",
            "games": [
                {"install_id": "a", "app_id": 1, "title": "A",
                 "update": {"state": "updating", "bytes_total": 100, "bytes_done": 40}},
                {"install_id": "b", "app_id": 2, "title": "B", "update": {"state": "unpacking"}},
                {"install_id": "c", "app_id": 3, "title": "C", "update": null},
                {"install_id": "d", "app_id": 4, "title": "D", "update": "soon"},
                {"install_id": "e", "app_id": 5, "title": "E",
                 "update": {"state": "waiting", "bytes_total": -1}}
            ]
        }))
        .unwrap();
        let state = |index: usize| lib.library.games[index].update.map(|u| u.state);
        assert_eq!(state(0), Some(UpdateState::Updating));
        assert_eq!(state(1), Some(UpdateState::Unknown), "from a newer host");
        assert_eq!([state(2), state(3), state(4)], [None; 3]);
        let written = serde_json::to_value(&lib).unwrap();
        assert_eq!(
            written["games"][0]["update"],
            serde_json::json!({"state": "updating", "bytes_total": 100, "bytes_done": 40})
        );
        assert!(written["games"][2].get("update").is_none());
        assert_eq!(NativeLibrary::from_json(written).unwrap(), lib);
    }

    #[test]
    fn added_game_still_requires_install_id() {
        let missing = r#"{"revision":"r1","games":[{"app_id":5,"title":"Portal"}]}"#;
        assert!(serde_json::from_str::<NativeLibrary>(missing).is_err());
    }

    #[test]
    fn parse_added_accepts_bare_wrapped_or_library_and_rejects_missing_ids() {
        let bare: serde_json::Value =
            serde_json::from_str(r#"{"install_id":"i9","app_id":9}"#).unwrap();
        let parsed = parse_added(&bare, "gog:c").unwrap().unwrap();
        assert_eq!(parsed.game.install_id, "i9");
        assert_eq!(parsed.game.app_id, 9);
        assert_eq!(parsed.game.title, "");

        let unadded: serde_json::Value =
            serde_json::from_str(r#"{"install_id":null,"added":false}"#).unwrap();
        assert!(parse_added(&unadded, "gog:c").unwrap().is_none());

        let invalid: serde_json::Value =
            serde_json::from_str(r#"{"title":"Celeste","added":true}"#).unwrap();
        assert!(parse_added(&invalid, "gog:c").is_err());
    }

    #[test]
    fn nulls_and_nonsense_read_as_untold() {
        let json = r#"{
            "revision":"r1",
            "games":[
                {
                    "install_id":"i1",
                    "app_id":5,
                    "title":"Portal",
                    "added":null,
                    "last_played":null,
                    "playtime_minutes":null,
                    "launchable":null,
                    "store":null,
                    "artwork":{"cover":null,"hero":""}
                },
                {
                    "install_id":"i2",
                    "app_id":6,
                    "title":"Soon",
                    "last_played":"soon"
                },
                {
                    "install_id":"i3",
                    "app_id":7,
                    "title":"Zero",
                    "last_played":0
                },
                {
                    "install_id":"i4",
                    "app_id":8,
                    "title":"Neg",
                    "last_played":-1
                }
            ]
        }"#;
        let lib: NativeLibrary = serde_json::from_str(json).unwrap();
        assert_eq!(lib.library.games.len(), 4);
        assert!(lib.added_at(0));
        assert_eq!(lib.last_played.get("i1"), None);
        assert_eq!(lib.playtime_minutes.get("i1"), None);
        assert_eq!(lib.extra_for(0).launchable, None);
        assert_eq!(lib.library.games[0].store, None);
        assert_eq!(lib.library.games[0].artwork.cover, None);
        assert_eq!(lib.extra_for(0).hero, None);
        assert_eq!(lib.last_played.get("i2"), None);
        assert_eq!(lib.last_played.get("i3"), Some(&0));
        assert_eq!(lib.last_played.get("i4"), None);
    }
}
