//! What a backup of the desktop app holds: its settings, PCs and lists as the files of the config
//! folder, and the pairing key only if the player asked for it. A restore is set down as one file
//! and carried out by the next start, before anything reads the folder: the running app would write
//! its own state over the files again. `nightjar_core::backup` encrypts it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use nightjar_policy::hosts::IdentityFile;

use super::files::{LAST_WAIT, turn};
use super::store::plugin;
use super::store::{
    HOTKEYS_FILE, PAD_SHORTCUTS_FILE, back_up, back_up_copy, keep_readable_controller_mappings,
    keep_readable_hosts, keep_readable_profiles, keep_readable_settings, parse_favourites,
    put_in_place, read_hotkeys, read_text, unless_held, write_private,
};
use super::{Profiles, Settings};

/// The files a backup takes along. Caches, the window's place and the last games stay behind, and so
/// does the PIN lock: a restore must not lift it. The keys for game facts, wake relays and links to
/// other services have files of their own and stay behind too.
const FILES: [&str; 11] = [
    HOSTS,
    SETTINGS,
    "profiles.json",
    "controllers.json",
    "shortcuts.json",
    PAD_SHORTCUTS_FILE,
    HOTKEYS_FILE,
    "favourites.json",
    "hidden-games.json",
    plugin::CHOICE,
    plugin::VIEW,
];
const HOSTS: &str = "hosts.json";
const SETTINGS: &str = "settings.json";
const IDENTITY: &str = "identity.json";
/// The restore waiting for the next start. It may hold the pairing key, as private as that file.
const PENDING: &str = "restore-pending.json";
const SCHEMA: u32 = 1;

/// Android's `ClientBackupManager` has the same outer shape with sections of its own.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Payload {
    schema_version: u32,
    app_version_name: String,
    exported_at_ms: u64,
    sections: Sections,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Sections {
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_files: Option<Map<String, Value>>,
    /// The certificate the PCs know this device by. It is no secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_certificate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    desktop_identity: Option<Value>,
}

/// What lets an AI assistant in, and lets it act without asking. Each is this device's to say, so a
/// backup never says it: a restore leaves all three as they are here, on a new device off and asking.
const ASSISTANT_KEYS: [&str; 7] = [
    "mcp_allow_requests",
    "assistant_safety",
    "mcp_max_actions_per_sec",
    "mcp_human_takeover_cooldown_ms",
    "mcp_troubleshooting_enabled",
    "mcp_computer_use_enabled",
    "mcp_require_session_approval",
];

/// Takes [`ASSISTANT_KEYS`] out of `value`, wherever a file keeps settings: for all PCs, for one or
/// in a profile. True when one of them had let an assistant in.
fn without_assistants(value: &mut Value) -> bool {
    match value {
        Value::Object(fields) => {
            let mut open = false;
            for key in ASSISTANT_KEYS {
                if matches!(
                    key,
                    "assistant_safety"
                        | "mcp_max_actions_per_sec"
                        | "mcp_human_takeover_cooldown_ms"
                ) {
                    fields.remove(key);
                    continue;
                }
                let safe = key == "mcp_require_session_approval";
                open |= fields
                    .remove(key)
                    .is_some_and(|value| value != Value::Bool(safe) && !value.is_null());
            }
            for value in fields.values_mut() {
                open |= without_assistants(value);
            }
            open
        }
        Value::Array(list) => {
            let mut open = false;
            // Every one of them is cleaned: `any` would stop at the first.
            for value in list {
                open |= without_assistants(value);
            }
            open
        }
        _ => false,
    }
}

/// Neither executable settings nor a device's game profile choices or controller-bound button
/// combinations cross the backup boundary.
fn without_local_settings(value: &mut Value) {
    super::migrate::strip_client_commands(value);
    match value {
        Value::Object(fields) => {
            fields.remove("app_profiles");
            fields.remove("controller_button_combos");
            fields.values_mut().for_each(without_local_settings);
        }
        Value::Array(list) => list.iter_mut().for_each(without_local_settings),
        _ => {}
    }
}

/// A backup that was opened, until the player says yes or no.
pub struct Contents {
    files: Map<String, Value>,
    certificate: Option<String>,
    identity: Option<IdentityFile>,
    assistants: bool,
}

/// Why an opened backup cannot be used here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentsError {
    /// It has nothing of the desktop app: one from Android, whose settings are others.
    OtherApp,
    Newer,
    Damaged,
}

/// Why a waiting restore was not carried out. It does not wait any longer: a later start would write
/// it over what was changed since.
#[derive(Debug)]
pub struct RestoreError {
    pub why: std::io::Error,
    /// Every file is as it was. Otherwise some hold the backup's contents, and their earlier ones
    /// are beside them as `<name>.before-restore`.
    pub as_before: bool,
}

impl From<std::io::Error> for RestoreError {
    fn from(why: std::io::Error) -> Self {
        Self {
            why,
            as_before: true,
        }
    }
}

fn entries(value: &Value) -> usize {
    match value {
        Value::Array(list) => list.len(),
        Value::Object(map) => map.len(),
        _ => 0,
    }
}

