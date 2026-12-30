//! Optional low-latency picture and sound profile switching on rooted LG webOS TVs.
//!
//! LG's `com.webos.settingsservice` denies unprivileged `luna-send-pub` calls for picture and
//! sound categories. On rooted TVs running the webOS Homebrew Channel, Nightjar checks
//! `luna://org.webosbrew.hbchannel.service/getConfiguration` at startup for `"root": true` and,
//! only when the user opts into **TV game mode**, routes `com.webos.settingsservice` reads and
//! writes through `luna://org.webosbrew.hbchannel.service/exec`.
//!
//! Original values are persisted to `<data_dir>/game_mode_restore.json` before any change is
//! written so that a crash or power loss mid-stream is recovered on the next launch.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::app::{Event, send_event};
use crate::{locale, logf};

const HBCHANNEL_CONFIG_URI: &str = "luna://org.webosbrew.hbchannel.service/getConfiguration";
const HBCHANNEL_EXEC_URI: &str = "luna://org.webosbrew.hbchannel.service/exec";
const SETTINGS_GET_URI: &str = "luna://com.webos.settingsservice/getSystemSettings";
const SETTINGS_SET_URI: &str = "luna://com.webos.settingsservice/setSystemSettings";
const RESTORE_FILE_NAME: &str = "game_mode_restore.json";
const MAX_TOKEN_LEN: usize = 64;

/// Image-processing subkeys to disable inside Game picture mode. Read first so TVs that do not
/// expose a given key (e.g. `truMotionMode` on webOS 6 or `motionProOLED` on LCD panels) are
/// untouched, and any key already `"off"` is skipped.
const LOW_LATENCY_OFF_KEYS: &[&str] = &[
    "truMotionMode",
    "motionProOLED",
    "motionPro",
    "noiseReduction",
    "mpegNoiseReduction",
    "smoothGradation",
    "realCinema",
];

const GAME_SOUND_MODE: &str = "game";
const OFF_VALUE: &str = "off";

/// Poll cadence while waiting for webOS `settingsservice` to switch active `dynamicRange`
/// after `NDL_DirectVideoSetHDRInfo` or `NDL_DirectMediaUnload`.
const RANGE_POLL_INTERVAL: Duration = Duration::from_millis(150);
const HDR_WAIT_ATTEMPTS: usize = 12;
const RESTORE_WAIT_ATTEMPTS: usize = 15;
const SYNC_RESTORE_WAIT_ATTEMPTS: usize = 10;

static ROOT_AVAILABLE: AtomicBool = AtomicBool::new(false);

/// Whether Homebrew Channel reported root access on this TV during startup probing.
pub fn available() -> bool {
    ROOT_AVAILABLE.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsMethod {
    Get,
    Set,
}

impl SettingsMethod {
    fn uri(self) -> &'static str {
        match self {
            Self::Get => SETTINGS_GET_URI,
            Self::Set => SETTINGS_SET_URI,
        }
    }
}

/// Picture settings saved for one `dynamicRange` (`"sdr"`, `"hdr"`, `"dolbyHdr"`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SavedPicture {
    /// Original `pictureMode` before switching to `target_picture_mode`, if it differed.
    picture_mode: Option<String>,
    /// Target game `pictureMode` in which `subkeys` were disabled (e.g. `"game"` or `"hdrGame"`).
    target_picture_mode: String,
    /// Only subkeys whose value differed from `"off"` inside `target_picture_mode`, mapped to
    /// their original values.
    subkeys: BTreeMap<String, String>,
}

impl SavedPicture {
    fn is_empty(&self) -> bool {
        self.picture_mode.is_none() && self.subkeys.is_empty()
    }

    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        if let Some(mode) = &self.picture_mode {
            obj.insert("picture_mode".into(), Value::String(mode.clone()));
        }
        obj.insert(
            "target_picture_mode".into(),
            Value::String(self.target_picture_mode.clone()),
        );
        if !self.subkeys.is_empty() {
            let sub: Map<String, Value> = self
                .subkeys
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            obj.insert("subkeys".into(), Value::Object(sub));
        }
        Value::Object(obj)
    }

    fn from_json(val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let target_picture_mode = obj
            .get("target_picture_mode")
            .and_then(Value::as_str)
            .filter(|s| is_safe_token(s))?
            .to_owned();
        let picture_mode = obj
            .get("picture_mode")
            .and_then(Value::as_str)
            .filter(|s| is_safe_token(s))
            .map(str::to_owned);
        let mut subkeys = BTreeMap::new();
        if let Some(sub) = obj.get("subkeys").and_then(Value::as_object) {
            for (k, v) in sub {
                if is_safe_token(k)
                    && let Some(vs) = v.as_str().filter(|s| is_safe_token(s))
                {
                    subkeys.insert(k.clone(), vs.to_owned());
                }
            }
        }
        Some(Self {
            picture_mode,
            target_picture_mode,
            subkeys,
        })
    }
}

/// Persisted snapshot of TV settings changed by Nightjar so they can always be restored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SavedProfile {
    picture: BTreeMap<String, SavedPicture>,
    sound_mode: Option<String>,
}

impl SavedProfile {
    fn is_empty(&self) -> bool {
        self.picture.values().all(SavedPicture::is_empty) && self.sound_mode.is_none()
    }

