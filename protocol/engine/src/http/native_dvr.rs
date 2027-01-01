//! Stream DVR over the native API (`/api/native/v1/dvr*`), for a host that lists
//! `stream.dvr` (and `stream.dvr.download` for streaming clip downloads): the DVR state, saving
//! a clip, starting and stopping a recording, listing, deleting, and downloading saved clips.
//! A running stream asks over control message 0x554A instead; these calls serve a client
//! without that stream (the PC's page, a companion device). Types come from
//! `rubylight_native_api::dvr`.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::super::native_api::PREFIX;
use super::super::native_api::dvr::{
    ClipList, ClipRequest, ClipSaved, DvrStatus, RecordAction, RecordRequest, RecordResult,
    valid_clip_id,
};
use super::super::transport::{self, Request, Timeouts};
use super::{
    ACTION_READ_TIMEOUT, Error, LONG_CONNECT_TIMEOUT, MAX_JSON_BYTES, READ_TIMEOUT,
    error_of, url_component,
};

/// Most clips one page of [`crate::http::Client::dvr_clips`] asks for.
pub const MAX_CLIPS_PAGE: u32 = 200;

/// Read timeout for saving a replay clip or starting/stopping a recording: exceeds the host's
/// 120 s `API_WAIT` so large clip mux writes finish or return the host's error cleanly.
const DVR_ACTION_READ_TIMEOUT: Duration = Duration::from_secs(125);

/// Idle read timeout while streaming a saved MP4 clip download.
const DVR_DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(35);

/// How long another run's part file may go without a write before it is a leftover. A running
/// download gives up after [`DVR_DOWNLOAD_IDLE_TIMEOUT`] without data.
const STALE_PART_AGE: Duration = Duration::from_secs(60 * 60);

static PART_SEQ: AtomicU64 = AtomicU64::new(0);

fn validate_clip_id(id: &str) -> Result<(), Error> {
    if valid_clip_id(id) {
        Ok(())
    } else {
        Err(Error::InvalidArgument(format!("invalid DVR clip id: {id}")))
    }
}

/// Captures the first local `Write` I/O error and exact written byte count so disk failures are
/// not misreported as network errors.
struct CountingSink<'a> {
    inner: &'a mut dyn Write,
    written: u64,
    error: Option<std::io::Error>,
}

impl<'a> CountingSink<'a> {
    fn new(inner: &'a mut dyn Write) -> Self {
        Self {
            inner,
            written: 0,
            error: None,
        }
    }

    fn record(&mut self, error: std::io::Error) -> std::io::Error {
        if error.kind() == ErrorKind::Interrupted {
            return error;
        }
        let copy = std::io::Error::new(error.kind(), error.to_string());
        self.error.get_or_insert(error);
        copy
    }
}

impl Write for CountingSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self.inner.write(bytes) {
            Ok(n) => {
                self.written = self.written.saturating_add(n as u64);
                Ok(n)
            }
            Err(e) => Err(self.record(e)),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush().map_err(|e| self.record(e))
    }
}

fn part_path(dest: &Path) -> Result<PathBuf, Error> {
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| Error::InvalidArgument("destination path must name a file".into()))?;
    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_name = format!(".{file_name}.{}.{seq}.part", std::process::id());
    Ok(match dest.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(temp_name),
        _ => PathBuf::from(temp_name),
    })
}

/// Whether `name` is a clip's part file as [`part_path`] names it, made by another process.
fn is_part_of_another_run(name: &str) -> bool {
    let Some(fields) = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".part"))
    else {
        return false;
    };
    let mut fields = fields.rsplitn(3, '.');
    let mut number = || fields.next().and_then(|field| field.parse::<u64>().ok());
    let (seq, pid) = (number(), number());
    let clip = fields.next().unwrap_or_default();
    seq.is_some()
        && pid.is_some_and(|pid| pid != u64::from(std::process::id()))
        && [".mp4", ".mkv", ".webm", ".mp4.part"]
            .iter()
            .any(|ext| clip.ends_with(ext))
}