/// Whether the store can use `value` as the file `name`. An entry it can't read costs only itself
/// there, so it doesn't cost the backup either, but a file whose entries are all like that does.
fn usable(name: &str, value: &Value) -> bool {
    let kept = |keep_readable: fn(&mut Value)| {
        let mut kept = value.clone();
        keep_readable(&mut kept);
        (entries(value) == 0 || entries(&kept) > 0).then_some(kept)
    };
    // As the restore writes it: the lists of shortcuts have a largest size.
    let text = || serde_json::to_string_pretty(value).unwrap_or_default();
    match name {
        HOSTS => value.is_array() && kept(keep_readable_hosts).is_some(),
        "favourites.json" | "hidden-games.json" => {
            value.is_array() && (entries(value) == 0 || !parse_favourites(&text()).0.is_empty())
        }
        _ if !value.is_object() => false,
        plugin::CHOICE => {
            serde_json::from_value::<nightjar_policy::plugin::Choice>(value.clone()).is_ok()
        }
        plugin::VIEW => serde_json::from_value::<plugin::View>(value.clone()).is_ok(),
        SETTINGS => kept(keep_readable_settings)
            .is_some_and(|kept| serde_json::from_value::<Settings>(kept).is_ok()),
        "profiles.json" => kept(keep_readable_profiles)
            .is_some_and(|kept| serde_json::from_value::<Profiles>(kept).is_ok()),
        "controllers.json" => kept(keep_readable_controller_mappings).is_some(),
        "shortcuts.json" => crate::shortcuts::parse(&value.to_string()).is_ok(),
        PAD_SHORTCUTS_FILE => nightjar_policy::shortcuts::pad::PadShortcuts::parse(&text()).is_ok(),
        HOTKEYS_FILE => read_hotkeys(&Ok(text())).is_ok(),
        _ => false,
    }
}

fn read(dir: &Path, name: &str) -> std::io::Result<Option<Value>> {
    let text = match read_text(&dir.join(name)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(std::io::Error::new(e.kind(), format!("{name}: {e}"))),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| std::io::Error::other(format!("{name}: {e}")))
}

fn certificate_of(identity: &Value) -> Option<String> {
    identity
        .get("certificate_pem")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The backup of the config folder `dir`. A file that cannot be read or used fails it: a backup
/// without the PCs must not look like a good one.
pub fn collect(
    dir: &Path,
    with_pairings: bool,
    version: &str,
    now_ms: u64,
) -> std::io::Result<Vec<u8>> {
    let mut files = Map::new();
    for name in FILES {
        if let Some(mut value) = read(dir, name)? {
            without_local_settings(&mut value);
            if !usable(name, &value) {
                return Err(std::io::Error::other(format!("{name}: damaged")));
            }
            files.insert(name.to_owned(), value);
        }
    }
    let identity = read(dir, IDENTITY)?;
    let payload = Payload {
        schema_version: SCHEMA,
        app_version_name: version.to_owned(),
        exported_at_ms: now_ms,
        sections: Sections {
            desktop_files: Some(files),
            desktop_certificate: identity.as_ref().and_then(certificate_of),
            desktop_identity: identity.filter(|_| with_pairings),
        },
    };
    serde_json::to_vec(&payload).map_err(std::io::Error::other)
}

impl Contents {
    /// Reads an opened backup. `fits` says whether a pairing key is whole and belongs to its
    /// certificate: Nightjar does not start with one that is not, so it must never get that far.
    pub fn parse(bytes: &[u8], fits: fn(&IdentityFile) -> bool) -> Result<Self, ContentsError> {
        let payload: Payload = serde_json::from_slice(bytes).map_err(|_| ContentsError::Damaged)?;
        if payload.schema_version > SCHEMA {
            return Err(ContentsError::Newer);
        }
        let mut files = payload
            .sections
            .desktop_files
            .ok_or(ContentsError::OtherApp)?;
        // Only names this list has: a file name in a backup never says where to write.
        files.retain(|name, _| FILES.contains(&name.as_str()));
        for (_, value) in &mut files {
            without_local_settings(value);
        }
        if files.is_empty() || !files.iter().all(|(name, value)| usable(name, value)) {
            return Err(ContentsError::Damaged);
        }
        let mut assistants = false;
        for (_, value) in &mut files {
            assistants |= without_assistants(value);
        }
        let identity = match payload.sections.desktop_identity {
            Some(value) => Some(
                serde_json::from_value(value)
                    .ok()
                    .filter(fits)
                    .ok_or(ContentsError::Damaged)?,
            ),
            None => None,
        };
        Ok(Self {
            files,
            certificate: payload.sections.desktop_certificate,
            identity,
            assistants,
        })
    }

    /// The backup's device let AI assistants in, and this one with the settings `here` does not and
    /// will not: the player is told.
    pub fn assistants(&self, here: &Settings) -> bool {
        self.assistants && !here.mcp_allow_requests
    }

    /// The PCs a restore brings, without entries that can't be read.
    pub fn pcs(&self) -> usize {
        let mut hosts = self.files.get(HOSTS).cloned().unwrap_or_default();
        keep_readable_hosts(&mut hosts);
        entries(&hosts)
    }

    pub fn has_pairings(&self) -> bool {
        self.identity.is_some()
    }

    /// Sets the restore down for the next start of the app with the config folder `dir`.
    pub fn stage(mut self, dir: &Path, with_pairings: bool) -> std::io::Result<()> {
        let identity = self.identity.take().filter(|_| with_pairings);
        if identity.is_none() {
            // Another device's pairings are of no use to this one's key: its PCs would look paired
            // and refuse every start.
            let ours = read(dir, IDENTITY)
                .ok()
                .flatten()
                .as_ref()
                .and_then(certificate_of);
            if ours.is_none() || ours != self.certificate {
                self.forget_pairings();
            }
        }
        let mut pending = self.files;
        if let Some(identity) = identity {
            let identity = serde_json::to_value(&identity).map_err(std::io::Error::other)?;
            pending.insert(IDENTITY.to_owned(), identity);
        }
        let bytes = serde_json::to_vec(&pending).map_err(std::io::Error::other)?;
        write_private(&dir.join(PENDING), &bytes)
    }

    fn forget_pairings(&mut self) {
        for host in self
            .files
            .get_mut(HOSTS)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            host.remove("server_certificate");
        }
    }
}

