//! Atomic private file I/O, `.bad` damaged-file backup, unreadable-file overwrite refusal,
//! and per-canonical-directory mutex serialization for `hosts.json`, `host_meta.json`,
//! `wake_targets.json`, and `identity.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static DIR_LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
static FILE_LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
type BackupOnSave = fn(&Path, &[u8]) -> io::Result<()>;
type BackupOnRemove = fn(&Path) -> io::Result<()>;
static BACKUP_ON_SAVE: OnceLock<BackupOnSave> = OnceLock::new();
static BACKUP_ON_REMOVE: OnceLock<BackupOnRemove> = OnceLock::new();

/// Installs the app's backup hook for stores on purgeable volumes (tvOS). The hook sees the
/// exact bytes committed under the store lock, and must not re-enter the store.
pub fn set_backup_on_save(backup: BackupOnSave) {
    let _ = BACKUP_ON_SAVE.set(backup);
}

/// Installs the app's backup removal hook for stores on purgeable volumes (tvOS), so deleting a
/// file such as `pin_lock.json` also clears its Keychain copy and never resurrects it later.
pub fn set_backup_on_remove(backup: BackupOnRemove) {
    let _ = BACKUP_ON_REMOVE.set(backup);
}

pub(crate) fn notify_backup_save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(backup) = BACKUP_ON_SAVE.get() {
        backup(path, bytes)?;
    }
    Ok(())
}

pub(crate) fn notify_backup_remove(path: &Path) -> io::Result<()> {
    if let Some(backup) = BACKUP_ON_REMOVE.get() {
        backup(path)?;
    }
    Ok(())
}

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
const STALE_TMP_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(Component::ParentDir);
                }
            }
            Component::Normal(s) => {
                if s != OsStr::new("") {
                    out.push(s);
                }
            }
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Canonical directory key used to synchronize store reads and writes within the process.
pub fn canonical_dir(dir: &Path) -> PathBuf {
    fs::canonicalize(dir).unwrap_or_else(|_| normalize_lexical(dir))
}

/// Returns the process-wide mutex guarding store files inside `dir`.
pub fn dir_lock(dir: &Path) -> Arc<Mutex<()>> {
    let key = canonical_dir(dir);
    let map = DIR_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Returns the process-wide mutex guarding `path` across independent store instances.
pub fn file_lock(path: &Path) -> Arc<Mutex<()>> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let key = match path.file_name() {
        Some(name) => canonical_dir(parent).join(name),
        None => normalize_lexical(path),
    };
    let map = FILE_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn cleanup_stale_tmps(dir: &Path, target_name: &str) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{target_name}.");
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(&prefix) || !name.ends_with(".tmp") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age >= STALE_TMP_AGE) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Puts `from` in the place of `to`. Windows refuses that while a program has either open, as virus
/// scanners and backup programs do for a moment, so there it is tried again for up to 70 ms.
fn put_in_place(from: &Path, to: &Path) -> io::Result<()> {
    // Only Windows refuses it; elsewhere an open file can be replaced.
    #[cfg(windows)]
    for wait in [10, 20, 40] {
        match fs::rename(from, to) {
            // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            done => return done,
        }
    }
    fs::rename(from, to)
}

/// Writes `bytes` to `path` atomically (unique temp file, `sync_all`, rename). When `private` is
/// true, Unix permissions are restricted to `0o600`.
pub fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?
        .to_string_lossy();
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    cleanup_stale_tmps(parent, &name);
    replace(path, bytes, private)?;
    notify_backup_save(path, bytes)?;
    Ok(())
}