/// Deletes the part files in `dir` of downloads that ended with their process (the app was closed
/// or killed, so nothing removed them): each is hidden and up to a whole clip.
fn sweep_part_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_str()
            .is_some_and(is_part_of_another_run)
        {
            continue;
        }
        // Not the entry's own metadata: Windows leaves the time in the folder's listing as it was
        // until the writer closes the file.
        let stale = std::fs::symlink_metadata(entry.path())
            .ok()
            .filter(|meta| meta.is_file())
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > STALE_PART_AGE);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn open_part_file(dest: &Path) -> Result<(PathBuf, File), Error> {
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
        sweep_part_files(parent);
    }
    let part = part_path(dest)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    Ok((part, file))
}

fn is_staging_part_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("part"))
}

/// Copies `part` into a brand-new `dest` using `create_new(true)` (`O_CREAT | O_EXCL` /
/// `CREATE_NEW`) when the destination filesystem does not support hard links (e.g. FAT32/exFAT).
/// Never overwrites an existing file; removes `dest` if copying fails before completion.
fn copy_no_overwrite(part: &Path, dest: &Path) -> std::io::Result<()> {
    let mut dst = OpenOptions::new().write(true).create_new(true).open(dest)?;
    let mut src = File::open(part)?;
    let copy_res = std::io::copy(&mut src, &mut dst)
        .and_then(|_| dst.flush())
        .and_then(|()| dst.sync_all());
    drop(dst);
    drop(src);
    if let Err(err) = copy_res {
        let _ = std::fs::remove_file(dest);
        return Err(err);
    }
    let _ = std::fs::remove_file(part);
    Ok(())
}

/// Publishes `part` to `dest` with atomic no-overwrite semantics: uses `hard_link` + `remove_file`
/// so an existing clip at `dest` is never overwritten or deleted, falling back to `create_new`
/// copy only on filesystems where hard links are unsupported.
fn publish_no_overwrite(part: &Path, dest: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(part, dest) {
        Ok(()) => {
            let _ = std::fs::remove_file(part);
            Ok(())
        }
        Err(err) if matches!(err.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {
            Err(err)
        }
        Err(_) => copy_no_overwrite(part, dest),
    }
}

/// Builds a numbered sibling candidate (`stem (n).ext`) in the same directory as `base`.
fn numbered_candidate_path(base: &Path, suffix: u64) -> PathBuf {
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("clip");
    let ext = base.extension().and_then(|e| e.to_str());
    let name = match ext {
        Some(ext) if !ext.is_empty() => format!("{stem} ({suffix}).{ext}"),
        _ => format!("{stem} ({suffix})"),
    };
    match base.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
        _ => PathBuf::from(name),
    }
}

/// Publishes `part` to `dest`: allows atomic replacement ONLY for app-owned `.part` staging files
/// (never calling `remove_file(dest)` before rename), and enforces atomic no-overwrite semantics
/// for all user-facing clip paths.
fn publish_file(part: &Path, dest: &Path) -> std::io::Result<()> {
    if is_staging_part_path(dest) {
        std::fs::rename(part, dest)
    } else {
        publish_no_overwrite(part, dest)
    }
}