/// Carries out a restore [`Contents::stage`] left, whole or not at all. Call before anything opens the
/// folder. Each file it replaces is kept as `<name>.before-restore`. Another window may be open: it
/// holds the same lock for its saves, and puts only its own later changes into the restored files.
pub fn apply_pending(dir: &Path) -> Result<bool, RestoreError> {
    let waits = || !matches!(dir.join(PENDING).try_exists(), Ok(false));
    if !waits() {
        return Ok(false);
    }
    let Ok(_turn) = turn(dir, LAST_WAIT) else {
        // The other one may be a start that carries it out.
        if !waits() {
            return Ok(false);
        }
        forget(dir);
        return Err(std::io::Error::other("another window kept the files busy").into());
    };
    // Read under the lock: another start may have carried it out meanwhile.
    let restored: Result<bool, RestoreError> = match read(dir, PENDING) {
        Ok(None) => return Ok(false),
        Ok(Some(Value::Object(files))) if files.is_empty() => Ok(false),
        Ok(Some(Value::Object(files))) => replace(dir, files, put_in_place).map(|()| true),
        Ok(Some(_)) => Err(std::io::Error::other("the waiting restore is damaged").into()),
        Err(e) => Err(e.into()),
    };
    forget(dir);
    restored
}

/// Removes the waiting restore, or empties it where a program has it open.
fn forget(dir: &Path) {
    let path = dir.join(PENDING);
    match unless_held(|| std::fs::remove_file(&path)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            if let Err(e) = write_private(&path, b"{}") {
                eprintln!("nightjar: cannot remove {}: {e}", path.display());
            }
        }
        _ => {}
    }
}

/// One file of a restore.
struct Step {
    file: PathBuf,
    /// The backup's contents, written beside the file.
    new: PathBuf,
    bytes: Vec<u8>,
    /// The copy of what the file held; None where there was no file.
    old: Option<PathBuf>,
}

/// Replaces the files of `dir` by `files`. Everything that needs room on the disk comes first, so a
/// full one replaces nothing; `put` then renames each new file into place. If one can't be, those
/// before it get their old contents back. A file that has the backup's contents already may have them
/// from a try that was cut off, so a failure then doesn't count as everything being as before.
fn replace(
    dir: &Path,
    mut files: Map<String, Value>,
    put: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), RestoreError> {
    files.retain(|name, _| name == IDENTITY || FILES.contains(&name.as_str()));
    for (name, value) in &mut files {
        if *name != IDENTITY {
            without_local_settings(value);
        }
    }
    keep_local_settings(dir, &mut files);
    let cut_off = files.iter().any(|(name, value)| {
        let bytes = super::files::stored_text(name, value).map(String::into_bytes);
        bytes.is_ok_and(|bytes| std::fs::read(dir.join(name)).is_ok_and(|had| had == bytes))
    });
    let mut steps = Vec::new();
    let done = prepare(dir, &files, &mut steps)
        .map_err(RestoreError::from)
        .and_then(|()| put_all(&steps, put))
        .map_err(|e| RestoreError {
            as_before: e.as_before && !cut_off,
            ..e
        });
    if done.is_err() {
        // The key may be in one of them.
        for step in &steps {
            let _ = std::fs::remove_file(&step.new);
        }
        return done;
    }
    for step in &steps {
        if let Err(e) = back_up_copy(&step.file, &step.bytes) {
            eprintln!("nightjar: {e}");
        }
    }
    Ok(())
}