    fn prune_empty(&mut self) {
        self.picture.retain(|_, pic| !pic.is_empty());
    }

    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        if !self.picture.is_empty() {
            let pics: Map<String, Value> = self
                .picture
                .iter()
                .filter(|(_, p)| !p.is_empty())
                .map(|(k, p)| (k.clone(), p.to_json()))
                .collect();
            if !pics.is_empty() {
                obj.insert("picture".into(), Value::Object(pics));
            }
        }
        if let Some(sound) = &self.sound_mode {
            obj.insert("sound_mode".into(), Value::String(sound.clone()));
        }
        Value::Object(obj)
    }

    fn from_json(val: &Value) -> Self {
        let Some(obj) = val.as_object() else {
            return Self::default();
        };
        let mut picture = BTreeMap::new();
        if let Some(pics) = obj.get("picture").and_then(Value::as_object) {
            for (range, pic_val) in pics {
                if is_safe_token(range)
                    && let Some(pic) = SavedPicture::from_json(pic_val)
                    && !pic.is_empty()
                {
                    picture.insert(range.clone(), pic);
                }
            }
        }
        let sound_mode = obj
            .get("sound_mode")
            .and_then(Value::as_str)
            .filter(|s| is_safe_token(s))
            .map(str::to_owned);
        Self {
            picture,
            sound_mode,
        }
    }
}

/// Abstraction over `luna-send-pub` calls to Homebrew Channel, mocked in unit tests.
trait LunaBackend: Send + Sync {
    fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>>;
}

struct WebosLuna;

impl LunaBackend for WebosLuna {
    fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>> {
        locale::ask_webos(uri, request)
    }
}

/// Strictly validates setting keys and values before embedding them in a Luna JSON request.
/// Rejects quotes, whitespace, control characters and shell metacharacters.
fn is_safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Target Game `pictureMode` for the active webOS `dynamicRange` (including ALLM variants that
/// webOS 6+ enters once NDL plays with `isGameMode = true`).
fn target_picture_mode(dynamic_range: &str) -> Option<&'static str> {
    match dynamic_range {
        "sdr" | "sdrALLM" => Some("game"),
        "hdr" | "hdrALLM" => Some("hdrGame"),
        "dolbyHdr" | "dolbyHdrALLM" => Some("dolbyHdrGame"),
        _ => None,
    }
}

fn is_hdr_range(dynamic_range: &str) -> bool {
    matches!(
        dynamic_range,
        "hdr" | "hdrALLM" | "dolbyHdr" | "dolbyHdrALLM"
    )
}

/// Maps `sdrALLM` -> `sdr`, `hdrALLM` -> `hdr`, etc. so subkeys shared by the same
/// `target_picture_mode` can be restored immediately before `media.unload()`.
fn base_dynamic_range(dynamic_range: &str) -> &str {
    dynamic_range.strip_suffix("ALLM").unwrap_or(dynamic_range)
}

/// Parses `luna://org.webosbrew.hbchannel.service/getConfiguration`.
fn parse_hbchannel_root(answer: &[u8]) -> bool {
    let Ok(val) = serde_json::from_slice::<Value>(answer) else {
        return false;
    };
    val.get("returnValue").and_then(Value::as_bool) == Some(true)
        && val.get("root").and_then(Value::as_bool) == Some(true)
}

/// Builds a single validated `luna-send -n 1 ...` shell segment.
fn build_luna_command(method: SettingsMethod, payload: &Value) -> Option<String> {
    let json_arg = serde_json::to_string(payload).ok()?;
    // Every key and value has already been validated by `is_safe_token`; double-check before
    // placing inside single quotes so no shell escape is ever possible.
    if json_arg.contains('\'') || json_arg.contains('\0') || json_arg.contains('\n') {
        return None;
    }
    Some(format!("luna-send -n 1 {} '{}'", method.uri(), json_arg))
}

/// Builds the `hbchannel.service/exec` payload for a validated `com.webos.settingsservice` call.
fn build_exec_request(method: SettingsMethod, payload: &Value) -> Option<String> {
    let command = build_luna_command(method, payload)?;
    serde_json::to_string(&json!({ "command": command })).ok()
}

/// Builds one `hbchannel.service/exec` payload executing several validated `luna-send` commands
/// sequentially so restore completes within webOS's `closeByAppId` shutdown window.
fn build_exec_batch_request(commands: &[String]) -> Option<String> {
    if commands.is_empty() {
        return None;
    }
    let joined = commands.join("; ");
    serde_json::to_string(&json!({ "command": joined })).ok()
}

/// Unwraps `hbchannel.service/exec`'s JSON envelope and returns its trimmed `stdoutString`.
fn parse_exec_stdout_raw(answer: &[u8]) -> Option<String> {
    let outer: Value = serde_json::from_slice(answer).ok()?;
    if outer.get("returnValue").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    outer
        .get("stdoutString")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Unwraps `hbchannel.service/exec`'s JSON envelope and parses `stdoutString` as JSON.
fn parse_exec_stdout(answer: &[u8]) -> Option<Value> {
    let stdout = parse_exec_stdout_raw(answer)?;
    serde_json::from_str(stdout.trim()).ok()
}

fn call_settings(
    backend: &dyn LunaBackend,
    method: SettingsMethod,
    payload: &Value,
) -> Option<Value> {
    let exec_req = build_exec_request(method, payload)?;
    let answer = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req)?;
    parse_exec_stdout(&answer)
}

/// Reads the currently active `dynamicRange` and `pictureMode` from `com.webos.settingsservice`.
fn read_active_picture_mode(backend: &dyn LunaBackend) -> Option<(String, String)> {
    let resp = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "picture", "keys": ["pictureMode"] }),
    )?;
    let range = resp
        .get("dimension")
        .and_then(|d| d.get("dynamicRange"))
        .and_then(Value::as_str)
        .filter(|s| is_safe_token(s))?
        .to_owned();
    let mode = resp
        .get("settings")
        .and_then(|s| s.get("pictureMode"))
        .and_then(Value::as_str)
        .filter(|s| is_safe_token(s))?
        .to_owned();
    Some((range, mode))
}

