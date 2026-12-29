//! The config files that several Nightjar windows write: the launcher, and a stream a frontend or a
//! second start opened beside it. A save puts this window's changes into the file as it is now
//! (`merge.rs`), under a lock between the windows. It never waits long for that lock: a save that
//! does not get it stays in memory, and a thread tries it again. One that fails then is told
//! ([`Files::failed_late`]) and tried once more when Nightjar ends.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use super::merge::{Rule, merge};
use super::store::{back_up, back_up_copy, read_text, write_private};

/// The file whose lock a window holds while it reads, changes and writes a file of the folder.
pub(super) const LOCK_FILE: &str = "nightjar.lock";
/// The file whose lock the window that has its turn next holds while it waits for [`LOCK_FILE`].
const NEXT_FILE: &str = "nightjar.next.lock";
/// How long a save waits for another window, on the thread that asked for it.
const WAIT: Duration = Duration::from_millis(20);
const POLL: Duration = Duration::from_millis(4);
/// The pause before saves that did not get the lock are tried again.
const AGAIN: Duration = Duration::from_millis(250);
/// How long an exclusive operation waits for another window.
pub(super) const LAST_WAIT: Duration = Duration::from_secs(1);

/// Finishes a file for writing, or says why this version must not write it.
type Check = fn(&mut Value) -> Result<(), String>;

/// One of the shared files.
pub(super) struct Kind {
    pub name: &'static str,
    pub rule: Rule,
    /// Brings the file as another window left it onto what this version writes.
    pub tidy: Option<fn(&mut Value)>,
    /// Puts what `saved` holds and this version doesn't know into the value that replaces it.
    pub keep: Option<fn(saved: &Value, now: &mut Value)>,
    /// Turns what this version holds into what the file does, where older ones read it otherwise.
    pub stored: Option<fn(&mut Value)>,
    /// The last touch on a file that holds the changes of two windows, or why this version must not
    /// write it.
    pub check: Option<Check>,
}

/// Keep large shortcut collections within the same byte limit as the import and merge checks.
pub(super) fn stored_text(name: &str, value: &Value) -> serde_json::Result<String> {
    let pretty = serde_json::to_string_pretty(value)?;
    if name == super::kinds::SHORTCUTS.name && pretty.len() > crate::shortcuts::MAX_BYTES {
        return serde_json::to_string(value);
    }
    Ok(pretty)
}

/// What this window last read or saved of a file.
#[derive(Clone)]
struct Seen {
    value: Value,
    /// The file's text while it says nothing more than `value`; None once it also holds changes of
    /// another window that this one goes on without.
    text: Option<String>,
}

/// Saves that did not get the lock.
#[derive(Default)]
struct Waiting {
    /// The latest of each file.
    saves: BTreeMap<&'static str, (&'static Kind, Value)>,
    /// Whether a thread tries them again.
    trying: bool,
}

/// Runs when a save failed after [`Files::save`] had returned.
type Tell = Box<dyn Fn() + Send + Sync>;

/// Another window holds the lock.
pub(super) struct Busy;

impl From<Busy> for io::Error {
    fn from(_: Busy) -> Self {
        io::Error::new(io::ErrorKind::TimedOut, "another Nightjar window is saving")
    }
}

