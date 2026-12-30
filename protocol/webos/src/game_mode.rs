//! Optional low-latency picture and sound profile switching on rooted LG webOS TVs.
//!
//! LG's `com.webos.settingsservice` denies unprivileged `luna-send-pub` calls for picture and
//! sound categories. On rooted TVs running the webOS Homebrew Channel, Nightjar checks
//! `luna://org.webosbrew.hbchannel.service/getConfiguration` at startup for `"root": true` and,
//! only when the user opts into **TV game mode**, routes `com.webos.settingsservice` reads and
//! writes through `luna://org.webosbrew.hbchannel.service/exec`.
//!
//! Original values are durably persisted to `<data_dir>/game_mode_restore.json` (temp file +
//! fsync + atomic rename + parent dir fsync) BEFORE each TV setting is changed, and any change
//! is aborted if persistence fails. Every batch reply is tagged per command so a missing reply
//! cannot shift results onto other settings, timeouts trigger readback instead of dropping saved
//! originals, manual user changes are preserved, and shutdown waits are strictly bounded.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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

/// Default timeout for a single background Luna call.
const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// Poll cadence while waiting for webOS `settingsservice` to switch active `dynamicRange`
/// after `NDL_DirectVideoSetHDRInfo` or `NDL_DirectMediaUnload`.
const RANGE_POLL_INTERVAL: Duration = Duration::from_millis(150);
const HDR_WAIT_ATTEMPTS: usize = 12;
const RESTORE_WAIT_ATTEMPTS: usize = 15;
const SYNC_RESTORE_WAIT_ATTEMPTS: usize = 10;

/// Strict wall-clock budgets for synchronous exit paths (covering both worker lock acquisition
/// and Luna IPC so shutdown never hangs).
const EXIT_BEFORE_UNLOAD_BUDGET: Duration = Duration::from_millis(1200);
const EXIT_AFTER_UNLOAD_BUDGET: Duration = Duration::from_millis(1500);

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

/// Result of a single `setSystemSettings` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WriteOutcome {
    /// `settingsservice` explicitly returned `returnValue: true`.
    Applied,
    /// `settingsservice` explicitly returned `returnValue: false`.
    Rejected,
    /// Reply timed out, was truncated, or failed to parse: the TV may still have applied it.
    Unknown,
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
    /// True only when written by an active session with **TV game mode** enabled. Older or
    /// externally created files without this marker are never auto-written on startup; recovery is
    /// offered explicitly instead.
    from_enabled_session: bool,
    picture: BTreeMap<String, SavedPicture>,
    sound_mode: Option<String>,
}

impl SavedProfile {
    fn is_empty(&self) -> bool {
        self.picture.values().all(SavedPicture::is_empty) && self.sound_mode.is_none()
    }

    fn prune_empty(&mut self) {
        self.picture.retain(|_, pic| !pic.is_empty());
        if self.is_empty() {
            self.from_enabled_session = false;
        }
    }

    fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert(
            "from_enabled_session".into(),
            Value::Bool(self.from_enabled_session),
        );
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
        let from_enabled_session = obj
            .get("from_enabled_session")
            .and_then(Value::as_bool)
            .unwrap_or(false);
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
            from_enabled_session,
            picture,
            sound_mode,
        }
    }
}

/// Abstraction over `luna-send-pub` calls to Homebrew Channel, mocked in unit tests.
trait LunaBackend: Send + Sync {
    fn ask_public(&self, uri: &str, request: &str, timeout: Duration) -> Option<Vec<u8>>;
}

struct WebosLuna;

impl LunaBackend for WebosLuna {
    fn ask_public(&self, uri: &str, request: &str, timeout: Duration) -> Option<Vec<u8>> {
        locale::ask_webos_timeout(uri, request, timeout)
    }
}

fn call_timeout(deadline: Option<Instant>) -> Option<Duration> {
    match deadline {
        Some(limit) => {
            let rem = limit.saturating_duration_since(Instant::now());
            (!rem.is_zero()).then(|| rem.min(DEFAULT_CALL_TIMEOUT))
        }
        None => Some(DEFAULT_CALL_TIMEOUT),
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

fn batch_begin_tag(idx: usize) -> String {
    format!("__NJGM_B_{idx}__")
}

fn batch_end_tag(idx: usize) -> String {
    format!("__NJGM_E_{idx}__")
}

/// Builds one `hbchannel.service/exec` payload executing several validated `luna-send` commands
/// sequentially with explicit begin/end markers around each command's output so a missing or
/// multi-line reply never shifts later responses onto the wrong setting.
fn build_tagged_batch_request(commands: &[String]) -> Option<String> {
    if commands.is_empty() {
        return None;
    }
    let wrapped: Vec<String> = commands
        .iter()
        .enumerate()
        .map(|(idx, cmd)| {
            let begin = batch_begin_tag(idx);
            let end = batch_end_tag(idx);
            format!("printf '{begin}\\n'; {cmd}; printf '\\n{end}\\n'")
        })
        .collect();
    let joined = wrapped.join("; ");
    serde_json::to_string(&json!({ "command": joined })).ok()
}

/// Extracts each tagged command's output independently from a batched `stdoutString`.
fn split_tagged_batch_stdout(stdout: &str, count: usize) -> Vec<Option<&str>> {
    let mut results = Vec::with_capacity(count);
    let mut cursor = 0usize;
    for idx in 0..count {
        let begin = batch_begin_tag(idx);
        let end = batch_end_tag(idx);
        let Some(rel_b) = stdout[cursor..].find(&begin) else {
            results.push(None);
            continue;
        };
        let after_b = cursor + rel_b + begin.len();
        let Some(rel_e) = stdout[after_b..].find(&end) else {
            results.push(None);
            continue;
        };
        let slice = stdout[after_b..after_b + rel_e].trim();
        cursor = after_b + rel_e + end.len();
        results.push(Some(slice));
    }
    results
}

/// Unwraps `hbchannel.service/exec`'s JSON envelope and returns its raw `stdoutString`.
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

fn parse_write_outcome(slice: &str) -> WriteOutcome {
    let Ok(val) = serde_json::from_str::<Value>(slice.trim()) else {
        return WriteOutcome::Unknown;
    };
    match val.get("returnValue").and_then(Value::as_bool) {
        Some(true) => WriteOutcome::Applied,
        Some(false) => WriteOutcome::Rejected,
        None => WriteOutcome::Unknown,
    }
}

fn call_settings(
    backend: &dyn LunaBackend,
    method: SettingsMethod,
    payload: &Value,
    deadline: Option<Instant>,
) -> Option<Value> {
    let timeout = call_timeout(deadline)?;
    let exec_req = build_exec_request(method, payload)?;
    let answer = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req, timeout)?;
    parse_exec_stdout(&answer)
}

fn parse_active_picture_mode(resp: &Value) -> Option<(String, String)> {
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

fn parse_picture_subkeys(resp: &Value) -> Option<BTreeMap<String, String>> {
    let obj = resp.get("settings").and_then(Value::as_object)?;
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
    Some(found)
}

fn parse_sound_mode(resp: &Value) -> Option<String> {
    resp.get("settings")
        .and_then(|s| s.get("soundMode"))
        .and_then(Value::as_str)
        .filter(|s| is_safe_token(s))
        .map(str::to_owned)
}

/// Reads the currently active `dynamicRange` and `pictureMode` from `com.webos.settingsservice`.
fn read_active_picture_mode(
    backend: &dyn LunaBackend,
    deadline: Option<Instant>,
) -> Option<(String, String)> {
    let resp = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "picture", "keys": ["pictureMode"] }),
        deadline,
    )?;
    parse_active_picture_mode(&resp)
}

/// Reads the available low-latency picture subkeys for the currently active `pictureMode`.
/// Note: webOS returns `returnValue: false` alongside `errorKey` for keys absent on a given TV
/// model while still populating `settings` with every valid key, so we inspect `settings` directly.
/// Returns `None` when the call timed out or returned malformed output.
fn read_picture_subkeys(
    backend: &dyn LunaBackend,
    deadline: Option<Instant>,
) -> Option<BTreeMap<String, String>> {
    let resp = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "picture", "keys": LOW_LATENCY_OFF_KEYS }),
        deadline,
    )?;
    parse_picture_subkeys(&resp)
}