/// Reads the available low-latency picture subkeys for the currently active `pictureMode`.
/// Note: webOS returns `returnValue: false` alongside `errorKey` for keys absent on a given TV
/// model while still populating `settings` with every valid key, so we inspect `settings` directly.
fn read_picture_subkeys(backend: &dyn LunaBackend) -> BTreeMap<String, String> {
    let Some(resp) = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "picture", "keys": LOW_LATENCY_OFF_KEYS }),
    ) else {
        return BTreeMap::new();
    };
    let Some(obj) = resp.get("settings").and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    let mut found = BTreeMap::new();
    for &key in LOW_LATENCY_OFF_KEYS {
        if let Some(val) = obj
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| is_safe_token(s))
        {
            found.insert(key.to_owned(), val.to_owned());
        }
    }
    found
}

fn read_sound_mode(backend: &dyn LunaBackend) -> Option<String> {
    let resp = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "sound", "keys": ["soundMode"] }),
    )?;
    resp.get("settings")
        .and_then(|s| s.get("soundMode"))
        .and_then(Value::as_str)
        .filter(|s| is_safe_token(s))
        .map(str::to_owned)
}

fn build_set_payload(category: &str, entries: &BTreeMap<String, String>) -> Option<Value> {
    if !is_safe_token(category) || entries.is_empty() {
        return None;
    }
    let mut map = Map::new();
    for (k, v) in entries {
        if !is_safe_token(k) || !is_safe_token(v) {
            return None;
        }
        map.insert(k.clone(), Value::String(v.clone()));
    }
    Some(json!({ "category": category, "settings": Value::Object(map) }))
}

fn write_settings(
    backend: &dyn LunaBackend,
    category: &str,
    entries: &BTreeMap<String, String>,
) -> bool {
    let Some(payload) = build_set_payload(category, entries) else {
        return false;
    };
    let Some(resp) = call_settings(backend, SettingsMethod::Set, &payload) else {
        return false;
    };
    resp.get("returnValue").and_then(Value::as_bool) == Some(true)
}

/// Executes multiple `setSystemSettings` writes in a single `hbchannel.service/exec` call and
/// returns per-command success flags in order.
fn write_settings_batch(
    backend: &dyn LunaBackend,
    writes: &[(&str, BTreeMap<String, String>)],
) -> Vec<bool> {
    let mut commands = Vec::with_capacity(writes.len());
    for (category, entries) in writes {
        let Some(payload) = build_set_payload(category, entries) else {
            return vec![false; writes.len()];
        };
        let Some(cmd) = build_luna_command(SettingsMethod::Set, &payload) else {
            return vec![false; writes.len()];
        };
        commands.push(cmd);
    }
    let Some(exec_req) = build_exec_batch_request(&commands) else {
        return vec![false; writes.len()];
    };
    let Some(answer) = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req) else {
        return vec![false; writes.len()];
    };
    let Some(stdout) = parse_exec_stdout_raw(&answer) else {
        return vec![false; writes.len()];
    };
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    writes
        .iter()
        .enumerate()
        .map(|(idx, _)| {
            lines
                .get(idx)
                .and_then(|line| serde_json::from_str::<Value>(line).ok())
                .and_then(|v| v.get("returnValue").and_then(Value::as_bool))
                == Some(true)
        })
        .collect()
}

fn load_saved_profile(path: &Path) -> SavedProfile {
    let Ok(bytes) = std::fs::read(path) else {
        return SavedProfile::default();
    };
    let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
        return SavedProfile::default();
    };
    let mut profile = SavedProfile::from_json(&val);
    profile.prune_empty();
    profile
}

fn persist_saved_profile(path: &Path, profile: &SavedProfile) {
    if profile.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(data) = serde_json::to_vec_pretty(&profile.to_json()) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &data).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
    if let Err(e) = std::fs::write(path, &data) {
        logf!("game mode: could not save restore snapshot: {e}");
    }
}

struct Core {
    backend: Arc<dyn LunaBackend>,
    restore_path: PathBuf,
    saved: SavedProfile,
    /// `dynamicRange` values already switched during the current stream.
    applied_ranges: BTreeSet<String>,
    /// Sound mode already checked/switched during the current stream.
    applied_sound: bool,
}

impl Core {
    fn new(backend: Arc<dyn LunaBackend>, data_dir: &Path) -> Self {
        let restore_path = data_dir.join(RESTORE_FILE_NAME);
        let saved = load_saved_profile(&restore_path);
        Self {
            backend,
            restore_path,
            saved,
            applied_ranges: BTreeSet::new(),
            applied_sound: false,
        }
    }

    fn persist(&mut self) {
        self.saved.prune_empty();
        persist_saved_profile(&self.restore_path, &self.saved);
    }

    /// Switches the currently active `dynamicRange`'s picture mode + low-latency subkeys and
    /// `soundMode` to Game mode. When `hdr_only` is true, only applies if the active range is HDR.
    /// Returns the active `dynamicRange` observed, if any.
    fn apply_active(&mut self, hdr_only: bool) -> Option<String> {
        let (range, current_mode) = read_active_picture_mode(self.backend.as_ref())?;
        if hdr_only && !is_hdr_range(&range) {
            return Some(range);
        }
        if !self.applied_ranges.contains(&range)
            && let Some(target_mode) = target_picture_mode(&range)
        {
            self.apply_picture_for_range(&range, &current_mode, target_mode);
            self.applied_ranges.insert(range.clone());
        }
        if !self.applied_sound {
            self.apply_sound();
            self.applied_sound = true;
        }
        Some(range)
    }

