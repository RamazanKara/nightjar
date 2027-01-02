//! File transfer local download safety (`download_into`) and `HostClient::download_to_path`.
//! Pure queue/state logic lives in `nightjar_policy::http::transfers`.

use super::files::{FileError, TransferCancel};
pub use nightjar_policy::http::transfers::{
    Direction, MAX_NAME_UNITS, MAX_RUNNING_DOWNLOADS, MAX_RUNNING_UPLOADS, Problem, Start, State,
    Transfer, Transfers, partial_path, upload_name,
};
use std::io::Write;
use std::path::Path;

/// Part files of downloads running in this process: one is never taken over,
/// however stale it looks.
static LIVE_PARTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));

/// How long a part file may sit before it is an orphan of a stopped download.
const STALE_PART_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn part_key(part: &Path) -> std::path::PathBuf {
    match (part.parent(), part.file_name()) {
        (Some(parent), Some(name)) => {
            let base = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            std::fs::canonicalize(base)
                .unwrap_or_else(|_| base.to_path_buf())
                .join(name)
        }
        _ => std::fs::canonicalize(part).unwrap_or_else(|_| part.to_path_buf()),
    }
}

fn part_is_live(part: &Path) -> bool {
    let key = part_key(part);
    LIVE_PARTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&key)
}

fn register_part(part: &Path) {
    let key = part_key(part);
    LIVE_PARTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key);
}

fn unregister_part(part: &Path) {
    let key = part_key(part);
    LIVE_PARTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&key);
}

/// Whether a part file last modified at `modified` is stale at `now`.
fn part_is_stale(modified: Option<std::time::SystemTime>, now: std::time::SystemTime) -> bool {
    modified
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age > STALE_PART_AGE)
}

/// `<dest>.<n>.part`: the numbered part beside `dest`, mirroring the host's
/// collision names for uploads.
fn numbered_part_path(dest: &Path, n: u32) -> std::path::PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{n}.part"));
    dest.with_file_name(name)
}

fn create_part_file(part: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part)
}

/// Opens the part file for `dest`, not owned by a running download: the plain
/// `.part` first; a stale orphan `.part` (no live download, a day old) is
/// replaced; any other taken `.part` falls back to a numbered one, so a leftover
/// never blocks re-downloading the same file forever.
fn open_part_file(dest: &Path) -> std::io::Result<(std::fs::File, std::path::PathBuf)> {
    let part = partial_path(dest);
    match create_part_file(&part) {
        Ok(file) => {
            register_part(&part);
            return Ok((file, part));
        }
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {}
    }
    let stale = std::fs::metadata(&part)
        .and_then(|meta| meta.modified())
        .is_ok_and(|modified| part_is_stale(Some(modified), std::time::SystemTime::now()));
    if !part_is_live(&part) && stale && std::fs::remove_file(&part).is_ok() {
        match create_part_file(&part) {
            Ok(file) => {
                register_part(&part);
                return Ok((file, part));
            }
            // Another thread raced to recreate `.part` right after removal; fall through to
            // numbered `.1.part..=.99.part` candidates instead of failing the download.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    for n in 1..=99u32 {
        let candidate = numbered_part_path(dest, n);
        match create_part_file(&candidate) {
            Ok(file) => {
                register_part(&candidate);
                return Ok((file, candidate));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("{}: all numbered part files are taken", part.display()),
    ))
}

/// Runs `fetch` into a new file beside `dest` and moves it to `dest` only when `fetch` succeeded
/// and the file is on disk. The part file is `<dest>.part`, or a numbered one when that is
/// taken (see [`open_part_file`]), and a file that took `dest` during the download is not
/// replaced: that fails the download. On any other failure, a cancel included, the partial
/// file is deleted (one that can't be is named in the error) and `dest` is left as it was: a
/// short file never carries the name.
pub fn download_into(
    dest: &Path,
    fetch: impl FnOnce(&mut dyn Write) -> Result<u64, FileError>,
) -> Result<u64, FileError> {
    let (mut file, part) = open_part_file(dest).map_err(|e| {
        FileError::Local(std::io::Error::new(
            e.kind(),
            format!("{}: {e}", partial_path(dest).display()),
        ))
    })?;
    let result = fetch(&mut file).and_then(|size| {
        file.sync_all().map_err(FileError::Local)?;
        Ok(size)
    });
    drop(file);
    let result = result
        .and_then(|size| {
            move_partial(&part, dest).map_err(FileError::Local)?;
            Ok(size)
        })
        .map_err(|error| discard_partial(&part, error));
    unregister_part(&part);
    result
}

/// Moves the finished download `part` to `dest`, which must still be free: a file that took
/// the name during the download is never replaced, and the move fails naming it.
pub(super) fn move_partial(part: &Path, dest: &Path) -> std::io::Result<()> {
    rename_new(part, dest).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => std::io::Error::new(
            e.kind(),
            format!(
                "{} appeared during the download and was not replaced",
                dest.display()
            ),
        ),
        _ => e,
    })
}