fn read_sound_mode(backend: &dyn LunaBackend, deadline: Option<Instant>) -> Option<String> {
    let resp = call_settings(
        backend,
        SettingsMethod::Get,
        &json!({ "category": "sound", "keys": ["soundMode"] }),
        deadline,
    )?;
    parse_sound_mode(&resp)
}

#[derive(Default)]
struct TvReadback {
    picture_mode: Option<(String, String)>,
    picture_subkeys: Option<BTreeMap<String, String>>,
    sound_mode: Option<String>,
}

/// Reads active picture mode, low-latency subkeys and sound mode in a single tagged root exec
/// batch so restore checks stay fast and each reply is parsed independently.
fn read_tv_state_batch(
    backend: &dyn LunaBackend,
    need_picture: bool,
    need_subkeys: bool,
    need_sound: bool,
    deadline: Option<Instant>,
) -> TvReadback {
    let mut commands = Vec::new();
    let mut pic_idx = None;
    let mut sub_idx = None;
    let mut snd_idx = None;

    if need_picture
        && let Some(cmd) = build_luna_command(
            SettingsMethod::Get,
            &json!({ "category": "picture", "keys": ["pictureMode"] }),
        )
    {
        pic_idx = Some(commands.len());
        commands.push(cmd);
    }
    if need_subkeys
        && let Some(cmd) = build_luna_command(
            SettingsMethod::Get,
            &json!({ "category": "picture", "keys": LOW_LATENCY_OFF_KEYS }),
        )
    {
        sub_idx = Some(commands.len());
        commands.push(cmd);
    }
    if need_sound
        && let Some(cmd) = build_luna_command(
            SettingsMethod::Get,
            &json!({ "category": "sound", "keys": ["soundMode"] }),
        )
    {
        snd_idx = Some(commands.len());
        commands.push(cmd);
    }
    if commands.is_empty() {
        return TvReadback::default();
    }
    let Some(timeout) = call_timeout(deadline) else {
        return TvReadback::default();
    };
    let Some(exec_req) = build_tagged_batch_request(&commands) else {
        return TvReadback::default();
    };
    let Some(answer) = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req, timeout) else {
        return TvReadback::default();
    };
    let Some(stdout) = parse_exec_stdout_raw(&answer) else {
        return TvReadback::default();
    };
    let slots = split_tagged_batch_stdout(&stdout, commands.len());
    let parse_slot = |idx: Option<usize>| -> Option<Value> {
        let slice = slots.get(idx?)?.as_deref()?;
        serde_json::from_str::<Value>(slice).ok()
    };
    TvReadback {
        picture_mode: parse_slot(pic_idx).and_then(|v| parse_active_picture_mode(&v)),
        picture_subkeys: parse_slot(sub_idx).and_then(|v| parse_picture_subkeys(&v)),
        sound_mode: parse_slot(snd_idx).and_then(|v| parse_sound_mode(&v)),
    }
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
    deadline: Option<Instant>,
) -> WriteOutcome {
    let Some(timeout) = call_timeout(deadline) else {
        return WriteOutcome::Unknown;
    };
    let Some(payload) = build_set_payload(category, entries) else {
        return WriteOutcome::Rejected;
    };
    let Some(exec_req) = build_exec_request(SettingsMethod::Set, &payload) else {
        return WriteOutcome::Rejected;
    };
    let Some(answer) = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req, timeout) else {
        return WriteOutcome::Unknown;
    };
    let Some(stdout) = parse_exec_stdout_raw(&answer) else {
        return WriteOutcome::Unknown;
    };
    parse_write_outcome(&stdout)
}

/// Executes multiple `setSystemSettings` writes in a single tagged `hbchannel.service/exec` call
/// and returns each command's independent [`WriteOutcome`].
fn write_settings_batch(
    backend: &dyn LunaBackend,
    writes: &[(&str, BTreeMap<String, String>)],
    deadline: Option<Instant>,
) -> Vec<WriteOutcome> {
    let mut commands = Vec::with_capacity(writes.len());
    for (category, entries) in writes {
        let Some(payload) = build_set_payload(category, entries) else {
            return vec![WriteOutcome::Rejected; writes.len()];
        };
        let Some(cmd) = build_luna_command(SettingsMethod::Set, &payload) else {
            return vec![WriteOutcome::Rejected; writes.len()];
        };
        commands.push(cmd);
    }
    let Some(timeout) = call_timeout(deadline) else {
        return vec![WriteOutcome::Unknown; writes.len()];
    };
    let Some(exec_req) = build_tagged_batch_request(&commands) else {
        return vec![WriteOutcome::Unknown; writes.len()];
    };
    let Some(answer) = backend.ask_public(HBCHANNEL_EXEC_URI, &exec_req, timeout) else {
        return vec![WriteOutcome::Unknown; writes.len()];
    };
    let Some(stdout) = parse_exec_stdout_raw(&answer) else {
        return vec![WriteOutcome::Unknown; writes.len()];
    };
    split_tagged_batch_stdout(&stdout, writes.len())
        .into_iter()
        .map(|slot| slot.map_or(WriteOutcome::Unknown, parse_write_outcome))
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

fn sync_parent_dir(path: &Path) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let dir = File::open(parent)?;
    match dir.sync_all() {
        Ok(()) => Ok(()),
        // Some filesystems do not support fsync on directory fds.
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        Err(e) => Err(e),
    }
}