/// Publishes `part` to `dest` with atomic no-overwrite semantics, retrying unique numbered
/// sibling suffixes (`stem (2).ext`, `stem (3).ext`, ...) on `AlreadyExists` collisions so an
/// existing clip is never overwritten. Returns the actual published destination path.
fn publish_file_unique(part: &Path, dest: &Path) -> std::io::Result<PathBuf> {
    if is_staging_part_path(dest) {
        std::fs::rename(part, dest)?;
        return Ok(dest.to_path_buf());
    }
    match publish_no_overwrite(part, dest) {
        Ok(()) => return Ok(dest.to_path_buf()),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    for n in 2u64..=10_000 {
        let candidate = numbered_candidate_path(dest, n);
        match publish_no_overwrite(part, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    // Fallback if all 10,000 numbered suffixes exist: PID + monotonic counter, still no-overwrite.
    let pid = std::process::id();
    for _ in 0..1024 {
        let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
        let stem = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("clip");
        let ext = dest.extension().and_then(|e| e.to_str());
        let name = match ext {
            Some(ext) if !ext.is_empty() => format!("{stem}-{pid}-{seq}.{ext}"),
            _ => format!("{stem}-{pid}-{seq}"),
        };
        let candidate = match dest.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(name),
            _ => PathBuf::from(name),
        };
        match publish_no_overwrite(part, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        ErrorKind::AlreadyExists,
        "could not allocate unique clip destination path without overwriting existing files",
    ))
}

impl<P> crate::http::Client<P> {
    /// The DVR state for the current stream (`GET /dvr`).
    pub fn dvr_status(&self) -> Result<DvrStatus, Error> {
        self.native("dvr", None, MAX_JSON_BYTES, READ_TIMEOUT)
    }

    /// Saves the replay buffer's last `duration_secs` seconds, or the whole buffer for `None`
    /// (`POST /dvr/clip`); the host clamps it to at least 5 seconds and at most its buffer. A
    /// refusal is an [`Error::Api`] with `dvr_refused` and the reason in its message.
    pub fn save_dvr_clip(&self, duration_secs: Option<u16>) -> Result<ClipSaved, Error> {
        let body = serde_json::to_vec(&ClipRequest { duration_secs })
            .map_err(|e| Error::InvalidArgument(format!("dvr clip: {e}")))?;
        // Writing the clip waits for the host to finish it.
        self.native(
            "dvr/clip",
            Some(&body),
            MAX_JSON_BYTES,
            DVR_ACTION_READ_TIMEOUT,
        )
    }

    /// Starts or stops a recording (`POST /dvr/record`); a stop carries the finished clip.
    pub fn dvr_record(&self, action: RecordAction) -> Result<RecordResult, Error> {
        let body = serde_json::to_vec(&RecordRequest { action })
            .map_err(|e| Error::InvalidArgument(format!("dvr record: {e}")))?;
        self.native(
            "dvr/record",
            Some(&body),
            MAX_JSON_BYTES,
            DVR_ACTION_READ_TIMEOUT,
        )
    }

    /// One page of saved clips, newest first (`GET /dvr/clips`): up to `limit` (at most
    /// [`MAX_CLIPS_PAGE`]), after the `cursor` of the page before.
    pub fn dvr_clips(&self, limit: u32, cursor: Option<&str>) -> Result<ClipList, Error> {
        let mut path = format!("dvr/clips?limit={}", limit.clamp(1, MAX_CLIPS_PAGE));
        if let Some(cursor) = cursor.filter(|c| !c.is_empty()) {
            path.push_str("&cursor=");
            path.push_str(&url_component(cursor));
        }
        self.native(&path, None, MAX_JSON_BYTES, READ_TIMEOUT)
    }

    /// Deletes a saved DVR clip (`DELETE /api/native/v1/dvr/clips/{id}`). Requires Host control
    /// on the host; returns `Ok(())` on 204 No Content (or any 2xx) and [`Error::Api`] on
    /// refusal (`403 host_control_required`, `404 not_found`, etc.).
    pub fn delete_dvr_clip(&self, id: &str) -> Result<(), Error> {
        validate_clip_id(id)?;
        let path = format!("{}/dvr/clips/{id}", PREFIX.trim_start_matches('/'));
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(ACTION_READ_TIMEOUT),
            },
            body_limit: MAX_JSON_BYTES,
        };
        let response = transport::send_request("DELETE", &request, &self.cancel, &[], None)?;
        if (200..=299).contains(&response.status) {
            return Ok(());
        }
        Err(error_of(response, &path))
    }

    /// Streams a saved DVR clip (`GET /api/native/v1/dvr/clips/{id}/content`) directly into
    /// `sink` without buffering the whole file in memory, reporting `(bytes_done, total_bytes)`
    /// via `progress`. Only when the capabilities list `stream.dvr.download`.
    pub fn download_dvr_clip_to_writer(
        &self,
        id: &str,
        sink: &mut dyn Write,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<u64, Error> {
        validate_clip_id(id)?;
        let path = format!("{}/dvr/clips/{id}/content", PREFIX.trim_start_matches('/'));
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(DVR_DOWNLOAD_IDLE_TIMEOUT),
            },
            body_limit: MAX_JSON_BYTES,
        };
        let mut counting = CountingSink::new(sink);
        let transfer_cancel = transport::Cancel::default();
        let res = transport::download(
            &request,
            &self.cancel,
            &mut counting,
            progress,
            &transfer_cancel,
        );
        match res {
            Ok(response) if response.status == 200 => Ok(counting.written),
            Ok(response) if (201..=299).contains(&response.status) => Err(Error::Status {
                code: i32::from(response.status),
                message: response.reason,
            }),
            Ok(response) => Err(error_of(response, &path)),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => Err(counting.error.map_or(error, Error::Io)),
        }
    }

    /// Streams a saved DVR clip (`GET /api/native/v1/dvr/clips/{id}/content`) to a temporary
    /// sibling `.part` file, flushes and syncs it, and publishes it to `dest` on completion.
    /// App-owned `.part` staging destinations are replaced atomically via rename; user clip paths
    /// use atomic no-overwrite publishing and fail with `AlreadyExists` rather than overwriting an
    /// existing clip. On any error or cancellation the partial file is removed and `dest` is left
    /// untouched. Only when the capabilities list `stream.dvr.download`.
    pub fn download_dvr_clip(
        &self,
        id: &str,
        dest: &Path,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<u64, Error> {
        validate_clip_id(id)?;
        let (part, mut file) = open_part_file(dest)?;
        let written = match self.download_dvr_clip_to_writer(id, &mut file, &mut progress) {
            Ok(bytes) => bytes,
            Err(err) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(err);
            }
        };
        if let Err(err) = file.flush().and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(Error::Io(err));
        }
        drop(file);
        if let Err(err) = publish_file(&part, dest) {
            let _ = std::fs::remove_file(&part);
            return Err(Error::Io(err));
        }
        Ok(written)
    }

    /// Like [`Self::download_dvr_clip`], but resolves destination collisions atomically by picking
    /// a unique sibling suffix (`clip (2).mp4`, `clip (3).mp4`, ...) without ever overwriting an
    /// existing file, returning `(actual_dest_path, bytes_written)`.
    pub fn download_dvr_clip_unique(
        &self,
        id: &str,
        dest: &Path,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<(PathBuf, u64), Error> {
        validate_clip_id(id)?;
        let (part, mut file) = open_part_file(dest)?;
        let written = match self.download_dvr_clip_to_writer(id, &mut file, &mut progress) {
            Ok(bytes) => bytes,
            Err(err) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(err);
            }
        };
        if let Err(err) = file.flush().and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(Error::Io(err));
        }
        drop(file);
        match publish_file_unique(&part, dest) {
            Ok(final_path) => Ok((final_path, written)),
            Err(err) => {
                let _ = std::fs::remove_file(&part);
                Err(Error::Io(err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "nightjar-native-dvr-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dvr_write_timeout_exceeds_host_api_wait() {
        assert_eq!(DVR_ACTION_READ_TIMEOUT, Duration::from_secs(125));
        assert!(DVR_ACTION_READ_TIMEOUT > super::super::ACTION_READ_TIMEOUT);
    }

    #[test]
    fn clip_id_validation_rejects_traversal_and_invalid_ids() {
        assert!(validate_clip_id("20261126-120000-replay-ab12").is_ok());
        for bad in ["", "short", "../secret", "a/b/cdefgh", "bad.clip.id"] {
            assert!(
                matches!(validate_clip_id(bad), Err(Error::InvalidArgument(_))),
                "{bad}"
            );
        }
    }

    /// Closing the app during a download leaves its part file: the next download removes it, but
    /// neither one still being written nor any other file in the folder.
    #[test]
    fn a_download_removes_the_part_files_of_an_app_that_was_closed() {
        let dir = temp_test_dir("leftovers");
        let other_pid = u64::from(std::process::id()) + 1;
        let old = std::time::SystemTime::now() - 2 * STALE_PART_AGE;
        let file = |name: String, modified: Option<std::time::SystemTime>| {
            let path = dir.join(name);
            let file = File::create(&path).unwrap();
            if let Some(modified) = modified {
                file.set_modified(modified).unwrap();
            }
            path
        };
        let leftovers = [
            file(format!(".Game-1 (2).mp4.{other_pid}.0.part"), Some(old)),
            file(format!(".Game-2.webm.{other_pid}.12.part"), Some(old)),
            file(format!(".clip-3.mp4.part.{other_pid}.1.part"), Some(old)),
        ];
        let kept = [
            file(format!(".Game-4.mp4.{other_pid}.0.part"), None),
            file(
                format!(".Game-5.mp4.{}.0.part", std::process::id()),
                Some(old),
            ),
            file("Game-6.mp4".into(), Some(old)),
            file("Game-7.mp4.part".into(), Some(old)),
            file(".Game-8.mp4.part".into(), Some(old)),
            file(format!("Game-9.mp4.{other_pid}.0.part"), Some(old)),
            file(format!(".notes.txt.{other_pid}.0.part"), Some(old)),
        ];

        let (part, _file) = open_part_file(&dir.join("Game-10.mp4")).unwrap();

        for path in &leftovers {
            assert!(!path.exists(), "{}", path.display());
        }
        for path in kept.iter().chain([&part]) {
            assert!(path.exists(), "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_file_preserves_existing_clip_and_allows_part_staging_replacement() {
        let dir = temp_test_dir("publish");
        let existing = dir.join("clip.mp4");
        std::fs::write(&existing, b"original-clip").unwrap();

        let part = dir.join(".clip.mp4.1.part");
        std::fs::write(&part, b"new-clip").unwrap();
        let err = publish_file(&part, &existing).expect_err("must not overwrite existing clip");
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&existing).unwrap(), b"original-clip");
        assert!(part.exists(), "part remains until caller cleans up");
        let _ = std::fs::remove_file(&part);

        // App-owned `.part` staging files (such as Android cache temp files) may be replaced.
        let staging = dir.join("clip-stage.mp4.part");
        std::fs::write(&staging, b"").unwrap();
        let part2 = dir.join(".clip-stage.mp4.2.part");
        std::fs::write(&part2, b"staged-bytes").unwrap();
        publish_file(&part2, &staging).expect("staging .part replacement succeeds");
        assert_eq!(std::fs::read(&staging).unwrap(), b"staged-bytes");
        assert!(!part2.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_file_unique_retries_suffixes_without_overwriting() {
        let dir = temp_test_dir("unique");
        let base = dir.join("game-clip.mp4");
        let dup2 = dir.join("game-clip (2).mp4");
        std::fs::write(&base, b"first").unwrap();
        std::fs::write(&dup2, b"second").unwrap();

        let part = dir.join(".game-clip.mp4.3.part");
        std::fs::write(&part, b"third").unwrap();
        let published = publish_file_unique(&part, &base).expect("unique suffix succeeds");
        assert_eq!(published, dir.join("game-clip (3).mp4"));
        assert_eq!(std::fs::read(&base).unwrap(), b"first");
        assert_eq!(std::fs::read(&dup2).unwrap(), b"second");
        assert_eq!(std::fs::read(&published).unwrap(), b"third");
        assert!(!part.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
