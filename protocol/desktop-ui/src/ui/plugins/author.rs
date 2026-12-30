//! A single outstanding read for an author's live preview. Even a slow filesystem
//! cannot block the launcher or start a second worker while the first is waiting.
use super::{Reason, p};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

type Contents = Result<Vec<u8>, Reason>;

pub(super) struct Author {
    pub(super) path: PathBuf,
    pub(super) bytes: Option<Contents>,
    ask: SyncSender<egui::Context>,
    replies: Receiver<Contents>,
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
            next: Instant::now(),
        }
    }

    pub(super) fn refresh(&mut self, ctx: &egui::Context) -> bool {
        let now = Instant::now();
        if self.next <= now {
            let _ = self.ask.try_send(ctx.clone());
            self.next = now + Duration::from_millis(400);
        }
        ctx.request_repaint_after(self.next - now);
        let bytes = match self.replies.try_recv() {
            Ok(bytes) => bytes,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(Reason::Invalid),
        };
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

fn containing_folder(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Linux and Apple systems can pin the directory and refuse links at open time with openat.
#[cfg(unix)]
fn open_author(path: &Path) -> io::Result<File> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, open, openat, statat};
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let folder = containing_folder(path);
    let dir = open(folder, flags | OFlags::DIRECTORY, Mode::empty())?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let meta = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(openat(dir, name, flags | OFlags::NOCTTY, Mode::empty())?.into())
}

#[cfg(windows)]
fn open_author(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const REPARSE_POINT: u32 = 0x400;
    // Keep the folder open without FILE_SHARE_DELETE until the file handle is ours.
    let folder = containing_folder(path);
    let dir = File::options()
        .access_mode(0)
        .share_mode(3)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(folder)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = File::options()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)?;
    if file.metadata()?.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

// Outside Windows and Unix, do not preview a file without a no-follow open.
#[cfg(not(any(windows, unix)))]
fn open_author(_: &Path) -> io::Result<File> {
    Err(io::ErrorKind::Unsupported.into())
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
    // Unix links need no extra permission, unlike Windows links.
    #[cfg(unix)]
    {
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
    if std::os::windows::fs::symlink_file(&other, &path).is_ok() {
        assert_eq!(read_author(&path), Err(Reason::Invalid));
        std::fs::remove_file(&path).unwrap();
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
    let bytes = author
        .bytes
        .take()
        .unwrap_or_else(|| author.replies.recv_timeout(Duration::from_secs(5)).unwrap());
    assert_eq!(bytes.unwrap().len(), p::MAX_BYTES + 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