/// Deletes the partial file of a failed download and returns `error`, or, when the file stays,
/// an error that names it beside `error`.
pub(super) fn discard_partial(part: &Path, error: FileError) -> FileError {
    match std::fs::remove_file(part) {
        Ok(()) => error,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => error,
        Err(e) => FileError::Local(std::io::Error::new(
            e.kind(),
            format!(
                "{error}; the partial file {} is left, it could not be deleted: {e}",
                part.display()
            ),
        )),
    }
}

/// `std::fs::rename`, except that an existing `to` fails it with `AlreadyExists` instead of
/// being replaced.
#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let wide = |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are NUL-terminated and outlive the call. Without MOVEFILE_REPLACE_EXISTING
    // an existing target fails the move (ERROR_ALREADY_EXISTS).
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// `std::fs::rename`, except that an existing `to` fails it with `AlreadyExists` instead of
/// being replaced: `renameat2(RENAME_NOREPLACE)`, or a hard link and unlink where the file
/// system does not have it.
#[cfg(target_os = "linux")]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |path: &Path| {
        std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))
    };
    let (from_c, to_c) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated and outlive the call.
    let moved = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if moved == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS) => link_and_unlink(from, to),
        _ => Err(error),
    }
}

// Non-Linux POSIX/Unix (macOS, iOS, Android, BSD): no renameat2 RENAME_NOREPLACE; use link+unlink.
#[cfg(all(unix, not(target_os = "linux")))]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    link_and_unlink(from, to)
}

// OS: non-Windows, non-Unix targets (e.g. wasm32-wasip1): fallback copy+unlink.
#[cfg(not(any(windows, unix)))]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    copy_new_and_unlink(from, to)
}

/// A link fails on an existing target, so nothing is replaced. Where the filesystem or sandbox
/// forbids hard links, falls back to creating `to` exclusively if absent (or failing `AlreadyExists`).
// POSIX/Unix (Linux fallback, macOS, iOS, Android): atomic no-overwrite move via hard_link + unlink.
#[cfg(unix)]
fn link_and_unlink(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Unsupported
            ) || matches!(
                e.raw_os_error(),
                Some(libc::EPERM | libc::EXDEV | libc::EOPNOTSUPP | libc::ENOSYS | libc::EINVAL)
            ) =>
        {
            copy_new_and_unlink(from, to)
        }
        Err(e) => Err(e),
    }
}

/// Opens `from` before exclusively creating `to` so a missing source never leaves an empty target.
// POSIX/Unix (Linux, macOS, iOS, Android) fallback when hard links are forbidden; tested everywhere.
#[cfg(any(unix, target_arch = "wasm32", test))]
fn copy_new_and_unlink(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut src = std::fs::File::open(from)?;
    let mut created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    if let Err(copy_err) = std::io::copy(&mut src, &mut created).and_then(|_| created.sync_all()) {
        drop(created);
        let _ = std::fs::remove_file(to);
        return Err(copy_err);
    }
    drop(created);
    let _ = std::fs::remove_file(from);
    Ok(())
}

impl<P> crate::http::Client<P> {
    /// Downloads the host's `name` to the file `dest` through [`download_into`], with
    /// `download_file`'s size check, progress and cancel.
    pub fn download_to_path(
        &self,
        name: &str,
        listed: u64,
        dest: &Path,
        progress: &mut dyn FnMut(u64, u64),
        stop: &TransferCancel,
    ) -> Result<u64, FileError> {
        download_into(dest, |sink| {
            self.download_file(name, listed, sink, progress, stop)
        })
    }
}

#[cfg(test)]
mod tests;