/// Durably persists `profile` to `path` via write + fsync + atomic rename + parent dir fsync,
/// leaving any previous file at `path` untouched on failure. Never falls back to in-place writes.
fn persist_saved_profile(path: &Path, profile: &SavedProfile) -> io::Result<()> {
    if profile.is_empty() {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
        return sync_parent_dir(path);
    }

    let data = serde_json::to_vec_pretty(&profile.to_json())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "restore path has no parent"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(RESTORE_FILE_NAME);
    let tmp = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&data)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    sync_parent_dir(path)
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

    fn commit_saved(&mut self, mut candidate: SavedProfile) -> io::Result<()> {
        candidate.prune_empty();
        persist_saved_profile(&self.restore_path, &candidate)?;
        self.saved = candidate;
        Ok(())
    }

    fn persist_best_effort(&mut self) {
        self.saved.prune_empty();
        if let Err(e) = persist_saved_profile(&self.restore_path, &self.saved) {
            logf!("game mode: could not update restore snapshot: {e}");
        }
    }

    fn discard_saved(&mut self) {
        self.applied_ranges.clear();
        self.applied_sound = false;
        let empty = SavedProfile::default();
        if let Err(e) = self.commit_saved(empty) {
            logf!("game mode: could not remove restore snapshot: {e}");
        }
    }

    /// Switches the currently active `dynamicRange`'s picture mode + low-latency subkeys and
    /// `soundMode` to Game mode. When `hdr_only` is true, only applies if the active range is HDR.
    /// Returns the active `dynamicRange` observed, if any.
    fn apply_active(&mut self, hdr_only: bool) -> Option<String> {
        let (range, current_mode) = read_active_picture_mode(self.backend.as_ref(), None)?;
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
            let mut candidate = self.saved.clone();
            candidate.from_enabled_session = true;
            let entry = candidate
                .picture
                .entry(range.to_owned())
                .or_insert_with(|| SavedPicture {
                    picture_mode: None,
                    target_picture_mode: target_mode.to_owned(),
                    subkeys: BTreeMap::new(),
                });
            let added_mode = entry.picture_mode.is_none();
            if added_mode {
                entry.picture_mode = Some(current_mode.to_owned());
            }
            entry.target_picture_mode = target_mode.to_owned();

            // Durable save MUST succeed before asking the TV to change pictureMode.
            if let Err(e) = self.commit_saved(candidate) {
                logf!(
                    "game mode: could not durably save {range} pictureMode before switching; skipping change: {e}"
                );
                return;
            }

            let mut req = BTreeMap::new();
            req.insert("pictureMode".to_owned(), target_mode.to_owned());
            match write_settings(self.backend.as_ref(), "picture", &req, None) {
                WriteOutcome::Applied => {
                    logf!("game mode: switched {range} pictureMode {current_mode} -> {target_mode}");
                    switched_mode = true;
                }
                WriteOutcome::Rejected => {
                    logf!("game mode: TV rejected {range} pictureMode -> {target_mode}");
                    if added_mode {
                        if let Some(saved) = self.saved.picture.get_mut(range) {
                            saved.picture_mode = None;
                        }
                        self.persist_best_effort();
                    }
                    return;
                }
                WriteOutcome::Unknown => {
                    // Reply lost/timed out: confirm via readback before dropping original value.
                    match read_active_picture_mode(self.backend.as_ref(), None) {
                        Some((r, m)) if r == range && m == current_mode => {
                            logf!(
                                "game mode: {range} pictureMode reply lost; readback confirmed unchanged ({current_mode})"
                            );
                            if added_mode {
                                if let Some(saved) = self.saved.picture.get_mut(range) {
                                    saved.picture_mode = None;
                                }
                                self.persist_best_effort();
                            }
                            return;
                        }
                        Some((r, m)) if r == range && m == target_mode => {
                            logf!(
                                "game mode: {range} pictureMode reply lost; readback confirmed {target_mode}"
                            );
                            switched_mode = true;
                        }
                        _ => {
                            logf!(
                                "game mode: {range} pictureMode reply lost and readback inconclusive; keeping saved original ({current_mode})"
                            );
                            return;
                        }
                    }
                }
            }
        }

        // Read subkeys AFTER switching into `target_mode` because webOS scopes clarity/motion
        // subkeys per `pictureMode`.
        let Some(subkeys) = read_picture_subkeys(self.backend.as_ref(), None) else {
            return;
        };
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

        let mut candidate = self.saved.clone();
        candidate.from_enabled_session = true;
        let mut added_subkeys = Vec::new();
        {
            let entry = candidate
                .picture
                .entry(range.to_owned())
                .or_insert_with(|| SavedPicture {
                    picture_mode: None,
                    target_picture_mode: target_mode.to_owned(),
                    subkeys: BTreeMap::new(),
                });
            entry.target_picture_mode = target_mode.to_owned();
            for (k, orig) in &to_disable {
                if !entry.subkeys.contains_key(k) {
                    entry.subkeys.insert(k.clone(), orig.clone());
                    added_subkeys.push(k.clone());
                }
            }
        }

        // Durable save MUST succeed before disabling subkeys on the TV.
        if let Err(e) = self.commit_saved(candidate) {
            logf!(
                "game mode: could not durably save {range} picture subkeys before changing; skipping subkeys: {e}"
            );
            return;
        }

        let off_req: BTreeMap<String, String> = to_disable
            .keys()
            .map(|k| (k.clone(), OFF_VALUE.to_owned()))
            .collect();
        match write_settings(self.backend.as_ref(), "picture", &off_req, None) {
            WriteOutcome::Applied => {
                let keys: Vec<&str> = to_disable.keys().map(String::as_str).collect();
                logf!(
                    "game mode: disabled {range} picture processing: {}",
                    keys.join(", ")
                );
            }
            WriteOutcome::Rejected => {
                logf!("game mode: TV rejected disabling {range} picture processing subkeys");
                if let Some(saved) = self.saved.picture.get_mut(range) {
                    for k in &added_subkeys {
                        saved.subkeys.remove(k);
                    }
                }
                self.persist_best_effort();
            }
            WriteOutcome::Unknown => {
                // Confirm per-key via readback; keep any key whose state is changed or unknown.
                if let Some(actual) = read_picture_subkeys(self.backend.as_ref(), None) {
                    let mut dropped = false;
                    if let Some(saved) = self.saved.picture.get_mut(range) {
                        for k in &added_subkeys {
                            if let Some(orig) = to_disable.get(k)
                                && actual.get(k) == Some(orig)
                            {
                                saved.subkeys.remove(k);
                                dropped = true;
                            }
                        }
                    }
                    if dropped {
                        self.persist_best_effort();
                    }
                    logf!(
                        "game mode: {range} subkeys reply lost; reconciled saved snapshot via readback"
                    );
                } else {
                    logf!(
                        "game mode: {range} subkeys reply lost and readback failed; keeping saved originals"
                    );
                }
            }
        }
    }

    fn apply_sound(&mut self) {
        let Some(current) = read_sound_mode(self.backend.as_ref(), None) else {
            return;
        };
        if current == GAME_SOUND_MODE {
            return;
        }
        let mut candidate = self.saved.clone();
        candidate.from_enabled_session = true;
        let added_sound = candidate.sound_mode.is_none();
        if added_sound {
            candidate.sound_mode = Some(current.clone());
        }
        // Durable save MUST succeed before asking the TV to switch soundMode.
        if let Err(e) = self.commit_saved(candidate) {
            logf!(
                "game mode: could not durably save soundMode before switching; skipping change: {e}"
            );
            return;
        }

        let mut req = BTreeMap::new();
        req.insert("soundMode".to_owned(), GAME_SOUND_MODE.to_owned());
        match write_settings(self.backend.as_ref(), "sound", &req, None) {
            WriteOutcome::Applied => {
                logf!("game mode: switched soundMode {current} -> {GAME_SOUND_MODE}");
            }
            WriteOutcome::Rejected => {
                logf!("game mode: TV rejected soundMode -> {GAME_SOUND_MODE}");
                if added_sound {
                    self.saved.sound_mode = None;
                    self.persist_best_effort();
                }
            }
            WriteOutcome::Unknown => {
                match read_sound_mode(self.backend.as_ref(), None) {
                    Some(actual) if actual == current => {
                        logf!(
                            "game mode: soundMode reply lost; readback confirmed unchanged ({current})"
                        );
                        if added_sound {
                            self.saved.sound_mode = None;
                            self.persist_best_effort();
                        }
                    }
                    Some(actual) => {
                        logf!(
                            "game mode: soundMode reply lost; readback saw {actual}, keeping saved original ({current})"
                        );
                    }
                    None => {
                        logf!(
                            "game mode: soundMode reply lost and readback failed; keeping saved original ({current})"
                        );
                    }
                }
            }
        }
    }

    /// Restores any saved picture entry matching the TV's currently active `dynamicRange`, plus
    /// `soundMode`, only where the TV still holds what Nightjar set. User changes are preserved.
    /// Leaves entries for inactive `dynamicRange` values intact for a follow-up pass after NDL
    /// unloads.
    fn restore_matching_active(&mut self, deadline: Option<Instant>) -> bool {
        self.applied_ranges.clear();
        self.applied_sound = false;
        if self.saved.is_empty() {
            return false;
        }

        let need_picture = !self.saved.picture.is_empty();
        let need_subkeys = self.saved.picture.values().any(|p| !p.subkeys.is_empty());
        let need_sound = self.saved.sound_mode.is_some();

        let state = read_tv_state_batch(
            self.backend.as_ref(),
            need_picture,
            need_subkeys,
            need_sound,
            deadline,
        );

        let mut writes: Vec<(&str, BTreeMap<String, String>)> = Vec::new();
        let mut steps: Vec<RestoreUnknownStep> = Vec::new();
        let mut clear_user_subkeys: Vec<(String, Vec<String>)> = Vec::new();
        let mut clear_user_picture_mode: Vec<String> = Vec::new();
        let mut clear_user_sound = false;

        if let Some((active_range, active_mode)) = &state.picture_mode {
            let active_base = base_dynamic_range(active_range);
            // Subkeys are scoped by `pictureMode` (shared across e.g. `sdr` and `sdrALLM`), so
            // restore only those still set to `"off"` inside `target_picture_mode`.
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
                    if *active_mode != saved_pic.target_picture_mode {
                        logf!(
                            "game mode: {range} pictureMode changed externally to {active_mode}; keeping user choice for subkeys"
                        );
                        clear_user_subkeys
                            .push((range, saved_pic.subkeys.keys().cloned().collect()));
                    } else if let Some(actual_subkeys) = &state.picture_subkeys {
                        let mut to_restore = BTreeMap::new();
                        let mut user_changed = Vec::new();
                        for (k, orig) in &saved_pic.subkeys {
                            match actual_subkeys.get(k) {
                                Some(cur) if cur == OFF_VALUE => {
                                    to_restore.insert(k.clone(), orig.clone());
                                }
                                Some(cur) => {
                                    logf!(
                                        "game mode: {range} {k} changed externally to {cur}; keeping user choice"
                                    );
                                    user_changed.push(k.clone());
                                }
                                None => {
                                    // Key missing in readback: keep saved without overwriting.
                                }
                            }
                        }
                        if !user_changed.is_empty() {
                            clear_user_subkeys.push((range.clone(), user_changed));
                        }
                        if !to_restore.is_empty() {
                            writes.push(("picture", to_restore.clone()));
                            steps.push(RestoreUnknownStep::Subkeys {
                                range,
                                restored: to_restore,
                            });
                        }
                    }
                }
            }

            // `pictureMode` is validated against the exact active `dynamicRange`. Only restore if
            // the TV is still in what Nightjar set (`target_picture_mode`).
            if let Some(saved_pic) = self.saved.picture.get(active_range)
                && let Some(orig_mode) = &saved_pic.picture_mode
            {
                if *active_mode == saved_pic.target_picture_mode {
                    let mut req = BTreeMap::new();
                    req.insert("pictureMode".to_owned(), orig_mode.clone());
                    writes.push(("picture", req));
                    steps.push(RestoreUnknownStep::PictureMode {
                        range: active_range.clone(),
                        orig_mode: orig_mode.clone(),
                        target_mode: saved_pic.target_picture_mode.clone(),
                    });
                } else {
                    logf!(
                        "game mode: {active_range} pictureMode changed externally to {active_mode}; keeping user choice"
                    );
                    clear_user_picture_mode.push(active_range.clone());
                }
            }
        }

        if let Some(orig_sound) = self.saved.sound_mode.clone() {
            match &state.sound_mode {
                Some(actual) if actual == GAME_SOUND_MODE => {
                    let mut req = BTreeMap::new();
                    req.insert("soundMode".to_owned(), orig_sound.clone());
                    writes.push(("sound", req));
                    steps.push(RestoreUnknownStep::SoundMode { orig_sound });
                }
                Some(actual) => {
                    logf!(
                        "game mode: soundMode changed externally to {actual}; keeping user choice"
                    );
                    clear_user_sound = true;
                }
                None => {
                    logf!(
                        "game mode: could not read soundMode before restore; keeping saved original ({orig_sound})"
                    );
                }
            }
        }

        for (range, keys) in clear_user_subkeys {
            if let Some(pic) = self.saved.picture.get_mut(&range) {
                for k in keys {
                    pic.subkeys.remove(&k);
                }
            }
        }
        for range in clear_user_picture_mode {
            if let Some(pic) = self.saved.picture.get_mut(&range) {
                pic.picture_mode = None;
            }
        }
        if clear_user_sound {
            self.saved.sound_mode = None;
        }

        if !writes.is_empty() {
            let results = write_settings_batch(self.backend.as_ref(), &writes, deadline);
            let mut unknown_steps: Vec<RestoreUnknownStep> = Vec::new();
            for (step, outcome) in steps.into_iter().zip(results) {
                match (step, outcome) {
                    (RestoreUnknownStep::Subkeys { range, restored }, WriteOutcome::Applied) => {
                        logf!("game mode: restored {range} picture processing subkeys");
                        if let Some(pic) = self.saved.picture.get_mut(&range) {
                            for k in restored.keys() {
                                pic.subkeys.remove(k);
                            }
                        }
                    }
                    (RestoreUnknownStep::Subkeys { range, .. }, WriteOutcome::Rejected) => {
                        logf!("game mode: TV rejected restoring {range} picture subkeys");
                    }
                    (step @ RestoreUnknownStep::Subkeys { .. }, WriteOutcome::Unknown) => {
                        unknown_steps.push(step);
                    }
                    (
                        RestoreUnknownStep::PictureMode {
                            range, orig_mode, ..
                        },
                        WriteOutcome::Applied,
                    ) => {
                        logf!("game mode: restored {range} pictureMode -> {orig_mode}");
                        if let Some(pic) = self.saved.picture.get_mut(&range) {
                            pic.picture_mode = None;
                        }
                    }
                    (
                        RestoreUnknownStep::PictureMode {
                            range, orig_mode, ..
                        },
                        WriteOutcome::Rejected,
                    ) => {
                        logf!("game mode: TV rejected restoring {range} pictureMode -> {orig_mode}");
                    }
                    (step @ RestoreUnknownStep::PictureMode { .. }, WriteOutcome::Unknown) => {
                        unknown_steps.push(step);
                    }
                    (RestoreUnknownStep::SoundMode { orig_sound }, WriteOutcome::Applied) => {
                        logf!("game mode: restored soundMode -> {orig_sound}");
                        self.saved.sound_mode = None;
                    }
                    (RestoreUnknownStep::SoundMode { orig_sound }, WriteOutcome::Rejected) => {
                        logf!("game mode: TV rejected restoring soundMode -> {orig_sound}");
                    }
                    (step @ RestoreUnknownStep::SoundMode { .. }, WriteOutcome::Unknown) => {
                        unknown_steps.push(step);
                    }
                }
            }

            if !unknown_steps.is_empty() {
                self.reconcile_unknown_restore_steps(unknown_steps, deadline);
            }
        }

        self.persist_best_effort();
        !self.saved.is_empty()
    }

    /// Confirms via readback which restore writes whose replies were lost actually took effect on
    /// the TV. Keeps any item whose readback still shows Nightjar's setting or fails.
    fn reconcile_unknown_restore_steps(&mut self, steps: Vec<RestoreUnknownStep>, deadline: Option<Instant>) {
        let need_pic = steps
            .iter()
            .any(|s| matches!(s, RestoreUnknownStep::PictureMode { .. } | RestoreUnknownStep::Subkeys { .. }));
        let need_sub = steps
            .iter()
            .any(|s| matches!(s, RestoreUnknownStep::Subkeys { .. }));
        let need_snd = steps
            .iter()
            .any(|s| matches!(s, RestoreUnknownStep::SoundMode { .. }));

        let after = read_tv_state_batch(
            self.backend.as_ref(),
            need_pic,
            need_sub,
            need_snd,
            deadline,
        );

        for step in steps {
            match step {
                RestoreUnknownStep::Subkeys { range, restored } => {
                    // Only inspect subkeys if the TV is still in the target pictureMode.
                    let in_target_mode = after.picture_mode.as_ref().is_some_and(|(_, m)| {
                        self.saved
                            .picture
                            .get(&range)
                            .is_some_and(|p| *m == p.target_picture_mode)
                    });
                    if in_target_mode
                        && let Some(actual) = &after.picture_subkeys
                        && let Some(pic) = self.saved.picture.get_mut(&range)
                    {
                        for k in restored.keys() {
                            if actual.get(k).is_some_and(|v| v != OFF_VALUE) {
                                pic.subkeys.remove(k);
                            }
                        }
                    } else if let Some((active_range, active_mode)) = &after.picture_mode
                        && let Some(pic) = self.saved.picture.get(&range)
                        && base_dynamic_range(active_range) == base_dynamic_range(&range)
                        && *active_mode != pic.target_picture_mode
                    {
                        // Picture mode already left target_picture_mode (e.g. PictureMode restore
                        // succeeded in the same batch): subkey readback on another mode cannot
                        // confirm target_picture_mode's subkeys, so keep them only if unknown.
                        logf!(
                            "game mode: {range} subkey restore reply lost after pictureMode switched to {active_mode}; keeping subkey snapshot"
                        );
                    }
                }
                RestoreUnknownStep::PictureMode {
                    range,
                    orig_mode,
                    target_mode,
                } => {
                    if let Some((active_range, active_mode)) = &after.picture_mode
                        && *active_range == range
                        && *active_mode != target_mode
                    {
                        logf!(
                            "game mode: {range} pictureMode restore reply lost; readback confirmed {active_mode}"
                        );
                        if let Some(pic) = self.saved.picture.get_mut(&range) {
                            pic.picture_mode = None;
                        }
                    } else {
                        logf!(
                            "game mode: {range} pictureMode restore reply lost; keeping saved original ({orig_mode})"
                        );
                    }
                }
                RestoreUnknownStep::SoundMode { orig_sound } => {
                    if let Some(actual) = &after.sound_mode
                        && actual != GAME_SOUND_MODE
                    {
                        logf!(
                            "game mode: soundMode restore reply lost; readback confirmed {actual}"
                        );
                        self.saved.sound_mode = None;
                    } else {
                        logf!(
                            "game mode: soundMode restore reply lost; keeping saved original ({orig_sound})"
                        );
                    }
                }
            }
        }
    }
}