/// Preserve local assistant permissions and global commands. Restored PCs may be different.
fn keep_local_settings(dir: &Path, files: &mut Map<String, Value>) {
    if let Some(restored) = files.get_mut(HOSTS).and_then(Value::as_array_mut)
        && let Ok(Some(Value::Array(here))) = read(dir, HOSTS)
    {
        for pc in restored {
            let Some(id) = pc["unique_id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            if let Some(choices) = here
                .iter()
                .find(|old| old["unique_id"] == id)
                .and_then(|old| old.get("app_profiles"))
            {
                pc["app_profiles"] = choices.clone();
            }
        }
    }
    let Some(settings) = files.get_mut(SETTINGS).and_then(Value::as_object_mut) else {
        return;
    };
    let here = read(dir, SETTINGS).ok().flatten().unwrap_or_default();
    for key in ASSISTANT_KEYS
        .into_iter()
        .chain(nightjar_policy::client_commands::KEYS)
        .chain(["controller_button_combos"])
    {
        match here.get(key) {
            Some(value) => settings.insert(key.to_owned(), value.clone()),
            None => settings.remove(key),
        };
    }
}

fn prepare(dir: &Path, files: &Map<String, Value>, steps: &mut Vec<Step>) -> std::io::Result<()> {
    for (name, value) in files {
        let file = dir.join(name);
        let old = if file.try_exists()? {
            Some(back_up(&file, "before-restore")?)
        } else {
            None
        };
        let new = dir.join(format!("{name}.restoring"));
        let bytes = super::files::stored_text(name, value)
            .map_err(std::io::Error::other)?
            .into_bytes();
        write_private(&new, &bytes)?;
        steps.push(Step {
            file,
            new,
            bytes,
            old,
        });
    }
    Ok(())
}

fn put_all(
    steps: &[Step],
    put: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), RestoreError> {
    for (n, step) in steps.iter().enumerate() {
        let Err(e) = put(&step.new, &step.file) else {
            continue;
        };
        let mut as_before = true;
        for replaced in &steps[..n] {
            let back = match &replaced.old {
                Some(old) => put(old, &replaced.file),
                None => std::fs::remove_file(&replaced.file),
            };
            if let Err(e) = back {
                eprintln!("nightjar: cannot put {} back: {e}", replaced.file.display());
                as_before = false;
            }
        }
        let why = std::io::Error::new(e.kind(), format!("{}: {e}", step.file.display()));
        return Err(RestoreError { why, as_before });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "nightjar-backup-{name}-{}-{next}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn put(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }
        fn json(&self, name: &str) -> Value {
            read(&self.0, name).unwrap().unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const HOST: &str =
        r#"[{"unique_id":"A","name":"Den","server_certificate":"PC","settings":{"fps":120}}]"#;

    fn identity(certificate: &str) -> String {
        format!(r#"{{"unique_id":"1","certificate_pem":"{certificate}","private_key_pem":"KEY"}}"#)
    }

    fn old_device() -> Folder {
        let old = Folder::new("old");
        old.put(HOSTS, HOST);
        old.put("settings.json", r#"{"fps":90}"#);
        old.put(IDENTITY, &identity("OLD"));
        old.put("recent.json", "[]");
        old
    }

    fn backup(of: &Folder, with_pairings: bool) -> Contents {
        let bytes = collect(&of.0, with_pairings, "8.0.2", 1).unwrap();
        Contents::parse(&bytes, |_| true).unwrap()
    }

    #[test]
    fn plugin_backup_restores_choice_and_view_without_trial_or_guard() {
        use crate::config::Store;
        use crate::config::{CardSize, HomeLayout, PluginView};
        use nightjar_policy::plugin::{Choice, Event};
        let old = Folder::new("plugin-source");
        let new = Folder::new("plugin-target");
        let store = Store::at(old.0.clone()).unwrap();
        let mut state = store.plugin_state();
        let choice = Choice {
            id: "ledger".into(),
            ..Choice::default()
        };
        state.apply(Event::Use { choice }, 5, false);
        state.apply(
            Event::Try {
                choice: Choice::default(),
            },
            7,
            false,
        );
        store.save_plugin_state(&state).unwrap();
        old.put("plugin-view.json", r#"{"library":"rows"}"#);
        assert!(store.plugin_view("ledger").is_none());
        let ledger = PluginView {
            layout: HomeLayout::Grid,
            size: CardSize::Small,
            ..PluginView::default()
        };
        let panorama = PluginView {
            layout: HomeLayout::List,
            ..PluginView::default()
        };
        store.save_plugin_view("ledger", ledger).unwrap();
        store.save_plugin_view("panorama", panorama).unwrap();
        assert!(store.plugin_state().trial.is_none());
        assert_eq!(store.plugin_state().guard.started_ms, Some(5));
        backup(&old, false).stage(&new.0, false).unwrap();
        assert!(apply_pending(&new.0).unwrap());
        let target = Store::at(new.0.clone()).unwrap();
        assert_eq!(target.plugin_state().saved.id, "ledger");
        assert_eq!(target.plugin_view("ledger"), Some(ledger));
        assert_eq!(target.plugin_view("panorama"), Some(panorama));
        assert!(target.plugin_view("almanac").is_none());
        assert!(target.plugin_state().guard.started_ms.is_none());
    }

    #[test]
    fn a_new_device_gets_the_settings_and_with_the_key_the_pairings() {
        let old = old_device();
        let new = Folder::new("new-paired");
        new.put("settings.json", r#"{"fps":60}"#);
        new.put(IDENTITY, &identity("NEW"));
        let contents = backup(&old, true);
        assert!(contents.has_pairings());
        assert_eq!(contents.pcs(), 1);
        contents.stage(&new.0, true).unwrap();
        assert_eq!(
            new.json("settings.json")["fps"],
            60,
            "not before the next start"
        );
        assert!(apply_pending(&new.0).unwrap());
        assert_eq!(new.json("settings.json")["fps"], 90);
        assert_eq!(new.json("settings.json.before-restore")["fps"], 60);
        assert_eq!(new.json(HOSTS)[0]["server_certificate"], "PC");
        assert_eq!(new.json(IDENTITY)["certificate_pem"], "OLD");
        assert!(!new.0.join("recent.json").exists());
        assert!(!apply_pending(&new.0).unwrap(), "once");
    }

    #[test]
    fn without_the_key_another_devices_pcs_come_unpaired_and_its_own_stay_paired() {
        let old = old_device();
        let bytes = collect(&old.0, false, "8.0.2", 1).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("KEY"));

        let new = Folder::new("new-unpaired");
        new.put(IDENTITY, &identity("NEW"));
        backup(&old, false).stage(&new.0, true).unwrap();
        apply_pending(&new.0).unwrap();
        assert_eq!(new.json(HOSTS)[0]["name"], "Den");
        assert!(new.json(HOSTS)[0].get("server_certificate").is_none());
        assert_eq!(new.json(IDENTITY)["certificate_pem"], "NEW");

        let kept = backup(&old, false);
        old.put(HOSTS, "[]");
        kept.stage(&old.0, false).unwrap();
        apply_pending(&old.0).unwrap();
        assert_eq!(old.json(HOSTS)[0]["server_certificate"], "PC");
    }

    /// Neither then nor at a later start, when it would undo what was changed since.
    #[test]
    fn a_restore_does_not_write_while_another_window_does() {
        let new = Folder::new("beside-a-save");
        new.put("settings.json", r#"{"fps":60}"#);
        backup(&old_device(), false).stage(&new.0, false).unwrap();
        let Ok(Some(other)) = turn(&new.0, LAST_WAIT) else {
            panic!("the other window's lock");
        };
        assert!(apply_pending(&new.0).unwrap_err().as_before);
        assert_eq!(new.json("settings.json")["fps"], 60, "nothing is written");
        drop(other);
        assert!(!apply_pending(&new.0).unwrap());
        assert_eq!(new.json("settings.json")["fps"], 60);
    }

    impl Folder {
        /// The files of the store and their contents, without the copies kept beside them.
        fn state(&self) -> Vec<(&'static str, Option<Vec<u8>>)> {
            FILES
                .into_iter()
                .chain([IDENTITY])
                .map(|name| (name, std::fs::read(self.0.join(name)).ok()))
                .collect()
        }
        fn has_leftovers(&self) -> bool {
            std::fs::read_dir(&self.0).unwrap().any(|entry| {
                let name = entry.unwrap().file_name();
                let name = name.to_string_lossy();
                name == PENDING || name.ends_with(".restoring") || name.ends_with(".tmp")
            })
        }
    }

    /// A device with some of the backup's files and without `controllers.json`, and the backup.
    fn half_set_up(name: &str) -> (Folder, Contents) {
        let old = old_device();
        old.put("controllers.json", "{}");
        let new = Folder::new(name);
        new.put(HOSTS, r#"[{"unique_id":"B","name":"Mine"}]"#);
        new.put(SETTINGS, r#"{"fps":60}"#);
        new.put(IDENTITY, &identity("NEW"));
        (new, backup(&old, true))
    }

    #[test]
    fn a_restore_that_cannot_write_a_file_replaces_none_and_is_not_tried_again() {
        let (new, contents) = half_set_up("in-the-way");
        // Nothing can be read from it or put in its place.
        std::fs::create_dir(new.0.join(SETTINGS).with_extension("json.restoring")).unwrap();
        let before = new.state();
        contents.stage(&new.0, true).unwrap();
        assert!(apply_pending(&new.0).unwrap_err().as_before);
        assert_eq!(new.state(), before);
        std::fs::remove_dir(new.0.join("settings.json.restoring")).unwrap();
        assert!(!new.has_leftovers());
        new.put(SETTINGS, r#"{"fps":75}"#);
        assert!(!apply_pending(&new.0).unwrap(), "not over a later change");
        assert_eq!(new.json(SETTINGS)["fps"], 75);
    }

    #[test]
    fn a_restore_that_fails_midway_puts_the_old_files_back() {
        let (new, contents) = half_set_up("midway");
        let before = new.state();
        contents.stage(&new.0, true).unwrap();
        let Some(Value::Object(files)) = read(&new.0, PENDING).unwrap() else {
            panic!("the waiting restore");
        };
        // The last of them, so that every other one is in place already.
        let last = files.keys().next_back().unwrap().clone();
        let fails = |from: &Path, to: &Path| {
            if to.ends_with(&last) {
                assert_eq!(new.json(HOSTS)[0]["name"], "Den", "midway");
                assert!(new.0.join("controllers.json").exists());
                return Err(std::io::Error::other("held by another program"));
            }
            put_in_place(from, to)
        };
        let error = replace(&new.0, files.clone(), fails).unwrap_err();
        assert!(error.as_before && error.why.to_string().contains(&last));
        assert_eq!(new.state(), before);
        forget(&new.0);
        assert!(!new.has_leftovers());

        // One that can't be put back either: the player hears of it, and its copy stays.
        let stuck = |from: &Path, to: &Path| {
            if to.ends_with(&last) || from.to_string_lossy().contains("hosts.json.before") {
                return Err(std::io::Error::other("held by another program"));
            }
            put_in_place(from, to)
        };
        assert!(!replace(&new.0, files, stuck).unwrap_err().as_before);
        assert_eq!(new.json("hosts.json.before-restore")[0]["name"], "Mine");
    }

    /// The power fails between two files, and at the next start one can't be replaced.
    #[test]
    fn a_restore_that_was_cut_off_and_then_fails_does_not_say_all_is_as_before() {
        let (new, contents) = half_set_up("cut-off");
        contents.stage(&new.0, true).unwrap();
        let Some(Value::Object(files)) = read(&new.0, PENDING).unwrap() else {
            panic!("the waiting restore");
        };
        // The PCs are the backup's already, the settings are still the old ones.
        let hosts = new.0.join(HOSTS);
        back_up(&hosts, "before-restore").unwrap();
        std::fs::write(&hosts, serde_json::to_vec_pretty(&files[HOSTS]).unwrap()).unwrap();
        let held = |from: &Path, to: &Path| {
            if to.ends_with(SETTINGS) {
                return Err(std::io::Error::other("held by another program"));
            }
            put_in_place(from, to)
        };
        assert!(!replace(&new.0, files, held).unwrap_err().as_before);
        assert_eq!(new.json("hosts.json.before-restore")[0]["name"], "Mine");
        assert_eq!(new.json(SETTINGS)["fps"], 60);
    }

    /// The question before a restore speaks of settings, not of other programs using the PCs.
    #[test]
    fn a_restore_leaves_computer_use_as_it_is_on_this_device() {
        let [_, _, _, _, reads, enabled, asks] = ASSISTANT_KEYS;
        let old = Folder::new("computer-use-from");
        for (here, theirs) in [
            (r#"{"fps":60}"#.to_owned(), (true, false)),
            (
                format!(r#"{{"{enabled}":false,"{asks}":true}}"#),
                (true, false),
            ),
            (
                format!(r#"{{"{reads}":true,"{enabled}":true,"{asks}":false}}"#),
                (false, true),
            ),
        ] {
            let (use_it, ask) = theirs;
            old.put(
                SETTINGS,
                &format!(r#"{{"fps":90,"{reads}":{use_it},"{enabled}":{use_it},"{asks}":{ask}}}"#),
            );
            let new = Folder::new("computer-use-to");
            new.put(SETTINGS, &here);
            backup(&old, false).stage(&new.0, false).unwrap();
            assert!(apply_pending(&new.0).unwrap());
            let (now, here) = (
                new.json(SETTINGS),
                serde_json::from_str::<Value>(&here).unwrap(),
            );
            assert_eq!(now["fps"], 90);
            for key in ASSISTANT_KEYS {
                assert_eq!(now.get(key), here.get(key), "{key}");
            }
        }
        // A new device has no settings yet: off, and asked about.
        let new = Folder::new("computer-use-new");
        old.put(SETTINGS, &format!(r#"{{"{enabled}":true,"{asks}":false}}"#));
        backup(&old, false).stage(&new.0, false).unwrap();
        assert!(apply_pending(&new.0).unwrap());
        assert_eq!(new.json(SETTINGS), serde_json::json!({}));
    }

    /// The store leaves out what it can't read, so such a file would come out empty here.
    #[test]
    fn a_backup_whose_entries_cannot_be_read_is_refused_before_anything_is_replaced() {
        let of = |name: &str, value: &str| {
            let text = format!(
                r#"{{"schemaVersion":1,"sections":{{"desktopFiles":{{"{name}":{value}}}}}}}"#
            );
            Contents::parse(text.as_bytes(), |_| true).map(|contents| contents.pcs())
        };
        for (name, value) in [
            (HOSTS, r#"[1,"PC",{"unique_id":7}]"#),
            (SETTINGS, r#"{"fps":"fast"}"#),
            ("profiles.json", r#"{"entries":"none"}"#),
            ("controllers.json", r#"{"pad":4}"#),
            ("shortcuts.json", r#"{"version":1,"data":[{"id":3}]}"#),
            (PAD_SHORTCUTS_FILE, r#"{"version":1,"data":7}"#),
            (HOTKEYS_FILE, r#"{"bindings":{}}"#),
            ("favourites.json", "[3]"),
            ("hidden-games.json", r#"["game"]"#),
        ] {
            assert_eq!(of(name, value), Err(ContentsError::Damaged), "{name}");
        }
        // One bad entry costs only itself, and isn't counted.
        assert_eq!(of(HOSTS, r#"[{"unique_id":"A"},{"unique_id":7}]"#), Ok(1));
        assert_eq!(of(SETTINGS, r#"{"fps":"fast","hdr":true}"#), Ok(0));
        for empty in [HOSTS, "favourites.json", "hidden-games.json"] {
            assert_eq!(of(empty, "[]"), Ok(0), "{empty}");
        }
    }

    #[test]
    fn a_backup_lets_no_assistant_in() {
        let old = Folder::new("assistants-old");
        old.put(
            "settings.json",
            r#"{"fps":90,"mcp_allow_requests":true,"assistant_safety":{"rate":7},"mcp_troubleshooting_enabled":true,"mcp_computer_use_enabled":true,"mcp_require_session_approval":false,"mcp_max_actions_per_sec":5}"#,
        );
        old.put(
            HOSTS,
            r#"[{"name":"Den","settings":{"fps":120,"mcp_computer_use_enabled":true}},{"name":"Loft","settings":{"fps":60,"mcp_computer_use_enabled":true}}]"#,
        );
        let new = Folder::new("assistants-new");
        let contents = backup(&old, false);
        let mut here = Settings::default();
        assert!(contents.assistants(&here), "the player is told");
        // What this device allowed itself stays, so nothing comes back off.
        here.mcp_allow_requests = true;
        assert!(!contents.assistants(&here));
        contents.stage(&new.0, false).unwrap();
        apply_pending(&new.0).unwrap();
        assert_eq!(new.json("settings.json"), serde_json::json!({"fps": 90}));
        assert_eq!(
            new.json(HOSTS)[0]["settings"],
            serde_json::json!({"fps": 120})
        );
        // The first PC that let one in does not end the search.
        assert_eq!(
            new.json(HOSTS)[1]["settings"],
            serde_json::json!({"fps": 60})
        );
        let settings: crate::config::Settings =
            serde_json::from_value(new.json("settings.json")).unwrap();
        assert!(!settings.mcp_allow_requests);
        assert!(settings.mcp_guard_config().require_session_approval);

        // Switches that were off already are no news.
        old.put(HOSTS, "[]");
        old.put(
            "settings.json",
            r#"{"mcp_troubleshooting_enabled":false,"mcp_require_session_approval":true}"#,
        );
        assert!(!backup(&old, false).assistants(&Settings::default()));
    }

    #[test]
    fn a_player_can_leave_the_key_in_the_backup() {
        let old = old_device();
        let new = Folder::new("declined");
        new.put(IDENTITY, &identity("NEW"));
        backup(&old, true).stage(&new.0, false).unwrap();
        apply_pending(&new.0).unwrap();
        assert_eq!(new.json(IDENTITY)["certificate_pem"], "NEW");
        assert!(new.json(HOSTS)[0].get("server_certificate").is_none());
    }

    #[test]
    fn only_known_files_of_the_right_shape_are_taken() {
        let of = |sections: &str| {
            Contents::parse(
                format!(r#"{{"schemaVersion":1,"sections":{{{sections}}}}}"#).as_bytes(),
                |_| true,
            )
            .map(|contents| contents.files.len())
        };
        assert_eq!(
            of(r#""desktopFiles":{"settings.json":{},"../evil.json":{},"identity.json":{}}"#),
            Ok(1)
        );
        assert_eq!(
            of(r#""defaultPreferences":{}"#),
            Err(ContentsError::OtherApp),
            "Android's"
        );
        assert_eq!(
            of(r#""desktopFiles":{"hosts.json":{}}"#),
            Err(ContentsError::Damaged)
        );
        assert_eq!(of(r#""desktopFiles":{}"#), Err(ContentsError::Damaged));
        assert_eq!(
            Contents::parse(br#"{"schemaVersion":2}"#, |_| true).err(),
            Some(ContentsError::Newer)
        );
        assert_eq!(
            Contents::parse(b"x", |_| true).err(),
            Some(ContentsError::Damaged)
        );
    }

    #[test]
    fn a_key_that_does_not_fit_refuses_the_whole_backup() {
        let of = |identity: &str, fits: fn(&IdentityFile) -> bool| {
            let text = format!(
                r#"{{"schemaVersion":1,"sections":{{"desktopFiles":{{"settings.json":{{}}}},"desktopIdentity":{identity}}}}}"#
            );
            Contents::parse(text.as_bytes(), fits).map(|contents| contents.has_pairings())
        };
        assert_eq!(of(&identity("OLD"), |_| true), Ok(true));
        assert_eq!(of(&identity("OLD"), |_| false), Err(ContentsError::Damaged));
        for not_one in [r#""text""#, "[]", r#"{"certificate_pem":"OLD"}"#] {
            assert_eq!(
                of(not_one, |_| true),
                Err(ContentsError::Damaged),
                "{not_one}"
            );
        }
    }

    /// Whatever a player has set up here, these never leave the device in a backup.
    #[test]
    fn the_pin_lock_and_other_secrets_stay_behind() {
        let old = old_device();
        for name in [
            "pin_lock.json",
            "game_info_keys.json",
            "wake-relay-keys.json",
            "open_play.json",
            "identity.json.before-moonlight",
        ] {
            old.put(name, r#"{"x":"STAYS"}"#);
        }
        old.put(PAD_SHORTCUTS_FILE, r#"{"version":1,"data":[]}"#);
        let bytes = collect(&old.0, true, "8.1.0", 1).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("STAYS"));
        assert!(text.contains(PAD_SHORTCUTS_FILE));
        for name in ["pin_lock.json", "open_play.json"] {
            assert!(!FILES.contains(&name));
        }
    }

    #[test]
    fn game_profile_restore_keeps_local_choices_for_the_same_pc() {
        let here = Folder::new("local-profile");
        here.put(HOSTS,r#"[{"unique_id":"A","name":"Den","app_profiles":{"id:7":{"id":2,"name":"Desk","uuid":""}}}]"#);
        backup(&here, false).stage(&here.0, false).unwrap();
        assert!(apply_pending(&here.0).unwrap());
        assert_eq!(here.json(HOSTS)[0]["app_profiles"]["id:7"]["name"], "Desk");
    }

    #[test]
    fn game_profile_choices_never_travel_with_hosts() {
        let old = Folder::new("game-profile");
        old.put(HOSTS, r#"[{"unique_id":"A","name":"Den","app_profiles":{"id:7":{"id":2,"name":"Desk","uuid":""}},"app_settings":{"id:7":{"fps":90}}}]"#);
        let plain = collect(&old.0, false, "9", 1).unwrap();
        assert!(!String::from_utf8_lossy(&plain).contains("app_profiles"));
        let mut forged: Value = serde_json::from_slice(&plain).unwrap();
        forged["sections"]["desktopFiles"][HOSTS][0]["app_profiles"] =
            serde_json::json!({"id:7":9});
        let new = Folder::new("game-profile-in");
        Contents::parse(&serde_json::to_vec(&forged).unwrap(), |_| true)
            .unwrap()
            .stage(&new.0, false)
            .unwrap();
        assert!(apply_pending(&new.0).unwrap());
        assert!(new.json(HOSTS)[0].get("app_profiles").is_none());
        assert_eq!(new.json(HOSTS)[0]["app_settings"]["id:7"]["fps"], 90);
    }

    #[test]
    fn a_backup_never_carries_client_commands_in_or_out() {
        let old = Folder::new("commands-out");
        old.put(
            SETTINGS,
            r#"{"fps":90,"client_command_start":"run-secret","client_command_end":"undo-secret","client_command_wait":true}"#,
        );
        old.put(
            HOSTS,
            r#"[{"unique_id":"A","name":"Den","settings":{"client_command_start":"pc-secret"},"app_settings":{"id:7":{"client_command_end":"game-secret"}}}]"#,
        );
        old.put(
            "profiles.json",
            r#"{"entries":[{"id":1,"name":"Travel","settings":{"fps":60,"client_command_start":"profile-secret"}}]}"#,
        );
        let plain = collect(&old.0, false, "8.1.0", 1).unwrap();
        let text = String::from_utf8(plain).unwrap();
        for secret in [
            "run-secret",
            "undo-secret",
            "pc-secret",
            "game-secret",
            "profile-secret",
            "client_command",
        ] {
            assert!(!text.contains(secret), "{secret} left in the backup");
        }

        // A crafted backup with commands restores none of them.
        let crafted = r#"{"schemaVersion":1,"sections":{"desktopFiles":{
            "settings.json":{"fps":90,"client_command_start":"run-secret","client_command_end":"undo-secret","client_command_wait":true},
            "hosts.json":[{"unique_id":"A","name":"Den","settings":{"client_command_start":"pc-secret"},"app_settings":{"id:7":{"client_command_end":"game-secret"}}}],
            "profiles.json":{"entries":[{"id":1,"name":"Travel","settings":{"fps":60,"client_command_start":"profile-secret"}}]}
        }}}"#;
        let contents = Contents::parse(crafted.as_bytes(), |_| true).unwrap();
        let new = Folder::new("commands-in");
        contents.stage(&new.0, false).unwrap();
        assert!(apply_pending(&new.0).unwrap());
        let settings = new.json(SETTINGS);
        assert_eq!(settings["fps"], 90);
        assert!(settings.get("client_command_start").is_none());
        assert!(settings.get("client_command_end").is_none());
        assert!(settings.get("client_command_wait").is_none());
        let hosts = new.json(HOSTS);
        assert!(hosts[0]["settings"].get("client_command_start").is_none());
        assert!(
            hosts[0]["app_settings"]["id:7"]
                .get("client_command_end")
                .is_none()
        );
        let profiles = new.json("profiles.json");
        assert!(
            profiles["entries"][0]["settings"]
                .get("client_command_start")
                .is_none()
        );
        assert_eq!(profiles["entries"][0]["settings"]["fps"], 60);
        new.put(SETTINGS,r#"{"client_command_start":"local","client_command_end":"here","client_command_wait":true}"#);
        Contents::parse(crafted.as_bytes(), |_| true)
            .unwrap()
            .stage(&new.0, false)
            .unwrap();
        assert!(apply_pending(&new.0).unwrap());
        let kept = new.json(SETTINGS);
        assert_eq!(kept["client_command_start"], "local");
        assert_eq!(kept["client_command_end"], "here");
        assert_eq!(kept["client_command_wait"], true);
    }

    #[test]
    fn a_backup_never_carries_button_combos_in_or_out() {
        let old = Folder::new("pad-combos-out");
        let combo = r#"{"version":1,"data":[{"buttons":["paddle1","paddle2"],"target":"guide"}]}"#;
        old.put(
            SETTINGS,
            &serde_json::json!({"fps": 90, "controller_button_combos": combo}).to_string(),
        );
        let plain = collect(&old.0, false, "9", 1).unwrap();
        assert!(!String::from_utf8_lossy(&plain).contains("controller_button_combos"));

        let new = Folder::new("pad-combos-in");
        let local =
            r#"{"version":1,"data":[{"buttons":["paddle3","paddle4"],"target":"quick_access"}]}"#;
        new.put(
            SETTINGS,
            &serde_json::json!({"controller_button_combos": local}).to_string(),
        );
        let crafted = serde_json::json!({
            "schemaVersion": 1,
            "appVersionName": "9",
            "exportedAtMs": 1,
            "sections": {
                "desktopFiles": {
                    SETTINGS: {"fps": 120, "controller_button_combos": combo}
                }
            }
        })
        .to_string();
        Contents::parse(crafted.as_bytes(), |_| true)
            .unwrap()
            .stage(&new.0, false)
            .unwrap();
        assert!(apply_pending(&new.0).unwrap());
        let restored = new.json(SETTINGS);
        assert_eq!(restored["fps"], 120);
        assert_eq!(restored["controller_button_combos"], local);
    }

    #[test]
    fn a_file_that_cannot_be_read_fails_the_backup() {
        let old = old_device();
        old.put(HOSTS, "{ not json");
        assert!(collect(&old.0, false, "8.0.2", 1).is_err());
        old.put(HOSTS, "[1]");
        assert!(collect(&old.0, false, "8.0.2", 1).is_err());
    }
}
