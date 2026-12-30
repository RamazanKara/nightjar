//! A single outstanding read for an author's live preview. Even a slow filesystem
//! cannot block the launcher or start a second worker while the first is waiting.
use super::{Reason, p};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

type Contents = Result<Vec<u8>, Reason>;

const EVERY: Duration = Duration::from_millis(400);

pub(super) struct Author {
    pub(super) path: PathBuf,
    pub(super) bytes: Option<Contents>,
    ask: SyncSender<egui::Context>,
    replies: Receiver<Contents>,
    /// A read is under way. The next one starts a while after its answer, so that a slow network
    /// folder isn't read without a pause.
    waiting: bool,
    next: Instant,
}

impl Author {
    pub(super) fn new(path: PathBuf) -> Self {
        let (ask, requests) = mpsc::sync_channel::<egui::Context>(1);
        let (send, replies) = mpsc::channel();
        let source = path.clone();
        // A failed spawn disconnects replies, just like a worker that stopped.
        let _ = std::thread::Builder::new().spawn(move || {
            for ctx in requests {
                if send.send(read_author(&source)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            path,
            bytes: None,
            ask,
            replies,
            waiting: false,
            next: Instant::now(),
        }
    }

    #[cfg(test)]
    pub(super) fn read_now(&mut self) {
        self.bytes = Some(read_author(&self.path));
    }

    pub(super) fn refresh(&mut self, ctx: &egui::Context) -> bool {
        let now = Instant::now();
        if !self.waiting && self.next <= now {
            self.waiting = true;
            let _ = self.ask.try_send(ctx.clone());
        }
        let bytes = match self.replies.try_recv() {
            Ok(bytes) => bytes,
            Err(TryRecvError::Empty) => {
                // The worker can't wake SDL's wait for events: look again soon.
                let wait = if self.waiting {
                    Duration::from_millis(50)
                } else {
                    self.next - now
                };
                ctx.request_repaint_after(wait);
                return false;
            }
            Err(TryRecvError::Disconnected) => Err(Reason::Invalid),
        };
        self.waiting = false;
        self.next = now + EVERY;
        ctx.request_repaint_after(EVERY);
        if self.bytes.as_ref() == Some(&bytes) {
            return false;
        }
        self.bytes = Some(bytes);
        true
    }
}

fn read_author(path: &Path) -> Contents {
    let file = open_author(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Reason::Missing,
        _ => Reason::Invalid,
    })?;
    if !file.metadata().is_ok_and(|meta| meta.is_file()) {
        return Err(Reason::Invalid);
    }
    let mut bytes = vec![];
    file.take(p::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::Invalid)?;
    Ok(bytes)
}

// The folder may be a link or lie in OneDrive: the author named it. The file itself may not be a link,
// and nothing but a file is opened, so that no pipe or device holds the worker.
// Linux, macOS, iOS and Android open it the POSIX way.
#[cfg(unix)]
fn open_author(path: &Path) -> io::Result<File> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat};
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = open(folder, flags | OFlags::DIRECTORY, Mode::empty())?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let meta = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let flags = flags | OFlags::NOFOLLOW | OFlags::NOCTTY;
    Ok(openat(dir, name, flags, Mode::empty())?.into())
}

// Windows, not Linux or macOS: OneDrive's files are reparse points too, but no links. Only a link's
// tag makes `is_file` false.
#[cfg(not(unix))]
fn open_author(path: &Path) -> io::Result<File> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    File::open(path)
}

#[test]
fn author_reads_regular_files_only() {
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("nightjar-author-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("plugin.json");
    assert_eq!(read_author(&path), Err(Reason::Missing));
    std::fs::write(&path, b"{}").unwrap();
    assert_eq!(read_author(&path).unwrap(), b"{}");
    let other = dir.join("other");
    std::fs::rename(&path, &other).unwrap();
    // POSIX (Linux, macOS): links need no extra permission there, unlike on Windows.
    #[cfg(unix)]
    {
        let folder = dir.with_extension("link");
        std::os::unix::fs::symlink(&dir, &folder).unwrap();
        std::fs::rename(&other, &path).unwrap();
        assert_eq!(read_author(&folder.join("plugin.json")).unwrap(), b"{}");
        std::fs::rename(&path, &other).unwrap();
        std::fs::remove_file(&folder).unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        assert_eq!(read_author(&path), Err(Reason::Invalid));
        std::fs::remove_file(&path).unwrap();
    }
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{CWD, Mode, mkfifoat};
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR).unwrap();
        assert_eq!(read_author(&path), Err(Reason::Invalid));
        std::fs::remove_file(&path).unwrap();
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_file(&other, &path).is_ok() {
            assert_eq!(read_author(&path), Err(Reason::Invalid));
            std::fs::remove_file(&path).unwrap();
        }
        // A junction needs no permission. It is a reparse point, like a folder in OneDrive.
        let folder = dir.with_extension("link");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([&folder, &dir])
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::rename(&other, &path).unwrap();
        assert_eq!(read_author(&folder.join("plugin.json")).unwrap(), b"{}");
        std::fs::rename(&path, &other).unwrap();
        std::fs::remove_dir(&folder).unwrap();
    }
    std::fs::create_dir(&path).unwrap();
    assert_eq!(read_author(&path), Err(Reason::Invalid));
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&other, &path).unwrap();
    assert_eq!(read_author(&path).unwrap(), b"{}");
    std::fs::write(&path, vec![b'x'; p::MAX_BYTES + 32]).unwrap();
    let mut author = Author::new(path);
    let ctx = egui::Context::default();
    author.refresh(&ctx);
    let began = Instant::now();
    while author.bytes.is_none() && began.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(1));
        author.refresh(&ctx);
    }
    let bytes = author.bytes.take().unwrap();
    assert_eq!(bytes.unwrap().len(), p::MAX_BYTES + 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_slow_folder_is_read_once_at_a_time_with_a_pause_after_each_answer() {
    let (ask, asked) = mpsc::sync_channel(1);
    let (send, replies) = mpsc::channel();
    let mut author = Author {
        path: PathBuf::new(),
        bytes: None,
        ask,
        replies,
        waiting: false,
        next: Instant::now(),
    };
    let ctx = egui::Context::default();
    assert!(!author.refresh(&ctx));
    assert!(asked.try_recv().is_ok());
    // Its time has come again, but the first read still runs.
    author.next = Instant::now();
    assert!(!author.refresh(&ctx));
    assert!(asked.try_recv().is_err());
    send.send(Ok(b"{}".to_vec())).unwrap();
    assert!(author.refresh(&ctx));
    assert!(!author.refresh(&ctx));
    assert!(
        asked.try_recv().is_err(),
        "the pause counts from the answer"
    );
    author.next = Instant::now();
    assert!(!author.refresh(&ctx));
    assert!(asked.try_recv().is_ok());
}