    fn apply_picture_for_range(&mut self, range: &str, current_mode: &str, target_mode: &str) {
        let mut switched_mode = false;
        if current_mode != target_mode {
            let entry = self
                .saved
                .picture
                .entry(range.to_owned())
                .or_insert_with(|| SavedPicture {
                    picture_mode: None,
                    target_picture_mode: target_mode.to_owned(),
                    subkeys: BTreeMap::new(),
                });
            // Keep an earlier saved mode if one already existed (e.g. from a crashed session).
            if entry.picture_mode.is_none() {
                entry.picture_mode = Some(current_mode.to_owned());
            }
            entry.target_picture_mode = target_mode.to_owned();
            self.persist();

            let mut req = BTreeMap::new();
            req.insert("pictureMode".to_owned(), target_mode.to_owned());
            if write_settings(self.backend.as_ref(), "picture", &req) {
                logf!("game mode: switched {range} pictureMode {current_mode} -> {target_mode}");
                switched_mode = true;
            } else {
                logf!("game mode: could not switch {range} pictureMode to {target_mode}");
                if let Some(saved) = self.saved.picture.get_mut(range)
                    && saved.picture_mode.as_deref() == Some(current_mode)
                {
                    saved.picture_mode = None;
                }
                self.persist();
                return;
            }
        }

        // Read subkeys AFTER switching into `target_mode` because webOS scopes clarity/motion
        // subkeys per `pictureMode`.
        let subkeys = read_picture_subkeys(self.backend.as_ref());
        let to_disable: BTreeMap<String, String> = subkeys
            .into_iter()
            .filter(|(_, value)| value != OFF_VALUE)
            .collect();
        if to_disable.is_empty() {
            if !switched_mode {
                logf!("game mode: {range} already in {target_mode} with low-latency settings");
            }
            return;
        }

        {
            let entry = self
                .saved
                .picture
                .entry(range.to_owned())
                .or_insert_with(|| SavedPicture {
                    picture_mode: None,
                    target_picture_mode: target_mode.to_owned(),
                    subkeys: BTreeMap::new(),
                });
            entry.target_picture_mode = target_mode.to_owned();
            for (k, orig) in &to_disable {
                entry.subkeys.entry(k.clone()).or_insert_with(|| orig.clone());
            }
        }
        self.persist();

        let off_req: BTreeMap<String, String> = to_disable
            .keys()
            .map(|k| (k.clone(), OFF_VALUE.to_owned()))
            .collect();
        if write_settings(self.backend.as_ref(), "picture", &off_req) {
            let keys: Vec<&str> = to_disable.keys().map(String::as_str).collect();
            logf!("game mode: disabled {range} picture processing: {}", keys.join(", "));
        } else {
            logf!("game mode: could not disable {range} picture processing subkeys");
            if let Some(saved) = self.saved.picture.get_mut(range) {
                for k in to_disable.keys() {
                    saved.subkeys.remove(k);
                }
            }
            self.persist();
        }
    }

    fn apply_sound(&mut self) {
        let Some(current) = read_sound_mode(self.backend.as_ref()) else {
            return;
        };
        if current == GAME_SOUND_MODE {
            return;
        }
        if self.saved.sound_mode.is_none() {
            self.saved.sound_mode = Some(current.clone());
        }
        self.persist();

        let mut req = BTreeMap::new();
        req.insert("soundMode".to_owned(), GAME_SOUND_MODE.to_owned());
        if write_settings(self.backend.as_ref(), "sound", &req) {
            logf!("game mode: switched soundMode {current} -> {GAME_SOUND_MODE}");
        } else {
            logf!("game mode: could not switch soundMode to {GAME_SOUND_MODE}");
            if self.saved.sound_mode.as_deref() == Some(current.as_str()) {
                self.saved.sound_mode = None;
            }
            self.persist();
        }
    }

