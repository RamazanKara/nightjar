//! Persistent JSON config directory store, atomic private writes, and recovery backups.

mod game_pads;
pub(super) mod plugin;
pub use game_pads::{GamePads, PadPreset};
pub use plugin::PluginView;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nightjar_policy::http::NativeLibrary;
use nightjar_policy::onscreen_pad::PadLayout;
use serde::{Deserialize, Serialize};

use super::files::{Files, Kind, LAST_WAIT, turn};
use super::kinds::{
    COLOR_LUTS, CONTROLLERS, FAVOURITES, HDR_CALIBRATIONS, HIDDEN_GAMES, HOSTS, HOTKEYS, OSC_BELOW,
    OSC_BELOW_PORTRAIT, OSC_LANDSCAPE, OSC_PORTRAIT, PAD_SHORTCUTS, PROFILES, RECENTS, SETTINGS,
    SHORTCUTS, each_hosts_settings,
};
use super::{HostRecord, Identity, Profile, Profiles, ScanUntrusted, Settings};
use crate::menu_button_place::MenuButtonPlace;
use crate::notify_internet_enabled;
pub use crate::{downloads_dir, register_internet_hook};
pub use nightjar_policy::console::{
    CLASSIC_APPS_VERSION, ClassicApp, ClassicApps, Favourite, OpenGame, OpenPlayState,
    RECENT_LIMIT, Recent, parse_favourites, remember, set_hidden, toggle_favourite,
};

/// The config files as one window has them. Another window may write the same files, so a save of
/// a shared one (`files.rs`) writes what changed since this store last read or saved it: what a read
/// returns is what the window goes on with. To only look, open another store. Clones are the same
/// window.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    files: Arc<Files>,
    /// The second screen's process (`second_screen.rs`) reads the files and leaves them as the
    /// first screen's process writes them.
    read_only: bool,
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(e) => {
            eprintln!("nightjar: ignoring {}: {e}", path.display());
            None
        }
    }
}

/// Retains only valid array elements when reading partially damaged list files (such as `recent.json`).
fn keep_readable_array<T: for<'de> Deserialize<'de>>(value: &mut serde_json::Value) {
    let Some(items) = value.as_array_mut() else {
        *value = serde_json::Value::Array(Vec::new());
        return;
    };
    items.retain(|item| serde_json::from_value::<T>(item.clone()).is_ok());
}

/// Removes from a settings object the values this version can't read (one a newer version wrote,
/// or a hand edit), so one of them doesn't cost the others. Anything but an object becomes empty.
pub(super) fn keep_readable_settings(values: &mut serde_json::Value) {
    let Some(map) = values.as_object_mut() else {
        *values = serde_json::Value::Object(serde_json::Map::new());
        return;
    };
    map.retain(|key, value| {
        let one = serde_json::Map::from_iter([(key.clone(), value.clone())]);
        let readable = serde_json::from_value::<Settings>(serde_json::Value::Object(one)).is_ok();
        if !readable {
            eprintln!("nightjar: leaving out the setting {key}: this version can't read {value}");
        }
        readable
    });
}

/// profiles.json with each profile's unreadable settings left out, then the profiles that still
/// can't be read, so one of them doesn't cost the others.
pub(super) fn keep_readable_profiles(profiles: &mut serde_json::Value) {
    each_profiles_settings(profiles, keep_readable_settings);
    let Some(map) = profiles.as_object_mut() else {
        return;
    };
    let mut ids = Vec::new();
    if let Some(entries) = map.get_mut("entries").and_then(|e| e.as_array_mut()) {
        let readable = |entry: &serde_json::Value| Profile::deserialize(entry).is_ok();
        for entry in entries.iter_mut() {
            // What a profile can do without goes before the profile does.
            if !readable(entry)
                && let Some(fields) = entry.as_object_mut()
            {
                fields.retain(|key, value| match key.as_str() {
                    "resolution_scale_pct" => Option::<u8>::deserialize(&*value).is_ok(),
                    "display_matcher" => {
                        Option::<super::DisplayMatcher>::deserialize(&*value).is_ok()
                    }
                    _ => true,
                });
            }
        }
        entries.retain(readable);
        ids.extend(entries.iter().filter_map(|entry| entry["id"].as_u64()));
    }
    // A new profile may get a lost one's number; no rule may pick it up.
    for key in ["active", "external", "mobile", "home", "wifi"] {
        if let Some(id) = map.get_mut(key)
            && !id.as_u64().is_some_and(|id| ids.contains(&id))
        {
            *id = serde_json::Value::Null;
        }
    }
}

/// How long a `.njlut` file no list has named yet stays: another window may be importing it.
const UNNAMED_LUT_KEPT: std::time::Duration = std::time::Duration::from_secs(3600);

pub(super) fn each_profiles_settings(
    profiles: &mut serde_json::Value,
    change: fn(&mut serde_json::Value),
) {
    let entries = profiles
        .get_mut("entries")
        .and_then(serde_json::Value::as_array_mut);
    for settings in entries
        .into_iter()
        .flatten()
        .filter_map(|profile| profile.get_mut("settings"))
    {
        change(settings);
    }
}

/// Removes unreadable setting values from a `serde_json::Value` object in place.
pub fn keep_readable_settings_value(values: &mut serde_json::Value) {
    keep_readable_settings(values);
}

/// hosts.json with each PC's and game's unreadable settings left out, then the PCs that still
/// can't be read: the others keep their pairing.
pub(super) fn keep_readable_hosts(hosts: &mut serde_json::Value) {
    nightjar_policy::hosts::keep_readable_hosts(hosts, keep_readable_settings, |host| {
        serde_json::from_value::<HostRecord>(host.clone()).is_ok()
    });
}

/// controllers.json with unreadable or invalid controller entries stripped, so one corrupted
/// controller mapping never wipes every other controller's mapping.
pub(super) fn keep_readable_controller_mappings(value: &mut serde_json::Value) {
    let Some(map) = value.as_object_mut() else {
        *value = serde_json::Value::Object(serde_json::Map::new());
        return;
    };
    map.retain(|key, entry| {
        let readable = serde_json::from_value::<crate::gamepad_types::Mapping>(entry.clone())
            .is_ok_and(|mapping| mapping.valid());
        if !readable {
            eprintln!("nightjar: leaving out controller mapping {key}: unreadable or invalid");
        }
        readable
    });
}

pub(super) const HOTKEYS_FILE: &str = "stream_hotkeys.json";
/// stream_hotkeys.json's format: `{"version": 1, "bindings": {"quit": "CTRL+F9", "overlay": "off"}}`.
const HOTKEYS_VERSION: u64 = 1;

/// stream_hotkeys.json as read: the bindings this version reads, and the IDs of the entries it
/// doesn't (not a string), which the next save keeps.
pub(super) struct HotkeysFile {
    version: u64,
    bindings: nightjar_policy::shortcuts::HotkeyBindings,
    unread: Vec<String>,
}