/// Alias used by `restore_matching_active` -> `reconcile_unknown_restore_steps`.
enum RestoreUnknownStep {
    Subkeys {
        range: String,
        restored: BTreeMap<String, String>,
    },
    PictureMode {
        range: String,
        orig_mode: String,
        target_mode: String,
    },
    SoundMode {
        orig_sound: String,
    },
}

/// Mutex-like wrapper around [`Core`] supporting bounded acquisition on exit so a slow background
/// Luna worker can never block app shutdown past its deadline.
struct TimedCore {
    slot: Mutex<Option<Core>>,
    available: Condvar,
}

impl TimedCore {
    fn new(core: Core) -> Self {
        Self {
            slot: Mutex::new(Some(core)),
            available: Condvar::new(),
        }
    }

    fn lock_blocking(&self) -> CoreGuard<'_> {
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        while guard.is_none() {
            guard = self.available.wait(guard).unwrap_or_else(|p| p.into_inner());
        }
        let core = guard.take().expect("slot is Some");
        CoreGuard {
            owner: self,
            core: Some(core),
        }
    }

    fn lock_until(&self, deadline: Instant) -> Option<CoreGuard<'_>> {
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        while guard.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let (next, res) = self
                .available
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next;
            if res.timed_out() && guard.is_none() {
                return None;
            }
        }
        let core = guard.take().expect("slot is Some");
        Some(CoreGuard {
            owner: self,
            core: Some(core),
        })
    }
}