    /// Restores any saved picture entry matching the TV's currently active `dynamicRange`, plus
    /// `soundMode`, in a single batched root exec call. Leaves `picture_mode` entries for inactive
    /// `dynamicRange` values intact for a follow-up pass after NDL unloads.
    fn restore_matching_active(&mut self) -> bool {
        self.applied_ranges.clear();
        self.applied_sound = false;
        if self.saved.is_empty() {
            return false;
        }

        enum Step {
            Subkeys(String),
            PictureMode(String, String),
            SoundMode(String),
        }

        let mut writes: Vec<(&str, BTreeMap<String, String>)> = Vec::new();
        let mut steps: Vec<Step> = Vec::new();
        let mut clear_external_subkeys: Vec<String> = Vec::new();

        if !self.saved.picture.is_empty()
            && let Some((active_range, active_mode)) = read_active_picture_mode(self.backend.as_ref())
        {
            let active_base = base_dynamic_range(&active_range);
            // Subkeys are scoped by `pictureMode` (shared across e.g. `sdr` and `sdrALLM`), so
            // restore them as soon as the TV is in the matching `target_picture_mode`.
            let subkey_ranges: Vec<String> = self
                .saved
                .picture
                .iter()
                .filter(|(range, pic)| {
                    !pic.subkeys.is_empty() && base_dynamic_range(range) == active_base
                })
                .map(|(range, _)| range.clone())
                .collect();
            for range in subkey_ranges {
                if let Some(saved_pic) = self.saved.picture.get(&range) {
                    if active_mode == saved_pic.target_picture_mode {
                        writes.push(("picture", saved_pic.subkeys.clone()));
                        steps.push(Step::Subkeys(range));
                    } else {
                        logf!(
                            "game mode: {range} pictureMode changed externally to {active_mode}; skipping subkey restore"
                        );
                        clear_external_subkeys.push(range);
                    }
                }
            }

            // `pictureMode` itself is validated by webOS against the exact active `dynamicRange`.
            if let Some(saved_pic) = self.saved.picture.get(&active_range)
                && let Some(orig_mode) = &saved_pic.picture_mode
            {
                let mut req = BTreeMap::new();
                req.insert("pictureMode".to_owned(), orig_mode.clone());
                writes.push(("picture", req));
                steps.push(Step::PictureMode(active_range, orig_mode.clone()));
            }
        }

        if let Some(orig_sound) = self.saved.sound_mode.clone() {
            let mut req = BTreeMap::new();
            req.insert("soundMode".to_owned(), orig_sound.clone());
            writes.push(("sound", req));
            steps.push(Step::SoundMode(orig_sound));
        }

        for range in clear_external_subkeys {
            if let Some(pic) = self.saved.picture.get_mut(&range) {
                pic.subkeys.clear();
            }
        }

        if !writes.is_empty() {
            let results = write_settings_batch(self.backend.as_ref(), &writes);
            for (step, ok) in steps.into_iter().zip(results) {
                match step {
                    Step::Subkeys(range) => {
                        if ok {
                            logf!("game mode: restored {range} picture processing subkeys");
                            if let Some(pic) = self.saved.picture.get_mut(&range) {
                                pic.subkeys.clear();
                            }
                        } else {
                            logf!("game mode: could not restore {range} picture subkeys");
                        }
                    }
                    Step::PictureMode(range, orig_mode) => {
                        if ok {
                            logf!("game mode: restored {range} pictureMode -> {orig_mode}");
                            if let Some(pic) = self.saved.picture.get_mut(&range) {
                                pic.picture_mode = None;
                            }
                        } else {
                            logf!(
                                "game mode: could not restore {range} pictureMode -> {orig_mode}"
                            );
                        }
                    }
                    Step::SoundMode(orig_sound) => {
                        if ok {
                            logf!("game mode: restored soundMode -> {orig_sound}");
                            self.saved.sound_mode = None;
                        } else {
                            logf!("game mode: could not restore soundMode -> {orig_sound}");
                        }
                    }
                }
            }
        }

        self.persist();
        !self.saved.is_empty()
    }
}

/// Manages optional rooted LG webOS Game Mode switching and crash-safe restoration across a
/// Nightjar session.
pub struct GameMode {
    core: Arc<Mutex<Core>>,
    generation: Arc<AtomicU64>,
    has_active_or_saved: Arc<AtomicBool>,
}

impl GameMode {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_backend(Arc::new(WebosLuna), data_dir)
    }

    fn with_backend(backend: Arc<dyn LunaBackend>, data_dir: &Path) -> Self {
        let core = Core::new(backend, data_dir);
        let has_saved = !core.saved.is_empty();
        Self {
            core: Arc::new(Mutex::new(core)),
            generation: Arc::new(AtomicU64::new(0)),
            has_active_or_saved: Arc::new(AtomicBool::new(has_saved)),
        }
    }

    /// Probes Homebrew Channel for root access on a background worker and restores any stale
    /// snapshot left behind by a crashed stream.
    pub fn start_probe(&self, events: &Sender<Event>) {
        let core = Arc::clone(&self.core);
        let has_work = Arc::clone(&self.has_active_or_saved);
        let events = events.clone();
        let _ = std::thread::Builder::new()
            .name("game-mode-probe".into())
            .spawn(move || {
                let rooted = {
                    let backend = {
                        let Ok(guard) = core.lock() else {
                            return;
                        };
                        Arc::clone(&guard.backend)
                    };
                    backend
                        .ask_public(HBCHANNEL_CONFIG_URI, "{}")
                        .is_some_and(|bytes| parse_hbchannel_root(&bytes))
                };
                ROOT_AVAILABLE.store(rooted, Ordering::Release);
                if rooted {
                    logf!("game mode: Homebrew Channel root available");
                    if let Ok(mut guard) = core.lock()
                        && !guard.saved.is_empty()
                    {
                        logf!("game mode: restoring TV settings from previous session");
                        let remaining = guard.restore_matching_active();
                        has_work.store(remaining, Ordering::Release);
                    }
                }
                send_event(&events, Event::GameModeProbed);
            });
    }

    /// Applies low-latency Game picture and sound settings when a stream starts.
    pub fn stream_started(&self, enabled: bool, expect_hdr: bool) {
        if !enabled || !available() {
            return;
        }
        let epoch = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.has_active_or_saved.store(true, Ordering::Release);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let _ = std::thread::Builder::new()
            .name("game-mode-apply".into())
            .spawn(move || {
                if generation.load(Ordering::Acquire) != epoch {
                    return;
                }
                let Ok(mut guard) = core.lock() else {
                    return;
                };
                if generation.load(Ordering::Acquire) != epoch {
                    return;
                }
                let observed = guard.apply_active(false);
                drop(guard);
                if expect_hdr && !observed.as_deref().is_some_and(is_hdr_range) {
                    wait_and_apply_hdr(core, generation, epoch);
                }
            });
    }

    /// Applies HDR Game Mode once NDL activates HDR during an already-running stream.
    pub fn hdr_activated(&self, enabled: bool) {
        if !enabled || !available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        self.has_active_or_saved.store(true, Ordering::Release);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let _ = std::thread::Builder::new()
            .name("game-mode-hdr".into())
            .spawn(move || {
                wait_and_apply_hdr(core, generation, epoch);
            });
    }

    /// Cancels any pending apply work and restores the active `dynamicRange` + `soundMode`
    /// synchronously BEFORE NDL unloads (so HDR picture modes are restored while HDR is active).
    pub fn restore_before_unload(&self) {
        if !self.has_active_or_saved.load(Ordering::Acquire) || !available() {
            return;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.core.lock() {
            let remaining = guard.restore_matching_active();
            self.has_active_or_saved.store(remaining, Ordering::Release);
        }
    }

    /// After NDL unloads (returning an HDR stream back to SDR), restores any remaining saved
    /// range (e.g. SDR picture mode saved before the stream upgraded to HDR) on a background
    /// thread.
    pub fn restore_remaining_after_unload(&self) {
        if !self.has_active_or_saved.load(Ordering::Acquire) || !available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let has_work = Arc::clone(&self.has_active_or_saved);
        let _ = std::thread::Builder::new()
            .name("game-mode-restore".into())
            .spawn(move || {
                poll_restore_remaining(
                    &core,
                    &generation,
                    epoch,
                    &has_work,
                    RESTORE_WAIT_ATTEMPTS,
                    RANGE_POLL_INTERVAL,
                );
            });
    }

    /// Synchronous variant of [`Self::restore_remaining_after_unload`] for clean app shutdown.
    pub fn restore_remaining_sync(&self) {
        if !self.has_active_or_saved.load(Ordering::Acquire) || !available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        poll_restore_remaining(
            &self.core,
            &self.generation,
            epoch,
            &self.has_active_or_saved,
            SYNC_RESTORE_WAIT_ATTEMPTS,
            RANGE_POLL_INTERVAL,
        );
    }
}