/// The shared files of one folder, as one window has them.
pub(super) struct Files {
    dir: PathBuf,
    /// Files a read failed on for a reason other than "there is none": they are left as they are
    /// this run, so a default that stood in for their contents never replaces them.
    unreadable: Mutex<BTreeSet<PathBuf>>,
    /// Held while a file is written, for a folder that takes no lock and for [`Self::finish`]. The
    /// other two never are, so no thread waits for the disk to use them.
    writing: Mutex<()>,
    seen: Mutex<BTreeMap<&'static str, Seen>>,
    waiting: Mutex<Waiting>,
    /// A save failed after [`Self::save`] had returned, and nobody asked about it yet.
    late: AtomicBool,
    tell: OnceLock<Tell>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn left_as_it_is(path: &Path) -> io::Error {
    io::Error::other(format!(
        "{} could not be read, so it is left as it is to keep what it holds",
        path.display()
    ))
}

/// The lock between the windows of `dir`, held until the file is dropped. None where the folder
/// takes no lock: a network share without them, or a folder nothing can be written to, which the
/// save itself then says.
///
/// Windows take turns: one that saves again and again would otherwise have the lock back before one
/// that waits looks again, until even [`Files::finish`] runs out of time.
pub(super) fn turn(dir: &Path, wait: Duration) -> Result<Option<File>, Busy> {
    let until = Instant::now() + wait;
    let _next = take(&dir.join(NEXT_FILE), until)?;
    take(&dir.join(LOCK_FILE), until)
}

/// The lock of one file, as [`turn`] returns it.
fn take(path: &Path, until: Instant) -> Result<Option<File>, Busy> {
    let mut options = File::options();
    options.create(true).truncate(false).write(true);
    loop {
        match options.open(path).map(|file| (file.try_lock(), file)) {
            Ok((Ok(()), file)) => return Ok(Some(file)),
            Ok((Err(TryLockError::WouldBlock), _)) => {}
            // ERROR_SHARING_VIOLATION: a virus scanner or backup program has it for a moment.
            Err(e) if cfg!(windows) && e.raw_os_error() == Some(32) => {}
            _ => return Ok(None),
        }
        if Instant::now() >= until {
            return Err(Busy);
        }
        std::thread::sleep(POLL);
    }
}

impl Files {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            unreadable: Mutex::default(),
            writing: Mutex::default(),
            seen: Mutex::default(),
            waiting: Mutex::default(),
            late: AtomicBool::new(false),
            tell: OnceLock::new(),
        }
    }

    /// Records that `path` could not be read and must not be replaced.
    pub fn leave_as_it_is(&self, path: &Path) {
        lock(&self.unreadable).insert(path.to_owned());
    }

    /// Refuses a file that could not be read.
    pub fn check_writable(&self, path: &Path) -> io::Result<()> {
        if lock(&self.unreadable).contains(path) {
            return Err(left_as_it_is(path));
        }
        Ok(())
    }

    /// Notes what this window goes on with after reading `kind`, whose file held `text`: a later
    /// save writes what differs from it.
    pub fn has_read(&self, kind: &'static Kind, value: &impl Serialize, text: Option<String>) {
        if let Ok(value) = serde_json::to_value(value) {
            lock(&self.seen).insert(kind.name, Seen { value, text });
        }
    }

    /// What this window last read or saved of `kind`; looking at it changes nothing for the next save.
    pub fn had(&self, kind: &'static Kind) -> Option<Value> {
        lock(&self.seen)
            .get(kind.name)
            .map(|seen| seen.value.clone())
    }

    /// Takes a change that someone else writes to `kind` into what this window has, so it does not
    /// count as this window's own.
    pub fn takes_over(&self, kind: &'static Kind, change: impl FnOnce(&mut Value)) {
        if let Some(seen) = lock(&self.seen).get_mut(kind.name) {
            change(&mut seen.value);
        }
    }

    /// Saves this window's changes to `kind`, whose whole contents here are `now`. A save that
    /// waits for another window counts as done: [`Self::try_again`] writes it.
    pub fn save(self: &Arc<Self>, kind: &'static Kind, now: Value) -> io::Result<()> {
        let Ok(_turn) = self.turn(WAIT) else {
            let mut waiting = lock(&self.waiting);
            waiting.saves.insert(kind.name, (kind, now));
            self.try_again(&mut waiting);
            return Ok(());
        };
        let _writing = lock(&self.writing);
        // Not before: a waiting save that just failed goes back there, and this one is newer.
        lock(&self.waiting).saves.remove(kind.name);
        self.write(kind, now)
    }

    /// Runs `tell`, on another thread, whenever [`Self::failed_late`] has something new to say.
    pub fn on_late_failure(&self, tell: impl Fn() + Send + Sync + 'static) {
        let _ = self.tell.set(Box::new(tell));
    }

    /// Whether a save that counted as done failed since the last call.
    pub fn failed_late(&self) -> bool {
        self.late.swap(false, Ordering::Relaxed)
    }

    /// Writes the saves that still wait for another window, before Nightjar ends or hands over.
    pub fn finish(&self) -> io::Result<()> {
        {
            // Let a write under way end. Never drain a newly queued save without a turn.
            let _writing = lock(&self.writing);
            if lock(&self.waiting).saves.is_empty() {
                return Ok(());
            }
        }
        // Give a slow disk longer on exit. On timeout the saves stay queued.
        let _turn = self.turn(Duration::from_secs(5)).inspect_err(|_| {
            eprintln!("nightjar: pending saves timed out waiting for another window");
        })?;
        self.write_waiting()
    }

    fn try_again(self: &Arc<Self>, waiting: &mut Waiting) {
        if waiting.trying {
            return;
        }
        let files = Arc::clone(self);
        let thread = std::thread::Builder::new().name("nightjar-saves".into());
        let spawned = thread.spawn(move || {
            let _turn = loop {
                std::thread::sleep(AGAIN);
                if let Ok(turn) = files.turn(WAIT) {
                    break turn;
                }
            };
            if files.write_waiting().is_err() {
                files.late.store(true, Ordering::Relaxed);
                if let Some(tell) = files.tell.get() {
                    tell();
                }
            }
        });
        // Without a thread the next save of the file or the end of Nightjar writes it.
        waiting.trying = spawned.is_ok();
    }

    /// A save that fails here waits on, for the next save of its file or the end of Nightjar. Returns
    /// the last failure.
    fn write_waiting(&self) -> io::Result<()> {
        let _writing = lock(&self.writing);
        let waiting = std::mem::take(&mut *lock(&self.waiting));
        let mut result = Ok(());
        for (kind, now) in waiting.saves.into_values() {
            if let Err(e) = self.write(kind, now.clone()) {
                eprintln!("nightjar: saving {} failed: {e}", kind.name);
                let mut waiting = lock(&self.waiting);
                waiting.saves.entry(kind.name).or_insert((kind, now));
                result = Err(e);
            }
        }
        result
    }

    fn turn(&self, wait: Duration) -> Result<Option<File>, Busy> {
        turn(&self.dir, wait)
    }

    fn write(&self, kind: &'static Kind, now: Value) -> io::Result<()> {
        let path = self.dir.join(kind.name);
        self.check_writable(&path)?;
        let text = match read_text(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return Err(left_as_it_is(&path)),
        };
        let seen = lock(&self.seen).get(kind.name).cloned();
        let as_seen = seen.as_ref().is_some_and(|seen| seen.text == text);
        let saved = text.as_deref().map(serde_json::from_str::<Value>);
        let (mut value, whole) = match (saved, seen) {
            (Some(Ok(mut saved)), Some(seen)) if !as_seen => {
                if let Some(tidy) = kind.tidy {
                    tidy(&mut saved);
                }
                let mut merged = merge(&kind.rule, Some(&seen.value), Some(&now), Some(&saved))
                    .unwrap_or_else(|| now.clone());
                if let Some(check) = kind.check {
                    check(&mut merged).map_err(io::Error::other)?;
                }
                (merged, false)
            }
            (Some(Ok(saved)), _) => {
                let mut value = now.clone();
                if let Some(keep) = kind.keep {
                    keep(&saved, &mut value);
                }
                (value, true)
            }
            (Some(Err(e)), _) => {
                // The read that saw it so has kept its copy already.
                if !as_seen {
                    eprintln!("nightjar: {} can't be read: {e}", path.display());
                    back_up(&path, "bad")?;
                }
                (now.clone(), true)
            }
            (None, _) => (now.clone(), true),
        };
        if let Some(stored) = kind.stored {
            stored(&mut value);
        }
        let text = stored_text(kind.name, &value).map_err(io::Error::other)?;
        std::fs::create_dir_all(&self.dir)?;
        write_private(&path, text.as_bytes())?;
        let kept = back_up_copy(&path, text.as_bytes());
        let text = whole.then_some(text);
        lock(&self.seen).insert(kind.name, Seen { value: now, text });
        kept
    }
}

#[test]
fn large_macro_lists_fit_the_same_limit_on_disk_as_in_the_editor() {
    let mut list = crate::shortcuts::Shortcuts::default();
    let step = nightjar_policy::shortcuts::MacroStep::from_chord("CTRL + V", 50, 20).unwrap();
    for _ in 0..32 {
        list.save_steps(None, "Paste", vec![step.clone(); 16], "macro")
            .unwrap();
    }
    let value = serde_json::to_value(&list).unwrap();
    assert!(serde_json::to_string_pretty(&value).unwrap().len() > crate::shortcuts::MAX_BYTES);
    let text = stored_text(super::kinds::SHORTCUTS.name, &value).unwrap();
    assert_eq!(crate::shortcuts::parse(&text).unwrap(), list);
}