struct CoreGuard<'a> {
    owner: &'a TimedCore,
    core: Option<Core>,
}

impl Deref for CoreGuard<'_> {
    type Target = Core;
    fn deref(&self) -> &Core {
        self.core.as_ref().expect("guard holds core")
    }
}

impl DerefMut for CoreGuard<'_> {
    fn deref_mut(&mut self) -> &mut Core {
        self.core.as_mut().expect("guard holds core")
    }
}

impl Drop for CoreGuard<'_> {
    fn drop(&mut self) {
        if let Some(core) = self.core.take() {
            let mut guard = self.owner.slot.lock().unwrap_or_else(|p| p.into_inner());
            *guard = Some(core);
            self.owner.available.notify_one();
        }
    }
}

/// Manages optional rooted LG webOS Game Mode switching and crash-safe restoration across a
/// Nightjar session.
pub struct GameMode {
    backend: Arc<dyn LunaBackend>,
    core: Arc<TimedCore>,
    generation: Arc<AtomicU64>,
    /// True only while this Nightjar session has active Game Mode changes that must be restored
    /// on stream end / app exit. A stale file loaded when the switch is off never sets this, so
    /// app exit never writes TV settings unless this session changed them.
    auto_restore_on_exit: Arc<AtomicBool>,
    root_available: Arc<AtomicBool>,
}

impl GameMode {
    pub fn new(data_dir: &Path) -> Self {
        Self::with_backend(Arc::new(WebosLuna), data_dir)
    }

    fn with_backend(backend: Arc<dyn LunaBackend>, data_dir: &Path) -> Self {
        let core = Core::new(Arc::clone(&backend), data_dir);
        Self {
            backend,
            core: Arc::new(TimedCore::new(core)),
            generation: Arc::new(AtomicU64::new(0)),
            auto_restore_on_exit: Arc::new(AtomicBool::new(false)),
            root_available: Arc::new(AtomicBool::new(false)),
        }
    }

    fn is_available(&self) -> bool {
        self.root_available.load(Ordering::Acquire)
    }

    /// Probes Homebrew Channel for root access on a background worker.
    ///
    /// Recovery rules on startup:
    /// - When `enabled` is true and a saved snapshot came from an enabled session, auto-recovers
    ///   only settings in the active range that still match what Nightjar set. If anything
    ///   remains (e.g. saved HDR settings while the TV restarted in SDR, or a failed call),
    ///   signals `offer_recovery: true` so the UI asks the user explicitly.
    /// - When `enabled` is false (or a stale file lacks session provenance), makes ZERO settings
    ///   writes and signals `offer_recovery: true` if a snapshot is present on a rooted TV.
    /// - On a stock TV without Homebrew Channel, makes zero privileged (`exec`) calls.
    pub fn start_probe(&self, enabled: bool, events: &Sender<Event>) {
        let backend = Arc::clone(&self.backend);
        let core = Arc::clone(&self.core);
        let root_available = Arc::clone(&self.root_available);
        let events = events.clone();
        let _ = std::thread::Builder::new()
            .name("game-mode-probe".into())
            .spawn(move || {
                let rooted = backend
                    .ask_public(HBCHANNEL_CONFIG_URI, "{}", DEFAULT_CALL_TIMEOUT)
                    .is_some_and(|bytes| parse_hbchannel_root(&bytes));
                root_available.store(rooted, Ordering::Release);
                ROOT_AVAILABLE.store(rooted, Ordering::Release);

                let mut offer_recovery = false;
                if rooted {
                    logf!("game mode: Homebrew Channel root available");
                    let mut guard = core.lock_blocking();
                    if !guard.saved.is_empty() {
                        if enabled && guard.saved.from_enabled_session {
                            logf!("game mode: restoring TV settings from previous enabled session");
                            let remaining = guard.restore_matching_active(None);
                            if remaining {
                                logf!(
                                    "game mode: saved settings remain after startup recovery; offering explicit recovery"
                                );
                                offer_recovery = true;
                            }
                        } else {
                            logf!(
                                "game mode: saved snapshot found while switch is off or provenance is uncertain; skipping automatic writes and offering explicit recovery"
                            );
                            offer_recovery = true;
                        }
                    }
                }
                send_event(&events, Event::GameModeProbed { offer_recovery });
            });
    }

    /// Explicitly restores saved settings after user confirmation in the recovery dialog.
    /// Still preserves any picture or sound setting the user changed manually.
    pub fn restore_explicit(&self) {
        if !self.is_available() {
            return;
        }
        let core = Arc::clone(&self.core);
        let _ = std::thread::Builder::new()
            .name("game-mode-recover".into())
            .spawn(move || {
                let mut guard = core.lock_blocking();
                let _ = guard.restore_matching_active(None);
            });
    }

    /// Discards the saved restore snapshot without writing any TV settings (user chose "Keep
    /// current").
    pub fn discard_saved(&self) {
        let core = Arc::clone(&self.core);
        let auto_restore = Arc::clone(&self.auto_restore_on_exit);
        let _ = std::thread::Builder::new()
            .name("game-mode-discard".into())
            .spawn(move || {
                let mut guard = core.lock_blocking();
                guard.discard_saved();
                auto_restore.store(false, Ordering::Release);
            });
    }