fn wait_and_apply_hdr(core: Arc<Mutex<Core>>, generation: Arc<AtomicU64>, epoch: u64) {
    for _ in 0..HDR_WAIT_ATTEMPTS {
        if generation.load(Ordering::Acquire) != epoch {
            return;
        }
        let done = {
            let Ok(mut guard) = core.lock() else {
                return;
            };
            if generation.load(Ordering::Acquire) != epoch {
                return;
            }
            if guard.applied_ranges.iter().any(|r| is_hdr_range(r)) {
                true
            } else {
                guard.apply_active(true).as_deref().is_some_and(is_hdr_range)
            }
        };
        if done {
            return;
        }
        std::thread::sleep(RANGE_POLL_INTERVAL);
    }
}

fn poll_restore_remaining(
    core: &Mutex<Core>,
    generation: &AtomicU64,
    epoch: u64,
    has_work: &AtomicBool,
    attempts: usize,
    pause: Duration,
) {
    for _ in 0..attempts {
        if generation.load(Ordering::Acquire) != epoch {
            return;
        }
        let remaining = {
            let Ok(mut guard) = core.lock() else {
                return;
            };
            if generation.load(Ordering::Acquire) != epoch {
                return;
            }
            guard.restore_matching_active()
        };
        has_work.store(remaining, Ordering::Release);
        if !remaining {
            return;
        }
        std::thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    struct FakeTv {
        rooted: bool,
        active_range: String,
        picture_modes: BTreeMap<String, String>,
        /// `(pictureMode, key) -> value`
        picture_subkeys: BTreeMap<(String, String), String>,
        sound_mode: String,
        reject_picture_set: bool,
        set_calls: Vec<(String, Map<String, Value>)>,
    }

    impl FakeTv {
        fn new() -> Self {
            let mut picture_modes = BTreeMap::new();
            picture_modes.insert("sdr".into(), "cinema".into());
            picture_modes.insert("sdrALLM".into(), "game".into());
            picture_modes.insert("hdr".into(), "hdrFilmMaker".into());
            picture_modes.insert("hdrALLM".into(), "hdrGame".into());

            let mut picture_subkeys = BTreeMap::new();
            for mode in ["cinema", "game", "hdrFilmMaker", "hdrGame"] {
                for key in [
                    "noiseReduction",
                    "mpegNoiseReduction",
                    "smoothGradation",
                    "motionPro",
                    "motionProOLED",
                    "realCinema",
                ] {
                    picture_subkeys.insert((mode.into(), key.into()), "off".into());
                }
            }
            // Simulate non-off processing inside both game and hdrGame modes.
            picture_subkeys.insert(("game".into(), "noiseReduction".into()), "low".into());
            picture_subkeys.insert(("game".into(), "motionProOLED".into()), "medium".into());
            picture_subkeys.insert(("hdrGame".into(), "smoothGradation".into()), "low".into());

            Self {
                rooted: true,
                active_range: "sdr".into(),
                picture_modes,
                picture_subkeys,
                sound_mode: "standard".into(),
                reject_picture_set: false,
                set_calls: Vec::new(),
            }
        }

        fn active_picture_mode(&self) -> String {
            self.picture_modes
                .get(&self.active_range)
                .cloned()
                .unwrap_or_else(|| "normal".into())
        }

        fn handle_settings_get(&self, req: &Value) -> Value {
            let cat = req.get("category").and_then(Value::as_str).unwrap_or("");
            let keys: Vec<&str> = req
                .get("keys")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            match cat {
                "picture" => {
                    let mode = self.active_picture_mode();
                    let mut out = Map::new();
                    let mut err = Vec::new();
                    for key in keys {
                        if key == "pictureMode" {
                            out.insert("pictureMode".into(), Value::String(mode.clone()));
                        } else if let Some(val) =
                            self.picture_subkeys.get(&(mode.clone(), key.into()))
                        {
                            out.insert(key.into(), Value::String(val.clone()));
                        } else {
                            err.push(Value::String(key.into()));
                        }
                    }
                    json!({
                        "dimension": {
                            "input": "default",
                            "_3dStatus": "2d",
                            "dynamicRange": self.active_range,
                            "pictureMode": mode,
                        },
                        "category": "picture",
                        "settings": Value::Object(out),
                        "errorKey": err,
                        "returnValue": err.is_empty(),
                    })
                }
                "sound" => json!({
                    "dimension": { "input": "default" },
                    "category": "sound",
                    "settings": { "soundMode": self.sound_mode },
                    "returnValue": true,
                }),
                _ => json!({ "returnValue": false }),
            }
        }

        fn handle_settings_set(&mut self, req: &Value) -> Value {
            let cat = req.get("category").and_then(Value::as_str).unwrap_or("");
            let Some(settings) = req.get("settings").and_then(Value::as_object) else {
                return json!({ "returnValue": false });
            };
            self.set_calls.push((cat.to_owned(), settings.clone()));
            match cat {
                "picture" => {
                    if self.reject_picture_set {
                        return json!({ "returnValue": false, "errorText": "Denied" });
                    }
                    if let Some(pm) = settings.get("pictureMode").and_then(Value::as_str) {
                        // Mirror real webOS validation: HDR modes only accepted while active_range is HDR.
                        let valid = match self.active_range.as_str() {
                            "sdr" | "sdrALLM" => !pm.starts_with("hdr") && !pm.starts_with("dolby"),
                            "hdr" | "hdrALLM" => pm.starts_with("hdr"),
                            "dolbyHdr" | "dolbyHdrALLM" => pm.starts_with("dolby"),
                            _ => false,
                        };
                        if !valid {
                            return json!({
                                "returnValue": false,
                                "errorKey": ["pictureMode"],
                                "errorText": "There is No matched extended item: pictureMode",
                            });
                        }
                        self.picture_modes
                            .insert(self.active_range.clone(), pm.to_owned());
                    }
                    let active_mode = self.active_picture_mode();
                    for (k, v) in settings {
                        if k == "pictureMode" {
                            continue;
                        }
                        if let Some(vs) = v.as_str() {
                            self.picture_subkeys
                                .insert((active_mode.clone(), k.clone()), vs.to_owned());
                        }
                    }
                    json!({ "returnValue": true })
                }
                "sound" => {
                    if let Some(sm) = settings.get("soundMode").and_then(Value::as_str) {
                        self.sound_mode = sm.to_owned();
                    }
                    json!({ "returnValue": true })
                }
                _ => json!({ "returnValue": false }),
            }
        }
    }

    struct MockBackend(Arc<StdMutex<FakeTv>>);

    impl LunaBackend for MockBackend {
        fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>> {
            let mut tv = self.0.lock().unwrap();
            match uri {
                HBCHANNEL_CONFIG_URI => {
                    let body = json!({
                        "returnValue": true,
                        "root": tv.rooted,
                    });
                    Some(serde_json::to_vec(&body).unwrap())
                }
                HBCHANNEL_EXEC_URI => {
                    if !tv.rooted {
                        return Some(
                            serde_json::to_vec(&json!({ "returnValue": false })).unwrap(),
                        );
                    }
                    let outer: Value = serde_json::from_str(request).ok()?;
                    let full_cmd = outer.get("command")?.as_str()?;
                    let mut stdout_lines = Vec::new();
                    for cmd in full_cmd.split("; ") {
                        let (method, json_part) = if let Some(rest) =
                            cmd.strip_prefix(&format!("luna-send -n 1 {SETTINGS_GET_URI} '"))
                        {
                            (SettingsMethod::Get, rest.strip_suffix('\'')?)
                        } else if let Some(rest) =
                            cmd.strip_prefix(&format!("luna-send -n 1 {SETTINGS_SET_URI} '"))
                        {
                            (SettingsMethod::Set, rest.strip_suffix('\'')?)
                        } else {
                            panic!("unexpected exec command: {cmd}");
                        };
                        let inner_req: Value = serde_json::from_str(json_part).ok()?;
                        let inner_resp = match method {
                            SettingsMethod::Get => tv.handle_settings_get(&inner_req),
                            SettingsMethod::Set => tv.handle_settings_set(&inner_req),
                        };
                        stdout_lines.push(inner_resp.to_string());
                    }
                    let wrapped = json!({
                        "returnValue": true,
                        "stdoutString": format!("{}\n", stdout_lines.join("\n")),
                        "stderrString": "",
                    });
                    Some(serde_json::to_vec(&wrapped).unwrap())
                }
                _ => None,
            }
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-game-mode-test-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_hbchannel_root_status() {
        assert!(parse_hbchannel_root(
            br#"{"returnValue":true,"root":true,"sshdEnabled":true}"#
        ));
        assert!(!parse_hbchannel_root(
            br#"{"returnValue":true,"root":false}"#
        ));
        assert!(!parse_hbchannel_root(
            br#"{"returnValue":false,"root":true}"#
        ));
        assert!(!parse_hbchannel_root(b"not json"));
    }

    #[test]
    fn rejects_unsafe_tokens_and_shell_metacharacters() {
        for good in ["game", "hdrGame", "motionProOLED", "external_arc", "off"] {
            assert!(is_safe_token(good), "{good}");
        }
        for bad in [
            "",
            "game'; rm -rf /",
            "game mode",
            "$(id)",
            "`id`",
            "a\nb",
            "a\"b",
            &"a".repeat(MAX_TOKEN_LEN + 1),
        ] {
            assert!(!is_safe_token(bad), "{bad}");
        }
        assert!(
            build_exec_request(
                SettingsMethod::Set,
                &json!({ "category": "picture", "settings": { "pictureMode": "bad'quote" } })
            )
            .is_none()
        );
    }

    #[test]
    fn sdr_stream_switches_and_restores_in_safe_order() {
        let dir = temp_dir("sdr");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
        {
            let tv = tv.lock().unwrap();
            assert_eq!(tv.picture_modes["sdr"], "game");
            assert_eq!(tv.picture_subkeys[&("game".into(), "noiseReduction".into())], "off");
            assert_eq!(tv.picture_subkeys[&("game".into(), "motionProOLED".into())], "off");
            assert_eq!(tv.sound_mode, "game");
        }
        assert!(dir.join(RESTORE_FILE_NAME).exists());

        // Restore must put game's subkeys back BEFORE switching pictureMode back to cinema.
        assert!(!core.restore_matching_active());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(tv.picture_subkeys[&("game".into(), "noiseReduction".into())], "low");
        assert_eq!(tv.picture_subkeys[&("game".into(), "motionProOLED".into())], "medium");
        assert_eq!(tv.sound_mode, "standard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn already_optimal_tv_writes_nothing_and_leaves_no_snapshot() {
        let dir = temp_dir("noop");
        let mut state = FakeTv::new();
        state.picture_modes.insert("sdr".into(), "game".into());
        state
            .picture_subkeys
            .insert(("game".into(), "noiseReduction".into()), "off".into());
        state
            .picture_subkeys
            .insert(("game".into(), "motionProOLED".into()), "off".into());
        state.sound_mode = "game".into();
        let tv = Arc::new(StdMutex::new(state));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
        assert!(tv.lock().unwrap().set_calls.is_empty());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hdr_upgrade_uses_two_phase_restore_across_unload() {
        let dir = temp_dir("hdr");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        // Stream starts in SDR -> switches SDR cinema -> game + sound standard -> game.
        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));

        // NDL activates HDR -> active_range becomes hdr, switches hdrFilmMaker -> hdrGame + off.
        tv.lock().unwrap().active_range = "hdr".into();
        assert_eq!(core.apply_active(true).as_deref(), Some("hdr"));
        {
            let tv = tv.lock().unwrap();
            assert_eq!(tv.picture_modes["hdr"], "hdrGame");
            assert_eq!(
                tv.picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
                "off"
            );
        }

        // Phase 1 (before NDL unload, still in HDR): restores HDR + sound, keeps SDR snapshot.
        assert!(core.restore_matching_active());
        assert!(dir.join(RESTORE_FILE_NAME).exists());
        {
            let tv = tv.lock().unwrap();
            assert_eq!(tv.picture_modes["hdr"], "hdrFilmMaker");
            assert_eq!(
                tv.picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
                "low"
            );
            assert_eq!(tv.sound_mode, "standard");
            assert_eq!(tv.picture_modes["sdr"], "game");
        }

        // Phase 2 (after NDL unload, TV back in SDR): restores SDR and removes snapshot.
        tv.lock().unwrap().active_range = "sdr".into();
        assert!(!core.restore_matching_active());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(tv.picture_subkeys[&("game".into(), "noiseReduction".into())], "low");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_recovery_restores_persisted_snapshot_on_next_launch() {
        let dir = temp_dir("crash");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));

        // First run switches to game mode and "crashes" (drops without restoring).
        {
            let mut first = Core::new(Arc::clone(&backend), &dir);
            first.apply_active(false);
        }
        assert!(dir.join(RESTORE_FILE_NAME).exists());
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "game");

        // Next launch loads snapshot from disk and restores SDR + sound.
        let mut recovered = Core::new(backend, &dir);
        assert!(!recovered.saved.is_empty());
        assert!(!recovered.restore_matching_active());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(tv.sound_mode, "standard");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejected_picture_mode_write_leaves_no_stale_picture_snapshot() {
        let dir = temp_dir("reject");
        let mut state = FakeTv::new();
        state.reject_picture_set = true;
        state.sound_mode = "game".into();
        let tv = Arc::new(StdMutex::new(state));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
        assert!(core.saved.is_empty());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allm_transition_restores_shared_subkeys_before_unload_and_sdr_mode_after() {
        let dir = temp_dir("allm");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        // Stream starts before first frame while TV is still in sdr -> switches sdr cinema -> game.
        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
        // First decoded frame triggers NDL ALLM -> webOS switches active_range to sdrALLM.
        tv.lock().unwrap().active_range = "sdrALLM".into();

        // Phase 1 (before unload, TV in sdrALLM): restores shared `game` subkeys + soundMode,
        // keeping only `sdr` pictureMode for after unload.
        assert!(core.restore_matching_active());
        {
            let tv = tv.lock().unwrap();
            assert_eq!(tv.picture_subkeys[&("game".into(), "noiseReduction".into())], "low");
            assert_eq!(tv.picture_subkeys[&("game".into(), "motionProOLED".into())], "medium");
            assert_eq!(tv.sound_mode, "standard");
        }
        assert!(core.saved.sound_mode.is_none());
        assert!(core.saved.picture["sdr"].subkeys.is_empty());
        assert_eq!(core.saved.picture["sdr"].picture_mode.as_deref(), Some("cinema"));

        // Phase 2 (after unload, TV returns to sdr): restores `sdr` pictureMode -> cinema and deletes file.
        tv.lock().unwrap().active_range = "sdr".into();
        assert!(!core.restore_matching_active());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "cinema");

        // Also verify hdrALLM disables hdrGame subkeys and restores them cleanly in one pass.
        tv.lock().unwrap().active_range = "hdrALLM".into();
        assert_eq!(core.apply_active(true).as_deref(), Some("hdrALLM"));
        assert_eq!(
            tv.lock().unwrap().picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
            "off"
        );
        assert!(!core.restore_matching_active());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        assert_eq!(
            tv.lock().unwrap().picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
            "low"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