/// The file's contents as read: none for a missing file; an error for one that can't be read or
/// isn't the format's shape.
pub(super) fn read_hotkeys(text: &std::io::Result<String>) -> Result<Option<HotkeysFile>, String> {
    let text = match text {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or("no version")?;
    let entries = value
        .get("bindings")
        .and_then(serde_json::Value::as_object)
        .ok_or("no bindings")?;
    let mut file = HotkeysFile {
        version,
        bindings: Default::default(),
        unread: Vec::new(),
    };
    for (id, entry) in entries {
        match entry.as_str() {
            Some(text) => {
                file.bindings.insert(id.clone(), text.to_string());
            }
            None => {
                file.unread.push(id.clone());
            }
        }
    }
    Ok(Some(file))
}

fn hotkeys_to_save(bindings: &nightjar_policy::shortcuts::HotkeyBindings) -> serde_json::Value {
    serde_json::json!({"version": HOTKEYS_VERSION, "bindings": bindings})
}

/// Copies `path` to `<path>.<suffix>` (`.<suffix>.2` and on beside earlier, different copies),
/// unless a copy already holds the same bytes. Returns the copy.
pub(super) fn back_up(path: &Path, suffix: &str) -> std::io::Result<PathBuf> {
    let bytes = unless_held(|| std::fs::read(path))?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for n in 1.. {
        let copy = path.with_file_name(if n == 1 {
            format!("{name}.{suffix}")
        } else {
            format!("{name}.{suffix}.{n}")
        });
        match unless_held(|| std::fs::read(&copy)) {
            Ok(earlier) if earlier == bytes => return Ok(copy),
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                write_private(&copy, &bytes)?;
                eprintln!(
                    "nightjar: copied {} to {} before replacing it",
                    path.display(),
                    copy.display()
                );
                return Ok(copy);
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!("a free name")
}

/// Opens, reads, replaces or removes a file. Windows refuses that while a program has the file for itself, as
/// virus scanners and backup programs do for a moment, so there it is tried again for up to 70 ms.
pub(super) fn unless_held<T>(work: impl Fn() -> std::io::Result<T>) -> std::io::Result<T> {
    // Only Windows refuses it; elsewhere an open file can be read and replaced.
    #[cfg(windows)]
    for wait in [10, 20, 40] {
        match work() {
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            done => return done,
        }
    }
    work()
}

pub(super) fn read_text(path: &Path) -> std::io::Result<String> {
    unless_held(|| std::fs::read_to_string(path))
}

/// Puts `from` in the place of `to`.
pub(super) fn put_in_place(from: &Path, to: &Path) -> std::io::Result<()> {
    unless_held(|| std::fs::rename(from, to))
}

#[cfg(test)]
thread_local! {
    static FILE_SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Writes `bytes` to `path` whole or not at all: a temporary file of its own name, synced to disk,
/// then renamed over `path`, so neither a crash nor a second writer leaves half a file. On Unix only
/// the user can read it (0600): the identity holds the client's private key, the PIN lock its hash.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // POSIX (both Linux and macOS): create private config files with 0600 permissions.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temporary)?;
        // POSIX (both Linux and macOS): mode above is masked by umask, so enforce 0600 explicitly.
        #[cfg(unix)]
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        file.write_all(bytes)?;
        #[cfg(test)]
        FILE_SYNCS.set(FILE_SYNCS.get() + 1);
        file.sync_all()?;
        drop(file);
        put_in_place(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Where a platform keeps copies of the config files its config directory can lose: tvOS keeps that
/// directory in `Library/Caches`, which the system empties when storage runs low. Installed once at
/// startup ([`set_backup`]); without one (every other platform) nothing is copied.
#[derive(Clone, Copy)]
pub struct Backup {
    /// Keeps the bytes of the named file; false when they could not be kept.
    pub save: fn(&str, &[u8]) -> bool,
    /// The bytes last kept for the named file.
    pub load: fn(&str) -> std::io::Result<Option<Vec<u8>>>,
    /// Removes the kept copy of the named file (e.g. when the PIN lock is cleared); false on
    /// storage failure.
    pub remove: fn(&str) -> bool,
}

static BACKUP: std::sync::OnceLock<Backup> = std::sync::OnceLock::new();

/// Installs the platform's [`Backup`]. Call before [`Store::open`], which puts back missing files.
pub fn set_backup(backup: Backup) {
    let _ = BACKUP.set(backup);
}

const TIPS_FILE: &str = "tips.json";

/// The files worth keeping a copy of: the pairing identity, the PC list, the PIN lock and what the
/// player set up. Recents, window placement and the like are left to be rebuilt.
pub const BACKED_UP_FILES: &[&str] = &[
    "identity.json",
    "hosts.json",
    crate::pin_lock::FILE,
    "settings.json",
    "profiles.json",
    "hdr-calibration.json",
    "controllers.json",
    "shortcuts.json",
    PAD_SHORTCUTS_FILE,
    HOTKEYS_FILE,
    // The game Startup screen starts: the setting itself is in settings.json.
    "open_play.json",
];

/// Which controller combo sends which saved shortcut, this device's own: never in a shortcut export.
pub(super) const PAD_SHORTCUTS_FILE: &str = "shortcut-combos.json";

/// Called after a successful write, both here and by the shared host, identity and PIN stores.
pub fn back_up_copy(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Some(backup) = BACKUP.get() else {
        return Ok(());
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if BACKED_UP_FILES.contains(&name) && !(backup.save)(name, bytes) {
        return Err(std::io::Error::other(format!(
            "could not keep a backup of {name}"
        )));
    }
    Ok(())
}

/// Called when a backed-up file (such as `pin_lock.json`) is intentionally cleared, so the
/// platform copy is removed too and does not reappear after a cache purge.
pub fn remove_backed_up_copy(path: &Path) -> std::io::Result<()> {
    let Some(backup) = BACKUP.get() else {
        return Ok(());
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if BACKED_UP_FILES.contains(&name) && !(backup.remove)(name) {
        return Err(std::io::Error::other(format!(
            "could not remove the backup of {name}"
        )));
    }
    Ok(())
}

/// Restore missing files before the shared stores open. An inaccessible Keychain must never
/// look like first launch, which would generate and save a replacement pairing key.
fn restore_backups(dir: &Path) -> std::io::Result<()> {
    let Some(backup) = BACKUP.get() else {
        return Ok(());
    };
    for name in BACKED_UP_FILES {
        let path = dir.join(name);
        if path.try_exists()? {
            // An existing file is authoritative. A failed migration (for instance an
            // oversized preferences file) must not prevent the app from opening it.
            if matches!((backup.load)(name), Ok(None))
                && let Ok(bytes) = std::fs::read(&path)
                && let Err(error) = back_up_copy(&path, &bytes)
            {
                eprintln!("nightjar: {error}");
            }
        } else if let Some(bytes) = (backup.load)(name)? {
            write_private(&path, &bytes)?;
        }
    }
    Ok(())
}

/// The platform config directory, or `NIGHTJAR_CONFIG_DIR`. Not created here.
pub fn config_dir() -> std::io::Result<PathBuf> {
    match std::env::var_os("NIGHTJAR_CONFIG_DIR") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => {
            #[cfg(any(target_os = "ios", target_os = "tvos"))]
            {
                // iOS app sandbox stores persistent app data under $HOME/Library/Application Support.
                // tvOS refuses to create it (EPERM): an Apple TV app may only write to Caches, which
                // the system can empty when storage runs low. Store::at restores missing files.
                let library = if cfg!(target_os = "tvos") {
                    "Caches"
                } else {
                    "Application Support"
                };
                if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
                    return Ok(PathBuf::from(home)
                        .join("Library")
                        .join(library)
                        .join("Nightjar"));
                }
            }
            directories::ProjectDirs::from("", "", "Nightjar")
                .map(|d| d.config_dir().to_path_buf())
                .ok_or_else(|| std::io::Error::other("no config directory"))
        }
    }
}

impl Store {
    /// The platform config directory, or `NIGHTJAR_CONFIG_DIR` (used by tests and the
    /// end-to-end harness).
    pub fn open() -> std::io::Result<Self> {
        Self::at(config_dir()?)
    }

    pub fn at(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        restore_backups(&dir)?;
        Ok(Self {
            files: Arc::new(Files::new(dir.clone())),
            dir,
            read_only: false,
        })
    }

    /// The same files, read and never written or removed: every save does nothing.
    pub fn read_only(self) -> Self {
        Self {
            read_only: true,
            ..self
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn write<T: Serialize>(&self, path: &Path, value: &T) -> std::io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        self.files.check_writable(path)?;
        let text = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
        write_private(path, text.as_bytes())?;
        back_up_copy(path, text.as_bytes())
    }

    /// Copies a file the next save would replace; without the copy, that save would cost what
    /// this version can't read, so the file is left as it is.
    fn keep_a_copy(&self, path: &Path, suffix: &str) {
        if !self.read_only
            && let Err(e) = back_up(path, suffix)
        {
            eprintln!(
                "nightjar: could not keep a copy of {}, so it is left as it is: {e}",
                path.display()
            );
            self.leave_as_it_is(path);
        }
    }

    /// Records that `path` could not be read and must not be replaced.
    fn leave_as_it_is(&self, path: &Path) {
        self.files.leave_as_it_is(path);
    }

    /// Saves this window's changes to a shared file.
    fn save(&self, kind: &'static Kind, now: &impl Serialize) -> std::io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        let now = serde_json::to_value(now).map_err(std::io::Error::other)?;
        self.files.save(kind, now)
    }

    /// Writes the saves that waited for another window's to end, and says if one can't be written.
    /// Call it before the process ends, or hands over to one that reads the files.
    pub fn finish_saves(&self) -> std::io::Result<()> {
        self.files.finish()
    }

    /// Runs `tell`, on another thread, when a save fails that waited for another window's and so
    /// counted as done. [`Self::failed_late`] says so then.
    pub fn on_late_failure(&self, tell: impl Fn() + Send + Sync + 'static) {
        self.files.on_late_failure(tell);
    }

    /// Whether such a save failed since the last call.
    pub fn failed_late(&self) -> bool {
        self.files.failed_late()
    }

    /// Runs `work` while no other window writes to the folder. It must not save through this store.
    pub fn alone<T>(&self, work: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        let _turn = turn(&self.dir, LAST_WAIT)?;
        work()
    }

    /// Whether a PC is paired as the file has it, in any window. A file that can't be read may hold
    /// one.
    pub fn has_paired_pc_saved(&self) -> bool {
        let text = match read_text(&self.dir.join(HOSTS.name)) {
            Ok(text) => text,
            Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
        };
        let Ok(serde_json::Value::Array(pcs)) = serde_json::from_str(&text) else {
            return true;
        };
        pcs.iter().any(|pc| pc["server_certificate"].is_string())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Reads a file other windows write too, like [`Self::read_or_keep_readable`].
    fn read_shared<T: Default + Serialize + for<'de> Deserialize<'de>>(
        &self,
        kind: &'static Kind,
        keep_readable: fn(&mut serde_json::Value),
    ) -> T {
        self.read_layers(kind, keep_readable, |_, _| {})
    }

    /// [`Self::read_shared`] for the PCs and the profiles, which have settings of their own (`each`
    /// goes through them). Up to 8.3 USB forwarding could be on for one of them while Automatic was
    /// off for all. The fold of that switch (`migrate::fold_usb_forwarding`) turns Automatic on for
    /// it, so the switch goes before.
    fn read_layers<T: Default + Serialize + for<'de> Deserialize<'de>>(
        &self,
        kind: &'static Kind,
        keep_readable: fn(&mut serde_json::Value),
        each: fn(&mut serde_json::Value, fn(&mut serde_json::Value)),
    ) -> T {
        let text = read_text(&self.dir.join(kind.name));
        let old = |text: &&String| text.contains("\"usb_forwarding\"");
        let without = text.as_ref().ok().filter(old).and_then(|text| {
            let settings = read_text(&self.dir.join(SETTINGS.name)).ok()?;
            let settings: serde_json::Value = serde_json::from_str(&settings).ok()?;
            // Saved since: an "off" there may be the fold of its own switch.
            let off = settings.get("usb_forwarding").is_some()
                && settings["usb_auto_forwarding"] == serde_json::Value::Bool(false);
            let mut layers = serde_json::from_str(text).ok().filter(|_| off)?;
            each(&mut layers, |layer| {
                if let Some(layer) = layer.as_object_mut()
                    && layer.get("usb_forwarding") == Some(&serde_json::Value::Bool(true))
                {
                    layer.remove("usb_forwarding");
                }
            });
            Some(Ok(layers.to_string()))
        });
        let value = self.readable(kind.name, without.as_ref().unwrap_or(&text), keep_readable);
        self.files.has_read(kind, &value, text.ok());
        value
    }

    /// Reads `name`, or the default when there is none. A file this version can't read whole is
    /// first copied to `<name>.bad`, because the next save replaces it; then it is read again
    /// with what `keep_readable` left of it, so one unreadable value doesn't cost the rest.
    fn read_or_keep_readable<T: Default + for<'de> Deserialize<'de>>(
        &self,
        name: &str,
        keep_readable: fn(&mut serde_json::Value),
    ) -> T {
        let text = read_text(&self.dir.join(name));
        self.readable(name, &text, keep_readable)
    }

    /// `text`, the contents of `name`, as [`Self::read_or_keep_readable`] reads them.
    fn readable<T: Default + for<'de> Deserialize<'de>>(
        &self,
        name: &str,
        text: &std::io::Result<String>,
        keep_readable: fn(&mut serde_json::Value),
    ) -> T {
        let path = self.dir.join(name);
        let text = match text {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
            // Not an empty file: something is there that this run cannot read. Keep it as it is,
            // so a default written in its place does not cost what it holds.
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                return T::default();
            }
        };
        let error = match serde_json::from_str(text) {
            Ok(value) => return value,
            Err(error) => error,
        };
        eprintln!("nightjar: {} can't be read whole: {error}", path.display());
        self.keep_a_copy(&path, "bad");
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(text) else {
            return T::default();
        };
        keep_readable(&mut value);
        serde_json::from_value(value).unwrap_or_else(|e| {
            eprintln!("nightjar: ignoring {}: {e}", path.display());
            T::default()
        })
    }

    /// Whether nothing has saved settings here yet.
    pub fn is_new(&self) -> bool {
        matches!(self.dir.join("settings.json").try_exists(), Ok(false))
    }

    pub fn settings(&self) -> Settings {
        self.read_settings(false)
    }

    /// Older TV builds wrote the desktop default even though the TV had no switch.
    /// Only a preference saved since the switch appeared can opt into extra sampling.
    pub fn webos_settings(&self) -> Settings {
        self.read_settings(true)
    }

    fn read_settings(&self, webos: bool) -> Settings {
        let mut tv_opt_in = false;
        let path = self.dir.join("settings.json");
        let text = read_text(&path);
        let mut settings = match text.as_deref() {
            Ok(text) => match serde_json::from_str::<serde_json::Value>(text) {
                Ok(mut value) => {
                    if let Some(map) = value.as_object_mut() {
                        tv_opt_in = webos
                            && map
                                .get("settings_version")
                                .and_then(serde_json::Value::as_u64)
                                .is_some_and(|version| version >= 8)
                            && map.get("phase_lock").and_then(serde_json::Value::as_bool)
                                == Some(true);
                        super::migrate::migrate_raw_settings(map);
                    }
                    match serde_json::from_value::<Settings>(value.clone()) {
                        Ok(s) => s,
                        Err(error) => {
                            eprintln!("nightjar: {} can't be read whole: {error}", path.display());
                            self.keep_a_copy(&path, "bad");
                            keep_readable_settings(&mut value);
                            serde_json::from_value(value).unwrap_or_else(|e| {
                                eprintln!("nightjar: ignoring {}: {e}", path.display());
                                Settings::default()
                            })
                        }
                    }
                }
                Err(error) => {
                    eprintln!("nightjar: {} can't be read whole: {error}", path.display());
                    self.keep_a_copy(&path, "bad");
                    Settings::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                Settings::default()
            }
        };
        settings.migrate();
        if webos {
            settings.phase_lock = tv_opt_in;
        }
        self.files.has_read(&SETTINGS, &settings, text.ok());
        notify_internet_enabled(settings.internet_play);
        settings
    }

    pub fn save_settings(&self, settings: &Settings) -> std::io::Result<()> {
        // Every change of the settings passes here: the tunnels follow Play over the internet.
        notify_internet_enabled(settings.internet_play);
        self.save(&SETTINGS, settings)
    }

    /// Takes a change that another program writes to the settings into what this window has, beside
    /// the settings it goes on with. Its next save would count it as its own otherwise, and write it
    /// over whatever a third one saves until then.
    pub fn take_over_settings(&self, change: impl FnOnce(&mut Settings)) {
        self.files.takes_over(&SETTINGS, |seen| {
            if let Ok(mut settings) = serde_json::from_value::<Settings>(seen.clone()) {
                change(&mut settings);
                if let Ok(changed) = serde_json::to_value(settings) {
                    *seen = changed;
                }
            }
        });
    }

    pub fn profiles(&self) -> Profiles {
        let mut profiles: Profiles =
            self.read_layers(&PROFILES, keep_readable_profiles, each_profiles_settings);
        // Another window or an older client may have deleted the bound profile.
        profiles.external = profiles
            .external
            .filter(|id| profiles.entries.iter().any(|p| p.id == *id));
        profiles
    }

    pub fn save_profiles(&self, profiles: &Profiles) -> std::io::Result<()> {
        self.save(&PROFILES, profiles)
    }

    pub fn hdr_calibrations(&self) -> nightjar_policy::hdr_calibration::CalibrationStore {
        let text = read_text(&self.dir.join(HDR_CALIBRATIONS.name));
        let calibrations = self.readable_hdr_calibrations(&text);
        self.files
            .has_read(&HDR_CALIBRATIONS, &calibrations, text.ok());
        calibrations
    }

    fn readable_hdr_calibrations(
        &self,
        text: &std::io::Result<String>,
    ) -> nightjar_policy::hdr_calibration::CalibrationStore {
        let path = self.dir.join(HDR_CALIBRATIONS.name);
        let text = match text {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return nightjar_policy::hdr_calibration::CalibrationStore::default();
            }
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                return nightjar_policy::hdr_calibration::CalibrationStore::default();
            }
        };
        match nightjar_policy::hdr_calibration::CalibrationStore::from_json(text) {
            Some(store) => store,
            None => {
                eprintln!(
                    "nightjar: ignoring unreadable {}; it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                nightjar_policy::hdr_calibration::CalibrationStore::default()
            }
        }
    }

    pub fn save_hdr_calibrations(
        &self,
        calibrations: &nightjar_policy::hdr_calibration::CalibrationStore,
    ) -> std::io::Result<()> {
        self.save(&HDR_CALIBRATIONS, calibrations)
    }

    /// Directory holding immutable binary `<file_id>.njlut` 3D LUT assets alongside
    /// `color-luts.json` in Nightjar's config directory.
    pub fn color_luts_dir(&self) -> PathBuf {
        self.dir.join("color-luts")
    }

    /// Returns the validated asset path `<config_dir>/color-luts/<file_id>.njlut`, or `None` if
    /// `file_id` is not a canonical 32-character lowercase hex identifier.
    pub fn color_lut_asset_path(&self, file_id: &str) -> Option<PathBuf> {
        color_lut_asset_path_in_dir(&self.color_luts_dir(), file_id)
    }

    /// True when `file_id` is canonical and its immutable `.njlut` asset exists on disk.
    pub fn color_lut_asset_exists(&self, file_id: &str) -> bool {
        self.color_lut_asset_path(file_id)
            .is_some_and(|path| path.is_file())
    }

    /// Loads `color-luts.json` from the config directory. Unreadable files are left untouched so
    /// defaults never overwrite user data.
    pub fn color_luts(&self) -> nightjar_policy::color_lut::ColorLutStore {
        let text = read_text(&self.dir.join(COLOR_LUTS.name));
        let luts = self.readable_color_luts(&text);
        self.files.has_read(&COLOR_LUTS, &luts, text.ok());
        luts
    }

    fn readable_color_luts(
        &self,
        text: &std::io::Result<String>,
    ) -> nightjar_policy::color_lut::ColorLutStore {
        let path = self.dir.join(COLOR_LUTS.name);
        let text = match text {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return nightjar_policy::color_lut::ColorLutStore::default();
            }
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                return nightjar_policy::color_lut::ColorLutStore::default();
            }
        };
        match nightjar_policy::color_lut::ColorLutStore::from_json(text) {
            Some(store) => store,
            None => {
                eprintln!(
                    "nightjar: ignoring unreadable {}; it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                nightjar_policy::color_lut::ColorLutStore::default()
            }
        }
    }

    /// Atomically saves `color-luts.json` and garbage-collects unreferenced `.njlut` files in
    /// `color-luts/` after the index write succeeds.
    pub fn save_color_luts(
        &self,
        luts: &nightjar_policy::color_lut::ColorLutStore,
    ) -> std::io::Result<()> {
        if self.read_only {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "config store is read-only",
            ));
        }
        let named_before = self.saved_lut_files().unwrap_or_default();
        self.save(&COLOR_LUTS, luts)?;
        self.gc_color_lut_assets(luts, &named_before);
        Ok(())
    }

    /// The `.njlut` files the saved list names, with another window's in it; None when it can't be
    /// read.
    fn saved_lut_files(&self) -> Option<std::collections::BTreeSet<String>> {
        let text = read_text(&self.dir.join(COLOR_LUTS.name)).ok()?;
        let luts = nightjar_policy::color_lut::ColorLutStore::from_json(&text)?;
        let files = luts.referenced_file_ids().into_iter();
        Some(files.map(str::to_owned).collect())
    }

    /// Atomically writes `<config_dir>/color-luts/<file_id>.njlut` (`temp + sync_all + rename`).
    pub fn write_color_lut_asset(
        &self,
        file_id: &str,
        parsed: &nightjar_policy::color_lut::ParsedLut,
    ) -> std::io::Result<PathBuf> {
        if self.read_only {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "config store is read-only",
            ));
        }
        let Some(path) = self.color_lut_asset_path(file_id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid 3D LUT asset identifier",
            ));
        };
        std::fs::create_dir_all(self.color_luts_dir())?;
        let bytes = parsed.to_njlut_bytes();
        write_private(&path, &bytes)?;
        Ok(path)
    }

    /// Loads and validates an immutable `<file_id>.njlut` asset from this store.
    pub fn load_color_lut_asset(
        &self,
        file_id: &str,
    ) -> Result<nightjar_policy::color_lut::ParsedLut, String> {
        load_color_lut_asset_from_dir(&self.color_luts_dir(), file_id)
    }

    /// Removes the `.njlut` files inside `color-luts/` that neither `luts` nor the saved list names
    /// any longer. One that was not in the list before either may be another window's import, whose
    /// list is saved next.
    fn gc_color_lut_assets(
        &self,
        luts: &nightjar_policy::color_lut::ColorLutStore,
        named_before: &std::collections::BTreeSet<String>,
    ) {
        let Some(saved) = self.saved_lut_files() else {
            return;
        };
        let dir = self.color_luts_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let referenced: std::collections::HashSet<&str> =
            luts.referenced_file_ids().into_iter().collect();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("njlut") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !nightjar_policy::color_lut::is_valid_file_id(stem)
                || referenced.contains(stem)
                || saved.contains(stem)
            {
                continue;
            }
            let written = entry.metadata().and_then(|meta| meta.modified()).ok();
            let old = written
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age >= UNNAMED_LUT_KEPT);
            if old || named_before.contains(stem) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// Imports an Adobe `.cube` file (enforcing the 16 MiB cap before full allocation), writes its
    /// immutable `.njlut` asset atomically before updating `color-luts.json`, preserves any
    /// previous slot on failure, and garbage-collects obsolete `.njlut` files on success.
    pub fn import_color_lut(
        &self,
        display_id: &str,
        display_name: &str,
        kind: nightjar_policy::color_lut::LutKind,
        cube_path: &Path,
        store: &mut nightjar_policy::color_lut::ColorLutStore,
    ) -> Result<nightjar_policy::color_lut::LutSlot, String> {
        if self.read_only {
            return Err("Settings are read-only in this window.".to_owned());
        }
        let parsed = import_cube_file(cube_path)?;
        let file_id = new_color_lut_file_id(&parsed);
        let fallback_name = cube_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let raw_label = parsed
            .title
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(fallback_name.as_str());
        let slot =
            nightjar_policy::color_lut::LutSlot::new(file_id.clone(), raw_label, parsed.size, true)
                .ok_or_else(|| "Invalid 3D LUT metadata.".to_owned())?;

        let asset_path = self
            .write_color_lut_asset(&file_id, &parsed)
            .map_err(|e| format!("Could not save 3D LUT asset: {e}"))?;

        let mut next = store.clone();
        if !next.set_slot(display_id, display_name, kind, slot.clone()) {
            let _ = std::fs::remove_file(&asset_path);
            return Err("Could not match the active display.".to_owned());
        }
        if let Err(e) = self.save_color_luts(&next) {
            let _ = std::fs::remove_file(&asset_path);
            return Err(format!("Could not save 3D LUT settings: {e}"));
        }
        *store = next;
        Ok(slot)
    }

    /// Where the on-screen controls are in landscape and in portrait, the default places until the
    /// player moved them.
    pub fn osc_layouts(&self) -> (PadLayout, PadLayout) {
        (
            self.osc_layout(&OSC_LANDSCAPE, PadLayout::default_landscape),
            self.osc_layout(&OSC_PORTRAIT, PadLayout::default_portrait),
        )
    }

    pub fn osc_below(&self) -> [PadLayout; 2] {
        [&OSC_BELOW, &OSC_BELOW_PORTRAIT]
            .map(|kind| self.osc_layout(kind, PadLayout::default_below))
    }

    pub fn save_osc_below(&self, layouts: &[PadLayout; 2]) -> std::io::Result<()> {
        self.save(&OSC_BELOW, &layouts[0])?;
        self.save(&OSC_BELOW_PORTRAIT, &layouts[1])
    }

    fn osc_layout(&self, kind: &'static Kind, default: fn() -> PadLayout) -> PadLayout {
        let path = self.dir.join(kind.name);
        let text = read_text(&path);
        let layout = match text.as_deref().map(serde_json::from_str::<PadLayout>) {
            Ok(Ok(layout)) => layout,
            Ok(Err(e)) => {
                eprintln!("nightjar: {} can't be read: {e}", path.display());
                self.keep_a_copy(&path, "bad");
                default()
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    self.leave_as_it_is(&path);
                }
                default()
            }
        };
        self.files.has_read(kind, &layout, text.ok());
        layout
    }

    pub fn save_osc_layouts(
        &self,
        landscape: &PadLayout,
        portrait: &PadLayout,
    ) -> std::io::Result<()> {
        self.save(&OSC_LANDSCAPE, landscape)?;
        self.save(&OSC_PORTRAIT, portrait)
    }

    pub fn controller_mappings(&self) -> BTreeMap<String, crate::gamepad_types::Mapping> {
        let mut mappings: BTreeMap<String, crate::gamepad_types::Mapping> =
            self.read_shared(&CONTROLLERS, keep_readable_controller_mappings);
        mappings.retain(|_, mapping| mapping.valid());
        mappings
    }

    pub fn shortcuts(&self) -> crate::shortcuts::Shortcuts {
        let mut text = None;
        let shortcuts = self.read_shortcuts(&mut text);
        self.files.has_read(&SHORTCUTS, &shortcuts, text);
        shortcuts
    }

    /// The shortcuts as this window last read or saved them: what its next save changes. Reading the
    /// file instead would make that save take back what another window added since.
    pub fn shortcuts_before_change(&self) -> crate::shortcuts::Shortcuts {
        self.files
            .had(&SHORTCUTS)
            .and_then(|had| serde_json::from_value(had).ok())
            .unwrap_or_default()
    }

    fn read_shortcuts(&self, contents: &mut Option<String>) -> crate::shortcuts::Shortcuts {
        use std::io::Read as _;
        let path = self.dir.join(SHORTCUTS.name);
        let file = match unless_held(|| std::fs::File::open(&path)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return crate::shortcuts::Shortcuts::default();
            }
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                return crate::shortcuts::Shortcuts::default();
            }
        };
        let mut text = String::new();
        if let Err(e) = file
            .take((crate::shortcuts::MAX_BYTES + 1) as u64)
            .read_to_string(&mut text)
        {
            eprintln!(
                "nightjar: cannot read {} ({e}); it is left as it is",
                path.display()
            );
            self.leave_as_it_is(&path);
            return crate::shortcuts::Shortcuts::default();
        }
        let parsed = crate::shortcuts::parse(&text);
        *contents = Some(text);
        match parsed {
            Ok(shortcuts) => shortcuts,
            Err(e) => {
                eprintln!("nightjar: {} can't be read whole: {e}", path.display());
                self.keep_a_copy(&path, "bad");
                crate::shortcuts::Shortcuts::default()
            }
        }
    }

    pub fn window_placement(&self) -> Option<crate::window_place_types::Placement> {
        self.read_or_keep_readable("window.json", |_| {})
    }

    pub fn save_window_placement(
        &self,
        placement: &crate::window_place_types::Placement,
    ) -> std::io::Result<()> {
        self.write(&self.dir.join("window.json"), placement)
    }

    /// What `name` holds; None when there is no such file yet or it doesn't read.
    fn read_or_none<T: for<'de> Deserialize<'de>>(&self, name: &str) -> Option<T> {
        let path = self.dir.join(name);
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                eprintln!("nightjar: cannot read {}: {e}", path.display());
                return None;
            }
        };
        serde_json::from_str(&text)
            .map_err(|e| eprintln!("nightjar: cannot read {}: {e}", path.display()))
            .ok()
    }

    /// Where the player left the magnifier; None before its first use or when it doesn't read.
    pub fn magnifier(&self) -> Option<nightjar_policy::magnifier::Saved> {
        self.read_or_none("magnifier.json")
    }

    pub fn save_magnifier(&self, saved: &nightjar_policy::magnifier::Saved) -> std::io::Result<()> {
        self.write(&self.dir.join("magnifier.json"), saved)
    }

    /// Where the player left the on-screen menu button; None until it is moved or when it doesn't
    /// read.
    pub fn menu_button_place(&self) -> Option<MenuButtonPlace> {
        self.read_or_none("menu_button.json")
    }

    pub fn save_menu_button_place(&self, place: &MenuButtonPlace) -> std::io::Result<()> {
        self.write(&self.dir.join("menu_button.json"), place)
    }

    pub fn save_shortcuts(&self, shortcuts: &crate::shortcuts::Shortcuts) -> std::io::Result<()> {
        self.save(&SHORTCUTS, shortcuts)
    }

    /// The controller combos of the saved shortcuts; none when there is no file or it doesn't read.
    pub fn pad_shortcuts(&self) -> nightjar_policy::shortcuts::pad::PadShortcuts {
        use nightjar_policy::shortcuts::pad::PadShortcuts;
        let path = self.dir.join(PAD_SHORTCUTS_FILE);
        let text = read_text(&path);
        let combos = match &text {
            Ok(text) => PadShortcuts::parse(text).unwrap_or_else(|e| {
                eprintln!(
                    "nightjar: cannot read {}: {e}; no controller combo is assigned",
                    path.display()
                );
                // The next save replaces it: a newer version may still read the copy.
                self.keep_a_copy(&path, "bad");
                PadShortcuts::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PadShortcuts::default(),
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                PadShortcuts::default()
            }
        };
        self.files.has_read(&PAD_SHORTCUTS, &combos, text.ok());
        combos
    }

    pub fn save_pad_shortcuts(
        &self,
        combos: &nightjar_policy::shortcuts::pad::PadShortcuts,
    ) -> std::io::Result<()> {
        if combos.is_empty() && !self.dir.join(PAD_SHORTCUTS_FILE).exists() {
            return Ok(());
        }
        self.save(&PAD_SHORTCUTS, combos)
    }

    /// The user's changes to the stream hotkeys, by action ID (nightjar-policy's `HotkeyBindings`),
    /// read entry by entry: an entry this version can't read is logged and kept in the file. A
    /// missing file, or one that doesn't read at all (logged), leaves every hotkey at its default.
    pub fn hotkeys(&self) -> nightjar_policy::shortcuts::HotkeyBindings {
        let path = self.dir.join(HOTKEYS_FILE);
        let text = read_text(&path);
        let bindings = match read_hotkeys(&text) {
            Ok(Some(file)) => {
                if file.version > HOTKEYS_VERSION {
                    eprintln!(
                        "nightjar: {} is from a newer Nightjar (version {}); reading the entries this one knows",
                        path.display(),
                        file.version
                    );
                }
                for id in &file.unread {
                    eprintln!(
                        "nightjar: keeping {id} in {} unread: not a chord this version reads",
                        path.display()
                    );
                }
                file.bindings
            }
            Ok(None) => Default::default(),
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {}: {e}; the stream hotkeys keep their defaults, and the file is backed up before a change replaces it",
                    path.display()
                );
                Default::default()
            }
        };
        let file = hotkeys_to_save(&bindings);
        self.files.has_read(&HOTKEYS, &file, text.ok());
        bindings
    }

    /// Saves the stream hotkeys over stream_hotkeys.json, keeping the entries it holds that this
    /// version doesn't read and the newer version that wrote it. A file that doesn't read, or one a
    /// newer Nightjar wrote, is copied beside it first (`.unreadable`, `.v<version>`), never lost.
    pub fn save_hotkeys(
        &self,
        bindings: &nightjar_policy::shortcuts::HotkeyBindings,
    ) -> std::io::Result<()> {
        if !self.read_only {
            let path = self.dir.join(HOTKEYS_FILE);
            match read_hotkeys(&read_text(&path)) {
                Ok(Some(file)) if file.version > HOTKEYS_VERSION => {
                    back_up(&path, &format!("v{}", file.version))?;
                }
                Ok(_) => {}
                Err(_) => {
                    back_up(&path, "unreadable")?;
                }
            }
        }
        self.save(&HOTKEYS, &hotkeys_to_save(bindings))
    }

    pub fn save_controller_mappings(
        &self,
        mappings: &BTreeMap<String, crate::gamepad_types::Mapping>,
    ) -> std::io::Result<()> {
        self.save(&CONTROLLERS, mappings)
    }

    /// The saved identity: `Ok(None)` only when there is no `identity.json`. A file that cannot be
    /// read is backed up when it could be (`.bad`) and left as it is, never replaced by a new
    /// identity, whose save would overwrite the pairing key the user may still recover.
    pub fn identity(&self) -> Result<Option<Identity>, String> {
        let path = self.dir.join("identity.json");
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                self.leave_as_it_is(&path);
                return Err(format!("{} cannot be read: {e}", path.display()));
            }
        };
        match serde_json::from_str(&text) {
            Ok(identity) => Ok(Some(identity)),
            Err(e) => {
                if !self.read_only
                    && let Err(copy) = back_up(&path, "bad")
                {
                    eprintln!(
                        "nightjar: could not keep a copy of {}: {copy}",
                        path.display()
                    );
                }
                self.leave_as_it_is(&path);
                Err(format!("{} cannot be read: {e}", path.display()))
            }
        }
    }

    pub fn save_identity(&self, identity: &Identity) -> std::io::Result<()> {
        self.write(&self.dir.join("identity.json"), identity)
    }

    pub fn hosts(&self) -> Vec<HostRecord> {
        self.read_layers(&HOSTS, keep_readable_hosts, each_hosts_settings)
    }

    pub fn save_hosts(&self, hosts: &[HostRecord]) -> std::io::Result<()> {
        self.save(&HOSTS, &hosts)
    }

    pub fn recents(&self) -> Vec<Recent> {
        self.read_shared(&RECENTS, keep_readable_array::<Recent>)
    }

    pub fn save_recents(&self, recents: &[Recent]) -> std::io::Result<()> {
        self.save(&RECENTS, &recents)
    }

    pub fn open_play(&self) -> OpenPlayState {
        self.read_or_keep_readable("open_play.json", |_| {})
    }

    pub fn save_open_play(&self, state: &OpenPlayState) -> std::io::Result<()> {
        self.write(&self.dir.join("open_play.json"), state)
    }

    /// The stream tips' summaries and answers. A damaged file is an empty one.
    pub fn tips(&self) -> crate::tips::Tips {
        Self::tips_in(&self.dir)
    }

    /// The launch worker only reads the last measurements. Don't create a store or restore files.
    pub fn tips_in(dir: &Path) -> crate::tips::Tips {
        Self::read_tips(dir).unwrap_or_default()
    }

    fn read_tips(dir: &Path) -> std::io::Result<crate::tips::Tips> {
        match read_text(&dir.join(TIPS_FILE)) {
            Ok(text) => Ok(crate::tips::Tips::read(&text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(error) => Err(error),
        }
    }

    /// Connection tests, streams and Home must never overwrite a trial with an unreadable or
    /// stale snapshot. Read and save under the same lock as Undo.
    pub fn edit_tips<T>(
        &self,
        edit: impl FnOnce(&mut crate::tips::Tips) -> T,
    ) -> std::io::Result<(crate::tips::Tips, T)> {
        if self.read_only {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let _turn = turn(&self.dir, LAST_WAIT)?;
        let mut tips = Self::read_tips(&self.dir)?;
        let result = edit(&mut tips);
        self.write(&self.dir.join(TIPS_FILE), &tips)?;
        Ok((tips, result))
    }

    /// Under the folder lock, put back one field only if the PC still has the trial value.
    fn restore_tip_record(
        &self,
        change: &crate::tips::Changed,
        automatic: bool,
    ) -> std::io::Result<bool> {
        use crate::tips::Restore;
        let path = self.dir.join(HOSTS.name);
        if !path.try_exists()? {
            return Ok(false);
        }
        let mut saved = serde_json::from_str(&read_text(&path)?)?;
        match change.put_back_saved(&mut saved, automatic)? {
            Restore::Changed => self.write(&path, &saved)?,
            Restore::AlreadyBack => {}
            Restore::Different => return Ok(false),
        }
        Ok(true)
    }

    /// Undo from Home or from video recovery. A normal host save can merely queue a write. Drain
    /// outstanding saves, recheck both files and restore the PC before retiring its only Undo.
    pub fn restore_tip(
        &self,
        host: &mut HostRecord,
        restore: impl FnOnce(&mut crate::tips::Tips, &mut HostRecord) -> bool,
    ) -> std::io::Result<bool> {
        if self.read_only {
            return Ok(false);
        }
        self.finish_saves()?;
        let _turn = turn(&self.dir, LAST_WAIT)?;
        let mut tips = Self::read_tips(&self.dir)?;
        let Some((change, automatic)) = tips.pending() else {
            return Ok(false);
        };
        let change = change.clone();
        let mut restored = host.clone();
        if tips.undoable(host).is_none()
            || !restore(&mut tips, &mut restored)
            || !self.restore_tip_record(&change, automatic)?
        {
            return Ok(false);
        }
        self.files.takes_over(&HOSTS, |seen| {
            let _ = change.put_back_saved(seen, automatic);
        });
        host.settings = restored.settings;
        if let Err(error) = self.write(&self.dir.join(TIPS_FILE), &tips) {
            // The PC is already restored. The old Undo no longer matches its setting.
            eprintln!("nightjar: could not retire a restored stream tip: {error}");
        }
        Ok(true)
    }

    /// Called when tips are turned off and on startup before loading PCs. Restore the automatic
    /// trial before deleting its Undo. A failure leaves the file for the next start.
    pub fn disable_tips<'a>(
        &self,
        mut live: impl Iterator<Item = &'a mut HostRecord>,
    ) -> std::io::Result<()> {
        if self.read_only || !self.dir.join(TIPS_FILE).try_exists()? {
            return Ok(());
        }
        self.finish_saves()?;
        let _turn = turn(&self.dir, LAST_WAIT)?;
        let tips = Self::read_tips(&self.dir)?;
        if let Some((change, true)) = tips.pending() {
            self.restore_tip_record(change, true)?;
            self.files.takes_over(&HOSTS, |seen| {
                let _ = change.put_back_saved(seen, true);
            });
            live.any(|host| change.put_back_automatic(host));
        }
        match std::fs::remove_file(self.dir.join(TIPS_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// The displays an earlier run found not refreshing on present (`stream::scan_sync`).
    pub fn scan_untrusted(&self) -> ScanUntrusted {
        self.read_or_keep_readable("scan_untrusted.json", |_| {})
    }

    pub fn save_scan_untrusted(&self, untrusted: &ScanUntrusted) -> std::io::Result<()> {
        self.write(&self.dir.join("scan_untrusted.json"), untrusted)
    }

    /// Forgets one display of `scan_untrusted.json`, or every display with `None`: the user chose
    /// Nightjar's wait, which does not take the display check's switch to Windows V-Sync
    /// (`stream::scan_sync`).
    pub fn clear_scan_untrusted(&self, display: Option<&str>) -> std::io::Result<()> {
        let kept = self.scan_untrusted();
        if kept.displays.is_empty() {
            return Ok(());
        }
        let displays = kept
            .displays
            .into_iter()
            .filter(|each| display.is_some_and(|one| one != each))
            .collect();
        self.save_scan_untrusted(&ScanUntrusted { displays })
    }

    fn read_games(&self, kind: &'static Kind) -> Vec<Favourite> {
        let text = read_text(&self.dir.join(kind.name));
        let games = self.readable_games(kind.name, &text);
        self.files.has_read(kind, &games, text.ok());
        games
    }

    fn readable_games(&self, name: &str, text: &std::io::Result<String>) -> Vec<Favourite> {
        let path = self.dir.join(name);
        let text = match text {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                eprintln!(
                    "nightjar: cannot read {} ({e}); it is left as it is",
                    path.display()
                );
                self.leave_as_it_is(&path);
                return Vec::new();
            }
        };
        let (list, damaged) = parse_favourites(text);
        if damaged {
            // Keep the list as it was, so a bad entry (or a file the next save would replace) is not lost.
            eprintln!("nightjar: {name} has entries that could not be read; kept as {name}.bak");
            self.keep_a_copy(&path, "bak");
        }
        list
    }

    pub fn favourites(&self) -> Vec<Favourite> {
        self.read_games(&FAVOURITES)
    }

    pub fn save_favourites(&self, favourites: &[Favourite]) -> std::io::Result<()> {
        self.save(&FAVOURITES, &favourites)
    }

    /// Discovery-only PCs have no saved host record. Keep their local keys separately.
    pub fn hidden_devices(&self) -> std::collections::BTreeSet<String> {
        self.read_or_keep_readable("hidden-devices.json", keep_readable_array::<String>)
    }

    pub fn save_hidden_devices(
        &self,
        keys: &std::collections::BTreeSet<String>,
    ) -> std::io::Result<()> {
        self.write(&self.dir().join("hidden-devices.json"), keys)
    }

    /// The games hidden on this device, like the favourites' file; no other device reads it.
    pub fn hidden_games(&self) -> Vec<Favourite> {
        self.read_games(&HIDDEN_GAMES)
    }

    pub fn save_hidden_games(&self, games: &[Favourite]) -> std::io::Result<()> {
        self.save(&HIDDEN_GAMES, &games)
    }

    /// Box art cache: `art/<host>/<app>.img`, or `<app>-<version>.img` for a cover the host
    /// versions (the native API), so a changed cover is fetched again.
    pub fn art_path(&self, host: &str, app_id: i32, version: &str) -> PathBuf {
        let version: String = version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let name = if version.is_empty() {
            format!("{app_id}.img")
        } else {
            format!("{app_id}-{version}.img")
        };
        self.dir
            .join("art")
            .join(host_path_segment(host))
            .join(name)
    }

    /// The last native library a PC sent, for Home while the PC is away or not polled yet.
    pub fn library(&self, host: &str) -> Option<NativeLibrary> {
        let _ = host_key(host)?;
        read_json(&self.library_path(host))
    }

    pub fn save_library(&self, host: &str, library: &NativeLibrary) -> std::io::Result<()> {
        if self.read_only || host_key(host).is_none() {
            return Ok(());
        }
        let path = self.library_path(host);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.write(&path, library)
    }

    /// The last app list a PC without the native library sent, for Home while the PC is away or
    /// not polled yet (Android keeps the same per PC). None when nothing usable is saved.
    pub fn classic_apps(&self, host: &str) -> Option<ClassicApps> {
        let _ = host_key(host)?;
        read_json::<ClassicApps>(&self.classic_apps_path(host))
    }

    pub fn save_classic_apps(&self, host: &str, apps: &ClassicApps) -> std::io::Result<()> {
        if self.read_only || host_key(host).is_none() {
            return Ok(());
        }
        let path = self.classic_apps_path(host);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.write(&path, apps)
    }

    pub fn forget_classic_apps(&self, host: &str) {
        if !self.read_only && host_key(host).is_some() {
            let _ = std::fs::remove_file(self.classic_apps_path(host));
        }
    }

    /// The saved native library and app list of a PC.
    pub fn forget_library(&self, host: &str) {
        if !self.read_only && host_key(host).is_some() {
            let _ = std::fs::remove_file(self.library_path(host));
        }
        self.forget_classic_apps(host);
    }

    /// The games of PC `from` in the recent and favourite lists, and the one to open, become `to`'s.
    pub fn move_games(
        &self,
        from: &str,
        to: &str,
        recents: &mut [Recent],
        favourites: &mut [Favourite],
    ) -> std::io::Result<()> {
        let moved = |host: &mut String| {
            let own = !from.is_empty() && host == from;
            if own {
                *host = to.to_owned();
            }
            usize::from(own)
        };
        if recents
            .iter_mut()
            .map(|r| moved(&mut r.host))
            .sum::<usize>()
            > 0
        {
            self.save_recents(recents)?;
        }
        let stars = favourites.iter_mut().map(|f| moved(&mut f.host));
        if stars.sum::<usize>() > 0 {
            self.save_favourites(favourites)?;
        }
        let mut open_play = self.open_play();
        if open_play.game.as_mut().map_or(0, |g| moved(&mut g.host)) > 0 {
            self.save_open_play(&open_play)?;
        }
        Ok(())
    }

    /// Everything kept for a PC that is removed: its library, its covers, and its games in the
    /// recent and favourite lists. Returns both lists as they are now.
    pub fn forget_host(
        &self,
        host: &str,
        recents: &[Recent],
        favourites: &[Favourite],
    ) -> (Vec<Recent>, Vec<Favourite>) {
        self.forget_library(host);
        if !self.read_only
            && let Some(key) = host_key(host)
            && !key.is_empty()
        {
            let _ = std::fs::remove_dir_all(self.dir.join("art").join(key));
        }
        let mut open_play = self.open_play();
        if open_play.game.as_ref().is_some_and(|g| g.host == host) {
            open_play.game = None;
            if let Err(e) = self.save_open_play(&open_play) {
                eprintln!("nightjar: saving the game to open failed: {e}");
            }
        }
        let kept: Vec<Recent> = recents.iter().filter(|r| r.host != host).cloned().collect();
        if kept.len() != recents.len()
            && let Err(e) = self.save_recents(&kept)
        {
            eprintln!("nightjar: saving recent games failed: {e}");
        }
        let stars: Vec<Favourite> = favourites
            .iter()
            .filter(|f| f.host != host)
            .cloned()
            .collect();
        if stars.len() != favourites.len()
            && let Err(e) = self.save_favourites(&stars)
        {
            eprintln!("nightjar: saving favourites failed: {e}");
        }
        (kept, stars)
    }

    pub(super) fn library_path(&self, host: &str) -> PathBuf {
        self.dir
            .join("library")
            .join(format!("{}.json", host_path_segment(host)))
    }

    pub(super) fn classic_apps_path(&self, host: &str) -> PathBuf {
        self.dir
            .join("apps")
            .join(format!("{}.json", host_path_segment(host)))
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// Non-empty, filesystem-safe cache key for `host`, or `None` when `host` is empty.
/// Keeps the existing ASCII alphanumeric/hyphen name for clean UUIDs, and suffixes a stable hash
/// whenever characters are stripped so distinct IDs differing only in stripped characters cannot collide.
fn host_key(host: &str) -> Option<String> {
    if host.is_empty() {
        return None;
    }
    let clean = sanitize(host);
    if clean.len() == host.len() {
        return Some(clean);
    }
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in host.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(if clean.is_empty() {
        format!("h-{hash:016x}")
    } else {
        format!("{clean}-h-{hash:016x}")
    })
}

fn host_path_segment(host: &str) -> String {
    host_key(host).unwrap_or_else(|| "h-empty".to_owned())
}

/// Validates `file_id` (`[0-9a-f]{32}`) and resolves `<dir>/<file_id>.njlut`.
pub fn color_lut_asset_path_in_dir(dir: &Path, file_id: &str) -> Option<PathBuf> {
    if !nightjar_policy::color_lut::is_valid_file_id(file_id) {
        return None;
    }
    Some(dir.join(format!("{file_id}.njlut")))
}

/// Reads and validates an Adobe `.cube` file from disk, enforcing [`MAX_CUBE_BYTES`] (16 MiB)
/// before full allocation.
pub fn import_cube_file(path: &Path) -> Result<nightjar_policy::color_lut::ParsedLut, String> {
    use std::io::Read as _;
    let max = nightjar_policy::color_lut::MAX_CUBE_BYTES;
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open LUT file: {e}"))?;
    if let Ok(meta) = file.metadata()
        && meta.len() > max as u64
    {
        return Err(nightjar_policy::color_lut::CubeError::FileTooLarge {
            bytes: usize::try_from(meta.len()).unwrap_or(usize::MAX),
            max,
        }
        .to_string());
    }
    let mut bytes = Vec::new();
    file.take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read LUT file: {e}"))?;
    if bytes.len() > max {
        return Err(nightjar_policy::color_lut::CubeError::FileTooLarge {
            bytes: bytes.len(),
            max,
        }
        .to_string());
    }
    nightjar_policy::color_lut::parse_cube_bytes(&bytes).map_err(|e| e.to_string())
}

/// Loads and validates an immutable `<file_id>.njlut` binary asset from `dir`.
pub fn load_color_lut_asset_from_dir(
    dir: &Path,
    file_id: &str,
) -> Result<nightjar_policy::color_lut::ParsedLut, String> {
    use std::io::Read as _;
    let Some(path) = color_lut_asset_path_in_dir(dir, file_id) else {
        return Err("Invalid 3D LUT asset identifier.".to_owned());
    };
    let max_asset = nightjar_policy::color_lut::NJLUT_HEADER_BYTES
        + nightjar_policy::color_lut::rgba16f_payload_len(nightjar_policy::color_lut::MAX_LUT_SIZE)
            .unwrap_or(0);
    let file = std::fs::File::open(&path)
        .map_err(|e| format!("Missing or unreadable 3D LUT file: {e}"))?;
    let mut bytes = Vec::new();
    file.take((max_asset + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read 3D LUT file: {e}"))?;
    if bytes.len() > max_asset {
        return Err("3D LUT asset exceeds maximum valid size.".to_owned());
    }
    nightjar_policy::color_lut::ParsedLut::from_njlut_bytes(&bytes).map_err(|e| e.to_string())
}

fn new_color_lut_file_id(parsed: &nightjar_policy::color_lut::ParsedLut) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static SEQ: AtomicU64 = AtomicU64::new(1);

    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = u64::from(std::process::id());
    let crc = nightjar_policy::color_lut::crc32_ieee(&parsed.size.to_le_bytes(), &parsed.rgba16f);

    let mut hi: u64 = 0xcbf2_9ce4_8422_2325 ^ (nanos as u64) ^ pid.rotate_left(17);
    let mut lo: u64 = 0xaf63_dc4c_8601_ec8c ^ ((nanos >> 64) as u64) ^ seq.rotate_left(29);
    for &word in &[u64::from(crc), u64::from(parsed.size), seq, pid] {
        hi = (hi ^ word).wrapping_mul(0x0000_0100_0000_01b3);
        lo = (lo ^ word.rotate_left(23)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    for chunk in parsed.rgba16f.chunks(64).take(128) {
        for &b in chunk {
            hi = (hi ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            lo = (lo ^ u64::from(b).rotate_left(7)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hi:016x}{lo:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A save reads the file first: one that a program has for itself at that moment is read again.
    // Windows: only there a program can have a file for itself.
    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_is_read_all_the_same() {
        use std::cell::Cell;
        use std::io::Error;
        // Refused twice, then not any more.
        for code in [5, 32, 33] {
            let left = Cell::new(2);
            let read = unless_held(|| match left.replace(left.get() - 1) {
                0 => Ok("read"),
                _ => Err(Error::from_raw_os_error(code)),
            });
            assert_eq!(read.unwrap(), "read", "{code}");
        }
        // A file that isn't there is not waited for.
        let asked = Cell::new(0);
        let missing = unless_held(|| {
            asked.set(asked.get() + 1);
            Err::<(), _>(Error::from_raw_os_error(2))
        });
        assert!(missing.is_err() && asked.get() == 1);

        use std::os::windows::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("nightjar-held-read-{}", std::process::id()));
        std::fs::write(&path, "text").unwrap();
        let held = std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(
            read_text(&path).is_err(),
            "one that keeps it does not hang Nightjar"
        );
        drop(held);
        assert_eq!(read_text(&path).unwrap(), "text");
        std::fs::remove_file(path).ok();
    }

    /// A virus scanner that looks at the file for a moment must not cost a pairing or a setting.
    // Windows: only there an open file cannot be replaced.
    #[cfg(windows)]
    #[test]
    fn a_save_waits_for_a_program_that_has_the_file_open_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let dir = std::env::temp_dir().join(format!("nightjar-held-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.json");
        write_private(&path, b"old").unwrap();
        let held = std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(held);
        });
        write_private(&path, b"new").unwrap();
        scanner.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_menu_buttons_place_comes_back_and_a_broken_file_does_not_stop_it() {
        let dir = std::env::temp_dir().join(format!("nightjar-menu-button-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        assert_eq!(store.menu_button_place(), None, "never moved");
        let left = MenuButtonPlace { x: 0.0, y: 0.62 };
        store.save_menu_button_place(&left).unwrap();
        assert_eq!(store.menu_button_place(), Some(left));
        std::fs::write(dir.join("menu_button.json"), "{").unwrap();
        assert_eq!(store.menu_button_place(), None);
        store.save_menu_button_place(&left).unwrap();
        assert_eq!(store.menu_button_place(), Some(left));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_magnifiers_place_comes_back_and_a_broken_file_does_not_stop_it() {
        use nightjar_policy::magnifier::Saved;
        let dir = std::env::temp_dir().join(format!("nightjar-magnifier-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        assert_eq!(store.magnifier(), None, "never used");
        let left = Saved {
            spot: (0.1, 0.9),
            size: (0.5, 0.3),
            zoom: 3.5,
        };
        store.save_magnifier(&left).unwrap();
        assert_eq!(store.magnifier(), Some(left));
        std::fs::write(dir.join("magnifier.json"), "{").unwrap();
        assert_eq!(store.magnifier(), None);
        store.save_magnifier(&left).unwrap();
        assert_eq!(store.magnifier(), Some(left));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_combos_have_their_own_file_and_a_broken_one_assigns_none() {
        use nightjar_policy::controller::pad_shortcut::Combo;
        use nightjar_policy::shortcuts::pad::Target;
        let dir = std::env::temp_dir().join(format!("nightjar-combos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        let file = dir.join(PAD_SHORTCUTS_FILE);
        let mut combos = store.pad_shortcuts();
        assert!(combos.is_empty());
        store.save_pad_shortcuts(&combos).unwrap();
        assert!(!file.exists(), "nothing assigned writes nothing");

        let keys = ["WIN".to_owned()];
        let target = Target {
            id: "a",
            keys: &keys,
        };
        assert!(combos.assign(target, Some(Combo::X)));
        store.save_pad_shortcuts(&combos).unwrap();
        assert_eq!(store.pad_shortcuts().combo_of(target), Some(Combo::X));
        // Taking the last one away is saved too.
        combos.assign(target, None);
        store.save_pad_shortcuts(&combos).unwrap();
        assert!(store.pad_shortcuts().is_empty());

        std::fs::write(&file, "{broken").unwrap();
        assert!(store.pad_shortcuts().is_empty());
        store.save_pad_shortcuts(&combos).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("shortcut-combos.json.bad")).unwrap(),
            "{broken"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn controller_mappings_keeps_valid_entries_when_one_entry_is_corrupted() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-controllers-partial-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        let raw = r#"{
            "usb:1532:0717": {"name": "Razer Kishi", "deadzone": 7, "connect_as": 1},
            "usb:corrupt:type": {"name": "Broken", "deadzone": "not-a-number"},
            "usb:corrupt:shape": "not-an-object",
            "usb:045e:028e": {"name": "Xbox 360", "deadzone": 12, "connect_as": 2}
        }"#;
        std::fs::write(dir.join("controllers.json"), raw).unwrap();

        let loaded = store.controller_mappings();
        assert_eq!(
            loaded.len(),
            2,
            "valid controller mappings must survive one corrupted entry"
        );
        assert_eq!(loaded["usb:1532:0717"].name, "Razer Kishi");
        assert_eq!(loaded["usb:1532:0717"].deadzone, 7);
        assert_eq!(loaded["usb:1532:0717"].connect_as, 1);
        assert_eq!(loaded["usb:045e:028e"].name, "Xbox 360");
        assert_eq!(loaded["usb:045e:028e"].deadzone, 12);
        assert_eq!(loaded["usb:045e:028e"].connect_as, 2);
        assert!(
            dir.join("controllers.json.bad").exists(),
            "original corrupt file is backed up"
        );

        // Non-object root becomes empty instead of panicking.
        std::fs::write(dir.join("controllers.json"), "[1, 2, 3]").unwrap();
        assert!(store.controller_mappings().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn identity_cube_2() -> String {
        let mut s = String::from("TITLE \"Test Identity\"\nLUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s.push_str(&format!("{r}.0 {g}.0 {b}.0\n"));
                }
            }
        }
        s
    }

    #[test]
    fn color_lut_import_atomic_save_reload_gc_and_errors() {
        use nightjar_policy::color_lut::{LutKind, MAX_CUBE_BYTES};

        let dir =
            std::env::temp_dir().join(format!("nightjar-color-lut-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        let mut luts = store.color_luts();
        assert!(luts.displays.is_empty());

        // Write a valid .cube file and import into SDR slot.
        let cube1 = dir.join("cal1.cube");
        std::fs::write(&cube1, identity_cube_2()).unwrap();
        let slot1 = store
            .import_color_lut("monitor-a", "Monitor A", LutKind::Sdr, &cube1, &mut luts)
            .expect("valid cube import succeeds");
        assert_eq!(slot1.size, 2);
        assert_eq!(slot1.label, "Test Identity");
        assert!(slot1.enabled);
        assert!(store.color_lut_asset_exists(&slot1.file_id));

        // Reload index and binary asset from disk.
        let reloaded = store.color_luts();
        assert_eq!(reloaded, luts);
        let loaded_lut = store
            .load_color_lut_asset(&slot1.file_id)
            .expect("njlut round-trips");
        assert_eq!(loaded_lut.size, 2);

        // Replace SDR slot: new file_id created and previous unreferenced .njlut is GC'd,
        // while an unrelated manually placed `backup.njlut` (non-canonical stem) is preserved.
        let manual_backup = store.color_luts_dir().join("backup.njlut");
        std::fs::write(&manual_backup, b"manual backup").unwrap();
        let cube2 = dir.join("cal2.cube");
        std::fs::write(
            &cube2,
            identity_cube_2().replace("Test Identity", "Second Cal"),
        )
        .unwrap();
        let slot2 = store
            .import_color_lut("monitor-a", "Monitor A", LutKind::Sdr, &cube2, &mut luts)
            .expect("replacement cube import succeeds");
        assert_ne!(slot1.file_id, slot2.file_id);
        assert!(store.color_lut_asset_exists(&slot2.file_id));
        assert!(
            !store.color_lut_asset_exists(&slot1.file_id),
            "replaced unreferenced .njlut must be garbage-collected"
        );
        assert!(
            manual_backup.is_file(),
            "non-canonical backup.njlut must not be removed by GC"
        );

        // Read-only store refuses save_color_luts consistently with write_color_lut_asset.
        let ro_store = Store::at(dir.clone()).unwrap().read_only();
        assert_eq!(
            ro_store.save_color_luts(&luts).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );

        // Failed import (1D LUT) preserves existing slot and leaves no orphan asset.
        let bad_cube = dir.join("bad1d.cube");
        std::fs::write(&bad_cube, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
        let err = store
            .import_color_lut("monitor-a", "Monitor A", LutKind::Sdr, &bad_cube, &mut luts)
            .unwrap_err();
        assert!(err.contains("1D"), "unexpected error: {err}");
        assert_eq!(
            luts.get_exact("monitor-a")
                .unwrap()
                .sdr
                .as_ref()
                .unwrap()
                .file_id,
            slot2.file_id
        );
        assert!(store.color_lut_asset_exists(&slot2.file_id));

        // Oversized (> 16 MiB) .cube is rejected before full allocation.
        let huge = dir.join("huge.cube");
        let f = std::fs::File::create(&huge).unwrap();
        f.set_len((MAX_CUBE_BYTES + 1) as u64).unwrap();
        let err = import_cube_file(&huge).unwrap_err();
        assert!(err.contains("16 MiB"), "unexpected error: {err}");

        // Path traversal / non-canonical file_id rejected on both read and write.
        assert!(store.color_lut_asset_path("../evil").is_none());
        assert!(store.load_color_lut_asset("../evil").is_err());
        assert!(store.write_color_lut_asset("../evil", &loaded_lut).is_err());

        // Corrupt .njlut payload fails CRC validation cleanly.
        let asset_path = store.color_lut_asset_path(&slot2.file_id).unwrap();
        let mut bytes = std::fs::read(&asset_path).unwrap();
        bytes[42] ^= 0xFF;
        std::fs::write(&asset_path, bytes).unwrap();
        assert!(store.load_color_lut_asset(&slot2.file_id).is_err());

        // Corrupt color-luts.json is left untouched (`leave_as_it_is`) rather than clobbered.
        let store_corrupt = Store::at(dir.clone()).unwrap();
        std::fs::write(dir.join("color-luts.json"), "{ not json").unwrap();
        assert!(store_corrupt.color_luts().displays.is_empty());
        assert!(store_corrupt.save_color_luts(&luts).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.join("color-luts.json")).unwrap(),
            "{ not json"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