/// The writing part of [`write_atomic`], in a folder that is there.
// Non-Unix platforms (Windows) ignore POSIX file-mode `private` parameter.
#[cfg_attr(not(unix), allow(unused_variables))]
pub(crate) fn replace(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    use std::io::Write as _;

    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no file name"))?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // POSIX/Unix (Linux, Android, macOS, iOS): restrict sensitive host/identity files to owner (0600).
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        } else {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&temporary)?;
        // POSIX/Unix (Linux, Android, macOS, iOS): bypass umask so private files stay strictly 0600.
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(PermissionsExt::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        put_in_place(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Copies `path` to `<name>.<suffix>` (`<name>.<suffix>.2`, ...) unless an identical copy exists.
pub fn back_up(path: &Path, suffix: &str) -> io::Result<()> {
    let bytes = fs::read(path)?;
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for n in 1usize.. {
        let copy = path.with_file_name(if n == 1 {
            format!("{name}.{suffix}")
        } else {
            format!("{name}.{suffix}.{n}")
        });
        match fs::read(&copy) {
            Ok(earlier) if earlier == bytes => return Ok(()),
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                write_atomic(&copy, &bytes, true)?;
                eprintln!(
                    "nightjar: copied {} to {} before replacing it",
                    path.display(),
                    copy.display()
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!("a free backup name")
}

/// Tracks files that could not be read this run so defaults never overwrite them.
#[derive(Debug, Default)]
#[doc(hidden)]
pub struct UnreadableGuard {
    paths: Mutex<BTreeSet<PathBuf>>,
}

impl UnreadableGuard {
    pub(crate) fn leave_as_it_is(&self, path: &Path) {
        self.paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_owned());
    }

    pub(crate) fn clear(&self, path: &Path) {
        self.paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
    }

    pub(crate) fn check_writable(&self, path: &Path) -> io::Result<()> {
        let flagged = self
            .paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(path);
        let non_file = match fs::symlink_metadata(path) {
            Ok(meta) => !meta.is_file(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        if flagged || non_file {
            return Err(io::Error::other(format!(
                "{} could not be read, so it is left as it is to keep what it holds",
                path.display()
            )));
        }
        Ok(())
    }
}

/// Synchronized JSON store file that treats only `NotFound` as empty, refuses overwrites after
/// an unreadable or corrupt read, and clears the unreadable flag once a subsequent read succeeds.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct GuardedJsonFile {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
    unreadable: Arc<UnreadableGuard>,
    private: bool,
}

impl GuardedJsonFile {
    #[doc(hidden)]
    pub fn new(path: PathBuf, lock: Arc<Mutex<()>>, private: bool) -> Self {
        Self {
            path,
            lock,
            unreadable: Arc::new(UnreadableGuard::default()),
            private,
        }
    }

    #[doc(hidden)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[doc(hidden)]
    pub fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[doc(hidden)]
    pub fn try_lock(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.lock.lock().map_err(|_| "lock poisoned".to_owned())
    }

    #[doc(hidden)]
    pub fn mark_readable(&self) {
        self.unreadable.clear(&self.path);
    }

    #[doc(hidden)]
    pub fn mark_unreadable(&self, reason: &dyn std::fmt::Display) {
        eprintln!(
            "nightjar: cannot read {} ({reason}); it is left as it is",
            self.path.display()
        );
        self.unreadable.leave_as_it_is(&self.path);
    }

    /// Reads the raw file text: returns `Ok(None)` strictly on `NotFound` (clearing any stale
    /// guard) and records non-`NotFound` I/O failures so writes refuse to clobber the file.
    #[doc(hidden)]
    pub fn read_text(&self) -> Option<String> {
        match fs::read_to_string(&self.path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.unreadable.clear(&self.path);
                None
            }
            Err(e) => {
                self.mark_unreadable(&e);
                None
            }
        }
    }

    /// Reads and parses JSON `T` (falling back to `T::default()` on `NotFound` or error),
    /// clearing the guard on a good read and refusing subsequent overwrites on any non-`NotFound`
    /// I/O or parse failure.
    pub(crate) fn read_json_or_default<T>(&self) -> T
    where
        T: serde::de::DeserializeOwned + Default,
    {
        let Some(text) = self.read_text() else {
            return T::default();
        };
        match serde_json::from_str::<T>(&text) {
            Ok(value) => {
                self.mark_readable();
                value
            }
            Err(e) => {
                self.mark_unreadable(&e);
                T::default()
            }
        }
    }

    /// An error when the last read failed: what it returned instead says nothing about the file.
    pub(crate) fn check_read(&self) -> io::Result<()> {
        self.unreadable.check_writable(&self.path)
    }

    #[doc(hidden)]
    pub fn write_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        self.check_read()?;
        write_atomic(&self.path, bytes, self.private)
    }
}

// Windows: only there an open file cannot be replaced.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A virus scanner that looks at the file for a moment must not cost a pairing or a setting.
    #[test]
    fn a_save_waits_for_a_program_that_has_the_file_open_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let dir = std::env::temp_dir().join(format!("nightjar-held-hosts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.json");
        write_atomic(&path, b"old", true).unwrap();
        let held = std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            drop(held);
        });
        write_atomic(&path, b"new", true).unwrap();
        scanner.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