    /// Applies low-latency Game picture and sound settings when a stream starts.
    pub fn stream_started(&self, enabled: bool, expect_hdr: bool) {
        if !enabled || !self.is_available() {
            return;
        }
        let epoch = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.auto_restore_on_exit.store(true, Ordering::Release);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let _ = std::thread::Builder::new()
            .name("game-mode-apply".into())
            .spawn(move || {
                if generation.load(Ordering::Acquire) != epoch {
                    return;
                }
                let mut guard = core.lock_blocking();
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
        if !enabled || !self.is_available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        self.auto_restore_on_exit.store(true, Ordering::Release);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let _ = std::thread::Builder::new()
            .name("game-mode-hdr".into())
            .spawn(move || {
                wait_and_apply_hdr(core, generation, epoch);
            });
    }

    /// Cancels any pending apply work and restores the active `dynamicRange` + `soundMode`
    /// synchronously BEFORE NDL unloads (so HDR picture modes are restored while HDR is active),
    /// bounded by [`EXIT_BEFORE_UNLOAD_BUDGET`].
    pub fn restore_before_unload(&self) {
        self.restore_before_unload_with_budget(EXIT_BEFORE_UNLOAD_BUDGET);
    }

    fn restore_before_unload_with_budget(&self, budget: Duration) {
        if !self.auto_restore_on_exit.load(Ordering::Acquire) || !self.is_available() {
            return;
        }
        self.generation.fetch_add(1, Ordering::AcqRel);
        let deadline = Instant::now() + budget;
        let Some(mut guard) = self.core.lock_until(deadline) else {
            logf!(
                "game mode: timed out waiting for worker before unload; keeping saved snapshot for next launch"
            );
            return;
        };
        let remaining = guard.restore_matching_active(Some(deadline));
        self.auto_restore_on_exit.store(remaining, Ordering::Release);
    }

    /// After NDL unloads (returning an HDR stream back to SDR), restores any remaining saved
    /// range (e.g. SDR picture mode saved before the stream upgraded to HDR) on a background
    /// thread.
    pub fn restore_remaining_after_unload(&self) {
        if !self.auto_restore_on_exit.load(Ordering::Acquire) || !self.is_available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        let core = Arc::clone(&self.core);
        let generation = Arc::clone(&self.generation);
        let has_work = Arc::clone(&self.auto_restore_on_exit);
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
                    None,
                );
            });
    }

    /// Synchronous variant of [`Self::restore_remaining_after_unload`] for clean app shutdown,
    /// strictly bounded by [`EXIT_AFTER_UNLOAD_BUDGET`].
    pub fn restore_remaining_sync(&self) {
        self.restore_remaining_sync_with_budget(EXIT_AFTER_UNLOAD_BUDGET);
    }

    fn restore_remaining_sync_with_budget(&self, budget: Duration) {
        if !self.auto_restore_on_exit.load(Ordering::Acquire) || !self.is_available() {
            return;
        }
        let epoch = self.generation.load(Ordering::Acquire);
        let deadline = Instant::now() + budget;
        poll_restore_remaining(
            &self.core,
            &self.generation,
            epoch,
            &self.auto_restore_on_exit,
            SYNC_RESTORE_WAIT_ATTEMPTS,
            RANGE_POLL_INTERVAL,
            Some(deadline),
        );
    }
}

fn wait_and_apply_hdr(core: Arc<TimedCore>, generation: Arc<AtomicU64>, epoch: u64) {
    for _ in 0..HDR_WAIT_ATTEMPTS {
        if generation.load(Ordering::Acquire) != epoch {
            return;
        }
        let done = {
            let mut guard = core.lock_blocking();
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
    core: &TimedCore,
    generation: &AtomicU64,
    epoch: u64,
    has_work: &AtomicBool,
    attempts: usize,
    pause: Duration,
    deadline: Option<Instant>,
) {
    for _ in 0..attempts {
        if generation.load(Ordering::Acquire) != epoch {
            return;
        }
        let remaining = match deadline {
            Some(limit) => {
                if Instant::now() >= limit {
                    logf!("game mode: exit restore budget reached; keeping saved snapshot");
                    return;
                }
                let Some(mut guard) = core.lock_until(limit) else {
                    logf!("game mode: timed out waiting for worker on exit; keeping saved snapshot");
                    return;
                };
                if generation.load(Ordering::Acquire) != epoch {
                    return;
                }
                guard.restore_matching_active(Some(limit))
            }
            None => {
                let mut guard = core.lock_blocking();
                if generation.load(Ordering::Acquire) != epoch {
                    return;
                }
                guard.restore_matching_active(None)
            }
        };
        has_work.store(remaining, Ordering::Release);
        if !remaining {
            return;
        }
        if let Some(limit) = deadline {
            let sleep_for = limit.saturating_duration_since(Instant::now()).min(pause);
            if sleep_for.is_zero() {
                return;
            }
            std::thread::sleep(sleep_for);
        } else {
            std::thread::sleep(pause);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;
    use std::sync::mpsc;

    #[derive(Clone, Debug)]
    enum ScriptedSetReply {
        /// Execute normally against `FakeTv` and return its JSON.
        Normal,
        /// Apply the change to `FakeTv`, but drop the reply (`None` from `ask_public`).
        ApplyThenDropReply,
        /// Do NOT apply the change to `FakeTv` and drop the reply (`None` from `ask_public`).
        NoOpAndDropReply,
        /// Inside a tagged batch, apply to `FakeTv` but emit empty output between the tags.
        ApplyThenBlankTaggedOutput,
        /// Inside a tagged batch, do NOT apply to `FakeTv` and emit empty output between the tags.
        NoOpAndBlankTaggedOutput,
    }

    struct FakeTv {
        hbchannel_installed: bool,
        rooted: bool,
        active_range: String,
        picture_modes: BTreeMap<String, String>,
        /// `(pictureMode, key) -> value`
        picture_subkeys: BTreeMap<(String, String), String>,
        sound_mode: String,
        reject_picture_set: bool,
        drop_next_get_count: usize,
        scripted_sets: VecDeque<ScriptedSetReply>,
        exec_calls: usize,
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
            picture_subkeys.insert(("game".into(), "noiseReduction".into()), "low".into());
            picture_subkeys.insert(("game".into(), "motionProOLED".into()), "medium".into());
            picture_subkeys.insert(("hdrGame".into(), "smoothGradation".into()), "low".into());

            Self {
                hbchannel_installed: true,
                rooted: true,
                active_range: "sdr".into(),
                picture_modes,
                picture_subkeys,
                sound_mode: "standard".into(),
                reject_picture_set: false,
                drop_next_get_count: 0,
                scripted_sets: VecDeque::new(),
                exec_calls: 0,
                set_calls: Vec::new(),
            }
        }

        fn stock_tv() -> Self {
            let mut tv = Self::new();
            tv.hbchannel_installed = false;
            tv.rooted = false;
            tv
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
        fn ask_public(&self, uri: &str, request: &str, _timeout: Duration) -> Option<Vec<u8>> {
            let mut tv = self.0.lock().unwrap();
            match uri {
                HBCHANNEL_CONFIG_URI => {
                    if !tv.hbchannel_installed {
                        return None;
                    }
                    let body = json!({
                        "returnValue": true,
                        "root": tv.rooted,
                    });
                    Some(serde_json::to_vec(&body).unwrap())
                }
                HBCHANNEL_EXEC_URI => {
                    tv.exec_calls += 1;
                    if !tv.hbchannel_installed {
                        return None;
                    }
                    if !tv.rooted {
                        return Some(
                            serde_json::to_vec(&json!({ "returnValue": false })).unwrap(),
                        );
                    }
                    let outer: Value = serde_json::from_str(request).ok()?;
                    let full_cmd = outer.get("command")?.as_str()?;
                    let mut out = String::new();
                    for segment in full_cmd.split("; ") {
                        if let Some(rest) = segment.strip_prefix("printf '")
                            && let Some(body) = rest.strip_suffix('\'')
                        {
                            out.push_str(&body.replace("\\n", "\n"));
                            continue;
                        }
                        let (method, json_part) = if let Some(rest) =
                            segment.strip_prefix(&format!("luna-send -n 1 {SETTINGS_GET_URI} '"))
                        {
                            (SettingsMethod::Get, rest.strip_suffix('\'')?)
                        } else if let Some(rest) =
                            segment.strip_prefix(&format!("luna-send -n 1 {SETTINGS_SET_URI} '"))
                        {
                            (SettingsMethod::Set, rest.strip_suffix('\'')?)
                        } else {
                            panic!("unexpected exec segment: {segment}");
                        };
                        let inner_req: Value = serde_json::from_str(json_part).ok()?;
                        match method {
                            SettingsMethod::Get => {
                                if tv.drop_next_get_count > 0 {
                                    tv.drop_next_get_count -= 1;
                                    return None;
                                }
                                let resp = tv.handle_settings_get(&inner_req);
                                out.push_str(&resp.to_string());
                                out.push('\n');
                            }
                            SettingsMethod::Set => {
                                let action = tv
                                    .scripted_sets
                                    .pop_front()
                                    .unwrap_or(ScriptedSetReply::Normal);
                                match action {
                                    ScriptedSetReply::Normal => {
                                        let resp = tv.handle_settings_set(&inner_req);
                                        out.push_str(&resp.to_string());
                                        out.push('\n');
                                    }
                                    ScriptedSetReply::ApplyThenDropReply => {
                                        let _ = tv.handle_settings_set(&inner_req);
                                        return None;
                                    }
                                    ScriptedSetReply::NoOpAndDropReply => {
                                        return None;
                                    }
                                    ScriptedSetReply::ApplyThenBlankTaggedOutput => {
                                        let _ = tv.handle_settings_set(&inner_req);
                                    }
                                    ScriptedSetReply::NoOpAndBlankTaggedOutput => {}
                                }
                            }
                        }
                    }
                    let wrapped = json!({
                        "returnValue": true,
                        "stdoutString": out,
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
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
                "off"
            );
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "motionProOLED".into())],
                "off"
            );
            assert_eq!(tv.sound_mode, "game");
        }
        assert!(dir.join(RESTORE_FILE_NAME).exists());
        assert!(core.saved.from_enabled_session);

        assert!(!core.restore_matching_active(None));
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(
            tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
            "low"
        );
        assert_eq!(
            tv.picture_subkeys[&("game".into(), "motionProOLED".into())],
            "medium"
        );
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
    fn failed_save_aborts_tv_changes_and_keeps_last_good_file_intact() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("failed-save");
        let restore_path = dir.join(RESTORE_FILE_NAME);
        // Seed a last-good snapshot on disk.
        let mut existing = SavedProfile {
            from_enabled_session: true,
            ..Default::default()
        };
        existing.sound_mode = Some("cinema".into());
        persist_saved_profile(&restore_path, &existing).unwrap();
        let before_bytes = std::fs::read(&restore_path).unwrap();

        // Make the directory read-only so creating the temp file fails.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();

        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);
        let _ = core.apply_active(false);

        // Restore write permission so we can inspect & clean up.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Zero writes were sent to the TV, and the previous good file is intact.
        let tv = tv.lock().unwrap();
        assert!(
            tv.set_calls.is_empty(),
            "failed save must block all TV writes: {:?}",
            tv.set_calls
        );
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(tv.sound_mode, "standard");
        assert_eq!(std::fs::read(&restore_path).unwrap(), before_bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_reply_on_apply_uses_readback_to_keep_or_clear_original() {
        // Case 1: TV applied pictureMode, reply timed out -> readback confirms "game", keeps "cinema".
        let dir1 = temp_dir("lost-reply-applied");
        let mut state = FakeTv::new();
        state.sound_mode = "game".into();
        state
            .scripted_sets
            .push_back(ScriptedSetReply::ApplyThenDropReply);
        let tv = Arc::new(StdMutex::new(state));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir1);

        core.apply_active(false);
        assert_eq!(
            core.saved.picture["sdr"].picture_mode.as_deref(),
            Some("cinema")
        );
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "game");
        assert!(!core.restore_matching_active(None));
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "cinema");
        let _ = std::fs::remove_dir_all(&dir1);

        // Case 2: TV did NOT apply pictureMode and reply dropped, AND readback also drops ->
        // keeps saved original on disk instead of discarding it blindly.
        let dir2 = temp_dir("lost-reply-readback-lost");
        let mut state2 = FakeTv::new();
        state2.sound_mode = "game".into();
        state2
            .scripted_sets
            .push_back(ScriptedSetReply::ApplyThenDropReply);
        let tv2 = Arc::new(StdMutex::new(state2));
        let backend2: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv2)));
        let mut core2 = Core::new(backend2, &dir2);
        // Set drop_next_get_count right after initial read by using a dedicated custom sequence:
        // easier: apply_picture_for_range directly with drop_next_get_count = 1.
        tv2.lock().unwrap().drop_next_get_count = 1;
        core2.apply_picture_for_range("sdr", "cinema", "game");
        assert_eq!(
            core2.saved.picture["sdr"].picture_mode.as_deref(),
            Some("cinema"),
            "inconclusive readback must keep saved original"
        );
        assert!(dir2.join(RESTORE_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir2);

        // Case 3: TV did NOT apply pictureMode, reply dropped, readback confirms still "cinema" ->
        // clears newly added original cleanly.
        let dir3 = temp_dir("lost-reply-noop");
        let mut state3 = FakeTv::new();
        state3.sound_mode = "game".into();
        state3
            .scripted_sets
            .push_back(ScriptedSetReply::NoOpAndDropReply);
        let tv3 = Arc::new(StdMutex::new(state3));
        let backend3: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv3)));
        let mut core3 = Core::new(backend3, &dir3);
        core3.apply_picture_for_range("sdr", "cinema", "game");
        assert!(core3.saved.is_empty());
        assert!(!dir3.join(RESTORE_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir3);
    }

    #[test]
    fn tagged_batch_does_not_shift_replies_when_one_command_produces_no_output() {
        let dir = temp_dir("batch-missing-line");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        // Apply SDR (pictureMode + subkeys + soundMode).
        core.apply_active(false);
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "game");
        assert_eq!(tv.lock().unwrap().sound_mode, "game");

        // During restore, batch executes 3 writes:
        //   0: subkeys -> FAILS silently (NoOpAndBlankTaggedOutput)
        //   1: pictureMode -> SUCCEEDS normally
        //   2: soundMode -> SUCCEEDS normally
        // Without per-command tags, reply 1 would have shifted onto step 0 (subkeys) and falsely
        // marked subkeys restored while failing soundMode!
        {
            let mut tv = tv.lock().unwrap();
            tv.scripted_sets
                .push_back(ScriptedSetReply::NoOpAndBlankTaggedOutput);
            tv.scripted_sets.push_back(ScriptedSetReply::Normal);
            tv.scripted_sets.push_back(ScriptedSetReply::Normal);
        }

        let remaining = core.restore_matching_active(None);
        // pictureMode and soundMode were restored and cleared; subkeys remain saved because their
        // reply was blank and pictureMode switched away before subkeys could be confirmed.
        assert!(remaining);
        assert!(core.saved.sound_mode.is_none());
        assert!(core.saved.picture["sdr"].picture_mode.is_none());
        assert!(!core.saved.picture["sdr"].subkeys.is_empty());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(tv.sound_mode, "standard");
        assert_eq!(
            tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
            "off"
        );
        drop(tv);

        // Also verify when a restore command DOES apply on the TV but its tagged output is blank:
        // independent readback confirms the TV restored soundMode and clears it from the snapshot.
        let dir2 = temp_dir("batch-blank-applied");
        let mut state2 = FakeTv::new();
        state2.picture_modes.insert("sdr".into(), "game".into());
        state2
            .picture_subkeys
            .insert(("game".into(), "noiseReduction".into()), "off".into());
        state2
            .picture_subkeys
            .insert(("game".into(), "motionProOLED".into()), "off".into());
        let tv2 = Arc::new(StdMutex::new(state2));
        let backend2: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv2)));
        let mut core2 = Core::new(backend2, &dir2);
        core2.apply_active(false);
        assert_eq!(tv2.lock().unwrap().sound_mode, "game");
        tv2.lock()
            .unwrap()
            .scripted_sets
            .push_back(ScriptedSetReply::ApplyThenBlankTaggedOutput);
        assert!(!core2.restore_matching_active(None));
        assert_eq!(tv2.lock().unwrap().sound_mode, "standard");
        assert!(!dir2.join(RESTORE_FILE_NAME).exists());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn respects_manual_user_changes_to_picture_subkeys_and_sound() {
        let dir = temp_dir("user-override");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        core.apply_active(false);
        // User manually changes noiseReduction to "high" (leaving motionProOLED at "off") and
        // changes soundMode to "cinema" during the stream.
        {
            let mut tv = tv.lock().unwrap();
            tv.picture_subkeys
                .insert(("game".into(), "noiseReduction".into()), "high".into());
            tv.sound_mode = "cinema".into();
        }

        assert!(!core.restore_matching_active(None));
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        {
            let tv = tv.lock().unwrap();
            // User's choices kept:
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
                "high"
            );
            assert_eq!(tv.sound_mode, "cinema");
            // Nightjar-owned settings restored:
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "motionProOLED".into())],
                "medium"
            );
            assert_eq!(tv.picture_modes["sdr"], "cinema");
        }

        // Now test user changing pictureMode manually during a stream.
        core.apply_active(false);
        tv.lock()
            .unwrap()
            .picture_modes
            .insert("sdr".into(), "vivid".into());
        assert!(!core.restore_matching_active(None));
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "vivid");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hdr_upgrade_uses_two_phase_restore_across_unload() {
        let dir = temp_dir("hdr");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let mut core = Core::new(backend, &dir);

        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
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

        assert!(core.restore_matching_active(None));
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

        tv.lock().unwrap().active_range = "sdr".into();
        assert!(!core.restore_matching_active(None));
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let tv = tv.lock().unwrap();
        assert_eq!(tv.picture_modes["sdr"], "cinema");
        assert_eq!(
            tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
            "low"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forced_shutdown_in_hdr_and_restart_in_sdr_recovers_sdr_and_offers_recovery_for_hdr() {
        let dir = temp_dir("crash-different-range");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));

        // Session switches SDR then upgrades to HDR, then suffers a forced shutdown without restore.
        {
            let mut first = Core::new(Arc::clone(&backend), &dir);
            first.apply_active(false);
            tv.lock().unwrap().active_range = "hdr".into();
            first.apply_active(true);
        }
        assert!(dir.join(RESTORE_FILE_NAME).exists());

        // TV restarts in SDR (different picture range from HDR!).
        tv.lock().unwrap().active_range = "sdr".into();
        let gm = GameMode::with_backend(Arc::clone(&backend), &dir);
        let (tx, rx) = mpsc::channel();
        gm.start_probe(true, &tx);
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            matches!(ev, Event::GameModeProbed { offer_recovery: true }),
            "unrecovered HDR range should offer explicit recovery"
        );

        // SDR + sound were auto-recovered, while HDR stayed saved without corrupting SDR.
        {
            let tv = tv.lock().unwrap();
            assert_eq!(tv.picture_modes["sdr"], "cinema");
            assert_eq!(tv.sound_mode, "standard");
            assert_eq!(tv.picture_modes["hdr"], "hdrGame");
        }
        let persisted = load_saved_profile(&dir.join(RESTORE_FILE_NAME));
        assert!(!persisted.picture.contains_key("sdr"));
        assert!(persisted.picture.contains_key("hdr"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_switch_never_auto_writes_stale_snapshot_and_offers_explicit_recovery() {
        let dir = temp_dir("stale-switch-off");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));

        // Simulate a stale file left from an earlier session while TV is in game mode.
        {
            let mut first = Core::new(Arc::clone(&backend), &dir);
            first.apply_active(false);
        }
        tv.lock().unwrap().set_calls.clear();

        // Restart with TV game mode OFF: ZERO writes must occur, and explicit recovery is offered.
        let gm = GameMode::with_backend(Arc::clone(&backend), &dir);
        let (tx, rx) = mpsc::channel();
        gm.start_probe(false, &tx);
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            ev,
            Event::GameModeProbed {
                offer_recovery: true
            }
        ));
        assert!(
            tv.lock().unwrap().set_calls.is_empty(),
            "stale file must never cause writes when switch is off"
        );

        // Exiting the app without confirming recovery must also make ZERO writes and leave the
        // snapshot intact.
        gm.restore_before_unload();
        gm.restore_remaining_sync();
        assert!(
            tv.lock().unwrap().set_calls.is_empty(),
            "app shutdown must not auto-write a stale snapshot when switch is off"
        );
        assert!(dir.join(RESTORE_FILE_NAME).exists());

        // User chooses "Keep current": deletes snapshot with ZERO settings writes.
        gm.discard_saved();
        let wait_until = Instant::now() + Duration::from_secs(2);
        while dir.join(RESTORE_FILE_NAME).exists() && Instant::now() < wait_until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        assert!(tv.lock().unwrap().set_calls.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stock_tv_without_hbchannel_makes_zero_privileged_calls() {
        let dir = temp_dir("stock-tv");
        let tv = Arc::new(StdMutex::new(FakeTv::stock_tv()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let gm = GameMode::with_backend(Arc::clone(&backend), &dir);

        let (tx, rx) = mpsc::channel();
        gm.start_probe(true, &tx);
        let ev = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(
            ev,
            Event::GameModeProbed {
                offer_recovery: false
            }
        ));
        assert!(!gm.is_available());

        // Stream lifecycle must remain a pure no-op with zero exec calls.
        gm.stream_started(true, true);
        gm.hdr_activated(true);
        gm.restore_before_unload();
        gm.restore_remaining_sync();
        assert_eq!(tv.lock().unwrap().exec_calls, 0);
        assert!(tv.lock().unwrap().set_calls.is_empty());
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exit_wait_is_bounded_even_when_worker_holds_core_lock() {
        let dir = temp_dir("bounded-exit");
        let tv = Arc::new(StdMutex::new(FakeTv::new()));
        let backend: Arc<dyn LunaBackend> = Arc::new(MockBackend(Arc::clone(&tv)));
        let gm = GameMode::with_backend(Arc::clone(&backend), &dir);
        gm.root_available.store(true, Ordering::Release);
        gm.auto_restore_on_exit.store(true, Ordering::Release);

        // Hold the core lock on a background worker for 600 ms (simulating a hung Luna call).
        let (locked_tx, locked_rx) = mpsc::channel();
        let core_clone = Arc::clone(&gm.core);
        let holder = std::thread::spawn(move || {
            let _guard = core_clone.lock_blocking();
            let _ = locked_tx.send(());
            std::thread::sleep(Duration::from_millis(600));
        });
        locked_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        let started = Instant::now();
        gm.restore_before_unload_with_budget(Duration::from_millis(60));
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "restore_before_unload exceeded exit budget: {:?}",
            started.elapsed()
        );

        let started2 = Instant::now();
        gm.restore_remaining_sync_with_budget(Duration::from_millis(60));
        assert!(
            started2.elapsed() < Duration::from_millis(250),
            "restore_remaining_sync exceeded exit budget: {:?}",
            started2.elapsed()
        );

        holder.join().unwrap();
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

        assert_eq!(core.apply_active(false).as_deref(), Some("sdr"));
        tv.lock().unwrap().active_range = "sdrALLM".into();

        assert!(core.restore_matching_active(None));
        {
            let tv = tv.lock().unwrap();
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "noiseReduction".into())],
                "low"
            );
            assert_eq!(
                tv.picture_subkeys[&("game".into(), "motionProOLED".into())],
                "medium"
            );
            assert_eq!(tv.sound_mode, "standard");
        }
        assert!(core.saved.sound_mode.is_none());
        assert!(core.saved.picture["sdr"].subkeys.is_empty());
        assert_eq!(
            core.saved.picture["sdr"].picture_mode.as_deref(),
            Some("cinema")
        );

        tv.lock().unwrap().active_range = "sdr".into();
        assert!(!core.restore_matching_active(None));
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        assert_eq!(tv.lock().unwrap().picture_modes["sdr"], "cinema");

        tv.lock().unwrap().active_range = "hdrALLM".into();
        assert_eq!(core.apply_active(true).as_deref(), Some("hdrALLM"));
        assert_eq!(
            tv.lock().unwrap().picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
            "off"
        );
        assert!(!core.restore_matching_active(None));
        assert!(!dir.join(RESTORE_FILE_NAME).exists());
        assert_eq!(
            tv.lock().unwrap().picture_subkeys[&("hdrGame".into(), "smoothGradation".into())],
            "low"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
