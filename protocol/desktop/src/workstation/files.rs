//! Workstation Mode shared-folder browsing, streaming SHA-256 preparation,
//! exclusive download staging, and bidirectional resumable `RWBN`/`RWFT` file
//! transfer tracking.
//!
//! Enforces the exact wire ID conventions shared with the Rubylight host:
//! 1. `RWBN` kind `11` direct downloads: `POST /workstation/files` `Stat` first,
//!    then `source_id = entry_id`, `destination_id = entry_id`, plus `share`,
//!    `version`, `size`, `sha256`, and `policy_revision` from the `Stat` reply.
//! 2. `RWBN` kind `11` direct uploads: `PrepareUpload` first, then pass the exact
//!    `PreparedUpload` reservation (`share_id`, `source_id`, `destination_id`,
//!    `version`, `policy_revision`).
//! 3. `RWBN` kind `7` clipboard downloads: `destination_id = entry.source`.
//! 4. `RWBN` kind `7` clipboard uploads: `destination_id = 1` (Workstation
//!    private downloads folder).
//!
//! Zero OS filesystem paths are ever logged or formatted via `Debug`.

use std::fmt;
use std::fs::{self, File as FsFile, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};

use nightjar_core::http::ClientIdentity;
use nightjar_core::http::native_api::workstation::{
    AttachmentTicket, FileEntrySummary, FilesOperation, FilesReply, FilesRequest,
    MAX_FILE_NAME_BYTES, MAX_FILE_SIZE_BYTES, PreparedUpload,
};
use nightjar_core::work_clipboard::FileEntry;
use nightjar_core::work_connection::PendingDirectFile;
pub use nightjar_core::work_files::StreamingSha256;
use nightjar_core::work_files::{self, Direction, File as WireFile, Negotiation, Transfer};
use nightjar_desktop_config::strings::en;
use nightjar_desktop_media::workstation::volatile_zero_bytes;
use nightjar_desktop_ui::ui::work::{
    TransferDirection, TransferOrigin as UiTransferOrigin, TransferStatus, WorkFileTransfer,
    WorkRole,
};

use crate::config::HostRecord;

/// Canonical destination ID for `RWBN` kind `7` clipboard uploads (private
/// Workstation downloads folder on the host).
pub const CLIPBOARD_UPLOAD_DESTINATION_ID: u64 = 1;

/// Fixed concurrency cap for the bounded workstation file I/O worker pool (M3).
const WORK_FILES_POOL_THREADS: usize = 3;
/// Maximum queued background file jobs before applying backpressure (M3).
const WORK_FILES_QUEUE_CAP: usize = 64;
/// Maximum aggregate staged download bytes retained simultaneously across transfers (M3).
const MAX_AGGREGATE_STAGING_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Safety headroom kept free on the staging filesystem (16 MiB).
const MIN_FREE_SPACE_HEADROOM_BYTES: u64 = 16 * 1024 * 1024;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);
static ACTIVE_STAGING_BYTES: AtomicU64 = AtomicU64::new(0);

/// Immutable identity binding every queued Work intent, file picker callback,
/// drag-and-drop path, worker job, and worker reply to one exact local attachment
/// instance (B2). Never exposes the raw attachment token in `Debug`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AttachmentIdentity {
    pub host_id: u64,
    pub attachment_epoch: u64,
    pub generation: u64,
    pub role: WorkRole,
    pub token_digest: [u8; 32],
}

impl AttachmentIdentity {
    /// Builds an immutable identity for a live attachment ticket and monotonic local epoch.
    pub fn from_ticket(host_id: u64, attachment_epoch: u64, ticket: &AttachmentTicket) -> Self {
        let mut hasher = StreamingSha256::new();
        hasher.update(ticket.attachment_token.as_bytes());
        let role = super::projection::map_role(ticket.role);
        Self {
            host_id,
            attachment_epoch,
            generation: ticket.generation,
            role,
            token_digest: hasher.finalize(),
        }
    }
}

impl fmt::Debug for AttachmentIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AttachmentIdentity")
            .field("host_id", &self.host_id)
            .field("attachment_epoch", &self.attachment_epoch)
            .field("generation", &self.generation)
            .field("role", &self.role)
            .finish_non_exhaustive()
    }
}

/// Approved upload destination bound to a picker or drag-and-drop operation (B2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovedUploadTarget {
    pub share_id: u64,
    pub parent_entry: Option<u64>,
}

/// Computes streaming SHA-256 and exact byte length of a local file without loading it into RAM.
/// Returns the ALREADY-OPEN verified file handle alongside its digest and size so callers never
/// reopen by pathname (B4), and checks `cancel` inside every 64 KiB read iteration (B2/M3).
pub fn open_and_hash_local_file(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<(FsFile, [u8; 32], u64), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err(en("Upload preparation cancelled.").to_owned());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    // POSIX/Unix O_NOFOLLOW prevents following symlink swaps when opening a user-selected file.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts
        .open(path)
        .map_err(|_| en("Could not open the selected file.").to_owned())?;
    let meta = file
        .metadata()
        .map_err(|_| en("Could not inspect the selected file.").to_owned())?;
    if !meta.is_file() {
        return Err(en("Choose a regular file to upload to the second desktop.").to_owned());
    }
    let expected_size = meta.len();
    if expected_size > MAX_FILE_SIZE_BYTES {
        return Err(en("The file exceeds the 16 GiB limit for the second desktop.").to_owned());
    }
    let mut hasher = StreamingSha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut read_total = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            volatile_zero_bytes(&mut buf);
            return Err(en("Upload preparation cancelled.").to_owned());
        }
        let n = file.read(&mut buf).map_err(|_| {
            volatile_zero_bytes(&mut buf);
            en("Failed while reading the selected file.").to_owned()
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        read_total = read_total.saturating_add(n as u64);
        if read_total > MAX_FILE_SIZE_BYTES {
            volatile_zero_bytes(&mut buf);
            return Err(en("The file exceeds the 16 GiB limit for the second desktop.").to_owned());
        }
    }
    volatile_zero_bytes(&mut buf);
    if read_total != expected_size {
        return Err(en("The selected file changed while preparing the upload.").to_owned());
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| en("Could not rewind the selected file.").to_owned())?;
    Ok((file, hasher.finalize(), read_total))
}

/// Formats a 32-byte digest as 64 lowercase hexadecimal ASCII characters.
pub fn sha256_to_hex(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Parses a 64-character hexadecimal SHA-256 string into 32 raw bytes.
pub fn parse_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let hex_val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_val(bytes[i * 2])?;
        let lo = hex_val(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

/// Validates and returns an exact safe single-component filename matching host
/// `FilesRequest` / `client/protocol/native-api/src/workstation.rs` rules (L1):
/// NEVER strips leading/trailing spaces or controls via `.trim()` — rejects them instead.
pub fn safe_file_basename(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_FILE_NAME_BYTES
        || raw.starts_with(' ')
        || matches!(raw, "." | "..")
        || raw.ends_with(['.', ' '])
        || raw.chars().any(|ch| {
            matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || ch.is_control()
        })
    {
        return None;
    }
    let stem = raw.split('.').next().unwrap_or(raw).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) || upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return None;
    }
    Some(raw.to_owned())
}

// ---------------------------------------------------------------------------
// Wire contract constructors (Wave 19A host conventions #1-#4)
// ---------------------------------------------------------------------------

/// Convention #1 (`RWBN` kind `11` direct download):
/// sets `source = stat.entry_id` AND `destination = stat.entry_id`.
/// Enforces non-zero `stat.version` instead of substituting `1` (L1).
pub fn direct_download_file(share_id: u64, stat: &FileEntrySummary) -> Result<WireFile, String> {
    stat.validate()
        .map_err(|_| en("The host Stat reply failed validation.").to_owned())?;
    if stat.is_dir {
        return Err(en("Directories cannot be downloaded directly as a single file.").to_owned());
    }
    if stat.version == 0 {
        return Err(en("The host Stat reply carried a zero file version.").to_owned());
    }
    let sha_hex = stat
        .sha256
        .as_deref()
        .ok_or_else(|| en("The host Stat reply did not provide a SHA-256 digest.").to_owned())?;
    let sha256 = parse_sha256_hex(sha_hex)
        .ok_or_else(|| en("The host Stat reply carried an invalid SHA-256 digest.").to_owned())?;
    let file = WireFile {
        direction: Direction::Download,
        share: share_id,
        source: stat.entry_id,
        version: stat.version,
        destination: stat.entry_id,
        size: stat.size,
        sha256,
    };
    file.validate()
        .map_err(|_| en("Direct download parameters failed wire validation.").to_owned())?;
    Ok(file)
}

/// Convention #2 (`RWBN` kind `11` direct upload):
/// uses the exact `PreparedUpload` reservation IDs (`share_id`, `source_id`, `destination_id`, `version`).
pub fn direct_upload_file(
    prep: &PreparedUpload,
    size: u64,
    sha256: [u8; 32],
) -> Result<WireFile, String> {
    prep.validate()
        .map_err(|_| en("The host PrepareUpload reservation failed validation.").to_owned())?;
    let file = WireFile {
        direction: Direction::Upload,
        share: prep.share_id,
        source: prep.source_id,
        version: prep.version,
        destination: prep.destination_id,
        size,
        sha256,
    };
    file.validate()
        .map_err(|_| en("Direct upload reservation failed wire validation.").to_owned())?;
    Ok(file)
}

/// Convention #3 (`RWBN` kind `7` clipboard download):
/// sets `destination = entry.source`.
pub fn clipboard_download_file(entry: &FileEntry) -> Result<WireFile, String> {
    work_files::reference(Direction::Download, entry, entry.source)
        .map_err(|_| en("Clipboard download offer failed wire validation.").to_owned())
}

/// Convention #4 (`RWBN` kind `7` clipboard upload):
/// sets `destination = 1` (private Workstation downloads folder).
pub fn clipboard_upload_file(entry: &FileEntry) -> Result<WireFile, String> {
    work_files::reference(Direction::Upload, entry, CLIPBOARD_UPLOAD_DESTINATION_ID)
        .map_err(|_| en("Clipboard upload selection failed wire validation.").to_owned())
}

// ---------------------------------------------------------------------------
// Private exclusive staging, space accounting & handle-preserving atomic publish (B4 + M3)
// ---------------------------------------------------------------------------

/// RAII budget reservation keeping aggregate staged download bytes bounded (M3).
#[derive(Debug)]
pub struct StagingReservation {
    bytes: u64,
}

impl StagingReservation {
    fn acquire(bytes: u64) -> Result<Self, String> {
        let mut current = ACTIVE_STAGING_BYTES.load(Ordering::SeqCst);
        loop {
            let next = current
                .checked_add(bytes)
                .ok_or_else(|| en("Insufficient staging space for this download.").to_owned())?;
            if next > MAX_AGGREGATE_STAGING_BYTES {
                return Err(en("Finish another download before starting this one.").to_owned());
            }
            match ACTIVE_STAGING_BYTES.compare_exchange_weak(
                current,
                next,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Ok(Self { bytes }),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for StagingReservation {
    fn drop(&mut self) {
        if self.bytes > 0 {
            let _ = ACTIVE_STAGING_BYTES.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |cur| {
                Some(cur.saturating_sub(self.bytes))
            });
            self.bytes = 0;
        }
    }
}

fn staging_root_candidate() -> PathBuf {
    if let Some(base) = directories::BaseDirs::new() {
        let dir = base.cache_dir().join("nightjar").join("work-staging");
        return dir;
    }
    // POSIX/Unix per-UID temp fallback when BaseDirs is unavailable.
    #[cfg(unix)]
    {
        // SAFETY: `libc::geteuid` is an always-safe thread-safe POSIX query taking no pointers.
        let uid = unsafe { libc::geteuid() };
        std::env::temp_dir().join(format!("nightjar-work-staging-{uid}"))
    }
    // Non-Unix (Windows/other platform) staging temp fallback.
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("nightjar-work-staging")
    }
}

/// Ensures `dir` exists as a real, non-symlink, owner-private (`0700` on POSIX) directory (B4).
pub fn prepare_private_staging_dir(dir: &Path) -> Result<PathBuf, String> {
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent).map_err(|_| {
            en("Nightjar couldn’t create a temporary folder for this transfer.").to_owned()
        })?;
    }
    // POSIX/Unix owner-private 0700 directory creation & ownership verification.
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        // SAFETY: `libc::geteuid` is an always-safe POSIX query taking no pointers.
        let my_uid = unsafe { libc::geteuid() };
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(en("Could not create private staging directory.").to_owned()),
        }
        let meta = fs::symlink_metadata(dir)
            .map_err(|_| en("Could not verify private staging directory.").to_owned())?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(en("Private staging path is not a regular directory.").to_owned());
        }
        if meta.uid() != my_uid {
            return Err(
                en("Private staging directory is not owned by the current user.").to_owned(),
            );
        }
        if (meta.mode() & 0o777) != 0o700 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
                .map_err(|_| en("Could not restrict staging directory permissions.").to_owned())?;
            let recheck = fs::symlink_metadata(dir)
                .map_err(|_| en("Could not re-verify staging directory permissions.").to_owned())?;
            if recheck.file_type().is_symlink()
                || !recheck.is_dir()
                || recheck.uid() != my_uid
                || (recheck.mode() & 0o777) != 0o700
            {
                return Err(
                    en("Private staging directory failed security verification.").to_owned(),
                );
            }
        }
        Ok(dir.to_path_buf())
    }
    // Non-Unix (Windows/other platform) directory creation and non-symlink check.
    #[cfg(not(unix))]
    {
        match fs::create_dir(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(en("Could not create private staging directory.").to_owned()),
        }
        let meta = fs::symlink_metadata(dir)
            .map_err(|_| en("Could not verify private staging directory.").to_owned())?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(en("Private staging path is not a regular directory.").to_owned());
        }
        Ok(dir.to_path_buf())
    }
}

/// Checks available free disk space on the filesystem backing `dir` (M3).
pub fn available_disk_space(dir: &Path) -> Option<u64> {
    // POSIX/Unix statvfs free-space check.
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c_path = CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs =
            // SAFETY: `libc::statvfs` is a plain C POD struct initialized by `statvfs`.
            unsafe { std::mem::zeroed() };
        // SAFETY: `c_path` is NUL-terminated and `stat` is a valid writable `statvfs` struct.
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if rc != 0 {
            return None;
        }
        // `statvfs` field widths/signedness vary across Unix targets (`u32`/`u64` on Darwin/Linux).
        #[allow(clippy::unnecessary_cast)]
        let block_size = (stat.f_frsize as u64).max(stat.f_bsize as u64);
        #[allow(clippy::unnecessary_cast)]
        (stat.f_bavail as u64).checked_mul(block_size)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        use windows::core::PCWSTR;
        let wide: Vec<u16> = dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free_bytes = 0u64;
        // SAFETY: `wide` is NUL-terminated UTF-16 and `free_bytes` is a valid writable out-pointer.
        let ok = unsafe {
            GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_bytes), None, None)
        };
        ok.is_ok().then_some(free_bytes)
    }
    // Non-Unix/non-Windows platform fallback where free-space probing is unavailable.
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// Creates a fresh empty private staging file exclusively owned for one download transfer,
/// enforcing owned `0700` staging directory checks, `O_NOFOLLOW`, `0600` file mode, and
/// aggregate staging + filesystem free-space bounds (B4 + M3).
pub fn create_private_staging_file(
    transfer_id: u64,
    expected_bytes: u64,
) -> Result<(PathBuf, FsFile, StagingReservation), String> {
    let dir = prepare_private_staging_dir(&staging_root_candidate())?;
    let reservation = StagingReservation::acquire(expected_bytes)?;
    if let Some(avail) = available_disk_space(&dir)
        && avail < expected_bytes.saturating_add(MIN_FREE_SPACE_HEADROOM_BYTES)
    {
        return Err(en("There isn’t enough free space for this download.").to_owned());
    }
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("work-{pid}-{transfer_id}-{seq}.part"));
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create_new(true);
        // POSIX/Unix owner-only 0600 mode and O_NOFOLLOW when allocating private staging files.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        match opts.open(&path) {
            Ok(file) => {
                let meta = file
                    .metadata()
                    .map_err(|_| en("Could not verify newly created staging file.").to_owned())?;
                if !meta.is_file() {
                    let _ = fs::remove_file(&path);
                    return Err(en("Private staging target is not a regular file.").to_owned());
                }
                // POSIX/Unix ownership & single-link verification on the open handle.
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    // SAFETY: `libc::geteuid` is an always-safe POSIX query.
                    let my_uid = unsafe { libc::geteuid() };
                    if meta.uid() != my_uid || meta.nlink() != 1 || (meta.mode() & 0o777) != 0o600 {
                        drop(file);
                        let _ = fs::remove_file(&path);
                        return Err(
                            en("Private staging file failed ownership verification.").to_owned()
                        );
                    }
                }
                return Ok((path, file, reservation));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                return Err(en("Could not allocate private download staging file.").to_owned());
            }
        }
    }
    Err(en("Could not allocate unique private download staging file.").to_owned())
}

/// Safely removes an uncommitted private staging path WITHOUT reopening by pathname to truncate (B4).
/// If a symlink now occupies `path`, it is refused rather than followed or truncated.
pub fn remove_staging_file(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && !meta.file_type().is_symlink()
        && meta.is_file()
    {
        let _ = fs::remove_file(path);
    }
}

/// Truncates an ALREADY-OPEN verified staging handle to zero bytes and unlinks its staging path (B4).
pub fn cleanup_verified_staging_handle(handle: Option<FsFile>, staging_path: Option<&Path>) {
    if let Some(file) = handle {
        let _ = file.set_len(0);
        drop(file);
    }
    if let Some(path) = staging_path {
        remove_staging_file(path);
    }
}

/// Publishes a committed, SHA-256-verified download directly from its ALREADY-OPEN verified
/// `handle` into `dest_dir` (or the user's Downloads directory) WITHOUT dropping and reopening by
/// pathname and WITHOUT overwriting existing files (B4 + M3).
///
/// Same-filesystem publish verifies `(dev, ino)` equality against the held handle and atomically
/// hard-links (`AlreadyExists` retries next suffix) before unlinking the staging path.
/// Cross-filesystem publish streams directly from the held `handle` into a private `create_new(true)`
/// temp file inside `target_dir`, re-verifies exact byte count & SHA-256, calls `sync_all()`, and
/// publishes atomically without clobbering any existing file.
#[cfg_attr(not(test), allow(dead_code))]
pub fn publish_verified_download(
    handle: FsFile,
    staging_path: Option<&Path>,
    expected_sha256: [u8; 32],
    expected_size: u64,
    display_name: &str,
    dest_dir: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    publish_verified_download_with_cancel(
        handle,
        staging_path,
        expected_sha256,
        expected_size,
        display_name,
        dest_dir,
        || cancel.load(Ordering::SeqCst),
        false,
        |_| {},
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn publish_verified_download_inner(
    handle: FsFile,
    staging_path: Option<&Path>,
    expected_sha256: [u8; 32],
    expected_size: u64,
    display_name: &str,
    dest_dir: Option<&Path>,
    cancel: &AtomicBool,
    force_cross_fs: bool,
    on_chunk: impl FnMut(u64),
) -> Result<PathBuf, String> {
    publish_verified_download_with_cancel(
        handle,
        staging_path,
        expected_sha256,
        expected_size,
        display_name,
        dest_dir,
        || cancel.load(Ordering::SeqCst),
        force_cross_fs,
        on_chunk,
    )
}

pub(crate) fn fallback_downloads_dir() -> PathBuf {
    // Linux and macOS (unix): scope temp downloads fallback per effective UID.
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        std::env::temp_dir().join(format!("nightjar-work-downloads-{uid}"))
    }
    // Non-Unix targets (Windows): keep the non-UID temp downloads directory name.
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("nightjar-work-downloads")
    }
}

#[cfg(windows)]
fn is_windows_file_exists_hresult(code: i32) -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
    code == ERROR_ALREADY_EXISTS.to_hresult().0 || code == ERROR_FILE_EXISTS.to_hresult().0
}

// Linux and macOS (unix): unlink temp file relative to the anchored destination directory FD.
#[cfg(unix)]
fn remove_temp_in_dest_unix(dest_dir_file: &FsFile, temp_name: &str) {
    use std::ffi::CString;
    use std::os::unix::io::AsRawFd;
    if let Ok(temp_cstr) = CString::new(temp_name.as_bytes()) {
        // SAFETY: `dest_dir_file` holds an open directory FD and `temp_cstr` is NUL-terminated.
        unsafe {
            libc::unlinkat(dest_dir_file.as_raw_fd(), temp_cstr.as_ptr(), 0);
        }
    }
}

fn remove_temp_in_dest(
    // Linux and macOS (unix): anchored destination directory FD for dirfd-relative unlink.
    #[cfg(unix)] dest_dir_file: &FsFile,
    // Linux and macOS (unix): temp basename inside `dest_dir_file`.
    #[cfg(unix)] temp_name: &str,
    temp_path: &Path,
) {
    // Linux and macOS (unix): remove via `unlinkat` on the held directory FD.
    #[cfg(unix)]
    {
        let _ = temp_path;
        remove_temp_in_dest_unix(dest_dir_file, temp_name);
    }
    // Non-Unix targets (Windows): remove staging temp file by path.
    #[cfg(not(unix))]
    {
        remove_staging_file(temp_path);
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_verified_download_with_cancel(
    mut handle: FsFile,
    staging_path: Option<&Path>,
    expected_sha256: [u8; 32],
    expected_size: u64,
    display_name: &str,
    dest_dir: Option<&Path>,
    is_cancelled: impl Fn() -> bool,
    force_cross_fs: bool,
    mut on_chunk: impl FnMut(u64),
) -> Result<PathBuf, String> {
    if is_cancelled() {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Download publication cancelled.").to_owned());
    }
    let safe_name =
        safe_file_basename(display_name).unwrap_or_else(|| "workstation-download.bin".to_owned());
    let used_fallback_dir = dest_dir.is_none()
        && directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(PathBuf::from))
            .is_none();
    let target_dir = dest_dir
        .map(PathBuf::from)
        .or_else(|| directories::UserDirs::new().and_then(|u| u.download_dir().map(PathBuf::from)))
        .unwrap_or_else(fallback_downloads_dir);
    if fs::create_dir_all(&target_dir).is_err() {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Could not prepare the local downloads directory.").to_owned());
    }
    let Ok(dir_meta) = fs::symlink_metadata(&target_dir) else {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Could not inspect the local downloads directory.").to_owned());
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Local downloads destination is not a regular directory.").to_owned());
    }
    // Linux and macOS (unix): verify UID ownership on the shared temp fallback downloads dir.
    #[cfg(unix)]
    if used_fallback_dir {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: `geteuid` takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        if dir_meta.uid() != uid {
            cleanup_verified_staging_handle(Some(handle), staging_path);
            // Reuse an existing translated message (strings catalog lives outside this pass's scope).
            return Err(en("Local downloads destination is not a regular directory.").to_owned());
        }
    }
    // Non-Unix targets (Windows): silence unused binding for Unix ownership check flag.
    #[cfg(not(unix))]
    let _ = used_fallback_dir;

    let handle_meta = match handle.metadata() {
        Ok(m) if m.is_file() && m.len() == expected_size => m,
        _ => {
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Verified download handle failed metadata check.").to_owned());
        }
    };
    if handle.sync_all().is_err() {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Could not sync verified download before publishing.").to_owned());
    }

    let (stem, ext) = split_filename(&safe_name);
    let candidate_name_for = |attempt: u32| -> String {
        if attempt == 0 {
            safe_name.clone()
        } else if ext.is_empty() {
            format!("{stem} ({attempt})")
        } else {
            format!("{stem} ({attempt}).{ext}")
        }
    };

    // POSIX/Unix: anchor destination directory with an open O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC
    // descriptor so the destination directory cannot be symlink-swapped during publication (B4).
    #[cfg(unix)]
    let dest_dir_file = {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::io::FromRawFd;
        let Ok(c_dir) = CString::new(target_dir.as_os_str().as_bytes()) else {
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Local downloads destination is not a regular directory.").to_owned());
        };
        // SAFETY: `c_dir` is NUL-terminated; flags prevent following symlinks and enforce a directory.
        let raw_fd = unsafe {
            libc::open(
                c_dir.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw_fd < 0 {
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Local downloads destination is not a regular directory.").to_owned());
        }
        // SAFETY: `raw_fd` is a freshly opened valid descriptor owned exclusively here.
        unsafe { FsFile::from_raw_fd(raw_fd) }
    };

    // Path 1 (POSIX/Unix): atomic non-clobbering hard-link directly from the held FD/inode (B4).
    // Only attempted when `handle` and `target_dir` live on the same device (avoiding wasted work
    // before falling back to Path 2), and ALWAYS re-verifies exact byte count & SHA-256 directly
    // from the held `handle` before exposing any hard-link inside `target_dir`.
    // On Linux, links `/proc/self/fd/<fd>` via `linkat(..., AT_SYMLINK_FOLLOW)` so pathname TOCTOU
    // on `staging_path` is eliminated; on fallback Unix or restricted `/proc`, re-verifies
    // `(dev, ino)` of the newly created destination link directly against `handle_meta` via
    // `fstatat(dest_dir_fd, cand, AT_SYMLINK_NOFOLLOW)` and unlinks immediately on any mismatch.
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        use std::os::unix::io::AsRawFd;

        if !force_cross_fs
            && dest_dir_file
                .metadata()
                .is_ok_and(|dm| dm.dev() == handle_meta.dev())
        {
            if handle.seek(SeekFrom::Start(0)).is_err() {
                cleanup_verified_staging_handle(Some(handle), staging_path);
                return Err(en("Could not rewind verified download handle.").to_owned());
            }
            let mut hasher = StreamingSha256::new();
            let mut buf = vec![0u8; 64 * 1024];
            let mut verified = 0u64;
            loop {
                if is_cancelled() {
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Err(en("Download publication cancelled.").to_owned());
                }
                let Ok(n) = handle.read(&mut buf) else {
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Err(en("Failed reading verified download handle.").to_owned());
                };
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                verified = verified.saturating_add(n as u64);
                if verified > expected_size {
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Err(en("Verified download exceeded expected byte count.").to_owned());
                }
            }
            if verified != expected_size || hasher.finalize() != expected_sha256 {
                cleanup_verified_staging_handle(Some(handle), staging_path);
                return Err(
                    en("Verified download integrity check failed before publishing.").to_owned(),
                );
            }

            let dest_fd = dest_dir_file.as_raw_fd();
            let handle_dev = handle_meta.dev();
            let handle_ino = handle_meta.ino();

            // Linux FD-direct `linkat` through `/proc/self/fd/<fd>`.
            #[cfg(target_os = "linux")]
            {
                let proc_fd_path = format!("/proc/self/fd/{}", handle.as_raw_fd());
                if let Ok(proc_cstr) = CString::new(proc_fd_path.as_bytes()) {
                    for attempt in 0..10_000u32 {
                        if is_cancelled() {
                            cleanup_verified_staging_handle(Some(handle), staging_path);
                            return Err(en("Download publication cancelled.").to_owned());
                        }
                        let cand_name = candidate_name_for(attempt);
                        let Ok(cand_cstr) = CString::new(cand_name.as_bytes()) else {
                            break;
                        };
                        // SAFETY: valid open `dest_fd`, NUL-terminated `/proc/self/fd/<fd>` and `cand_cstr`;
                        // `AT_SYMLINK_FOLLOW` resolves the magic `/proc/self/fd` link to the held inode.
                        let rc = unsafe {
                            libc::linkat(
                                libc::AT_FDCWD,
                                proc_cstr.as_ptr(),
                                dest_fd,
                                cand_cstr.as_ptr(),
                                libc::AT_SYMLINK_FOLLOW,
                            )
                        };
                        if rc == 0 {
                            let _ = handle.set_permissions(fs::Permissions::from_mode(0o644));
                            if let Some(sp) = staging_path
                                && let Ok(sp_meta) = fs::symlink_metadata(sp)
                                && !sp_meta.file_type().is_symlink()
                                && sp_meta.dev() == handle_dev
                                && sp_meta.ino() == handle_ino
                            {
                                let _ = fs::remove_file(sp);
                            }
                            let _ = dest_dir_file.sync_all();
                            drop(handle);
                            return Ok(target_dir.join(cand_name));
                        }
                        let err = io::Error::last_os_error();
                        if err.raw_os_error() == Some(libc::EEXIST) {
                            continue;
                        }
                        break;
                    }
                }
            }

            // Fallback Unix pathname `linkat` (no symlink follow on `sp`) + immediate post-link
            // `fstatat(dest_fd, cand, AT_SYMLINK_NOFOLLOW)` inode verification against held `handle`.
            if let Some(sp) = staging_path
                && let Ok(sp_cstr) = CString::new(sp.as_os_str().as_bytes())
            {
                for attempt in 0..10_000u32 {
                    if is_cancelled() {
                        cleanup_verified_staging_handle(Some(handle), staging_path);
                        return Err(en("Download publication cancelled.").to_owned());
                    }
                    let cand_name = candidate_name_for(attempt);
                    let Ok(cand_cstr) = CString::new(cand_name.as_bytes()) else {
                        break;
                    };
                    // SAFETY: `sp_cstr` and `cand_cstr` are NUL-terminated; flags=0 forbids symlink follow.
                    let rc = unsafe {
                        libc::linkat(
                            libc::AT_FDCWD,
                            sp_cstr.as_ptr(),
                            dest_fd,
                            cand_cstr.as_ptr(),
                            0,
                        )
                    };
                    if rc == 0 {
                        // Verify the newly linked entry's exact `(dev, ino)` matches the held `handle`!
                        let mut st: libc::stat =
                        // SAFETY: POD C struct zero-initialized before `fstatat`.
                        unsafe { std::mem::zeroed() };
                        // SAFETY: `dest_fd` is valid and `cand_cstr` is NUL-terminated.
                        let stat_rc = unsafe {
                            libc::fstatat(
                                dest_fd,
                                cand_cstr.as_ptr(),
                                &mut st,
                                libc::AT_SYMLINK_NOFOLLOW,
                            )
                        };
                        // B4: Use portable `as u64` casts (matching `std::os::unix::fs::MetadataExt`)
                        // because Darwin/macOS defines `dev_t` as signed `i32`.
                        #[allow(clippy::unnecessary_cast)]
                        let matches_handle = stat_rc == 0
                            && (st.st_mode & libc::S_IFMT) == libc::S_IFREG
                            && (st.st_dev as u64) == handle_dev
                            && (st.st_ino as u64) == handle_ino;
                        if matches_handle {
                            let _ = handle.set_permissions(fs::Permissions::from_mode(0o644));
                            if let Ok(sp_meta) = fs::symlink_metadata(sp)
                                && !sp_meta.file_type().is_symlink()
                                && sp_meta.dev() == handle_dev
                                && sp_meta.ino() == handle_ino
                            {
                                let _ = fs::remove_file(sp);
                            }
                            let _ = dest_dir_file.sync_all();
                            drop(handle);
                            return Ok(target_dir.join(cand_name));
                        }
                        // Mismatch (staging path was swapped): remove link immediately and fall through
                        // to Path 2, which streams exclusively from the verified open `handle`.
                        // SAFETY: `dest_fd` is valid and `cand_cstr` is NUL-terminated.
                        unsafe {
                            libc::unlinkat(dest_fd, cand_cstr.as_ptr(), 0);
                        }
                        break;
                    }
                    let err = io::Error::last_os_error();
                    if err.raw_os_error() == Some(libc::EEXIST) {
                        continue;
                    }
                    break; // EXDEV / EPERM / EOPNOTSUPP -> Path 2
                }
            }
        }
    }
    // Non-Unix (Windows/other platform) uses Path 2 directly without POSIX inode checks.
    #[cfg(not(unix))]
    let _ = (handle_meta, force_cross_fs);

    // Path 2: Cross-filesystem (or Windows / non-hard-link FS) handle-preserving atomic publish (B4).
    // Streams directly from the ALREADY-OPEN verified `handle` into a hidden `create_new(true)` +
    // `O_NOFOLLOW` temporary file inside `target_dir`, checks `cancel` on every chunk, verifies
    // exact byte count & SHA-256, calls `sync_all()`, and publishes atomically without EVER
    // clobbering an existing file and without EVER exposing a partial file at the visible final path.
    if let Some(avail) = available_disk_space(&target_dir)
        && avail < expected_size.saturating_add(MIN_FREE_SPACE_HEADROOM_BYTES)
    {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(
            en("Insufficient free disk space in the destination downloads directory.").to_owned(),
        );
    }

    let pid = std::process::id();
    let mut temp_in_dest: Option<(String, PathBuf, FsFile)> = None;
    for _ in 0..32 {
        let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_name = format!(".nightjar-work-pub-{pid}-{seq}.part");
        let temp_path = target_dir.join(&temp_name);
        // POSIX/Unix: create hidden temp file anchored directly to `dest_dir_file` with O_EXCL | O_NOFOLLOW.
        #[cfg(unix)]
        let opened = {
            use std::ffi::CString;
            use std::os::unix::io::{AsRawFd, FromRawFd};
            let Ok(c_temp) = CString::new(temp_name.as_bytes()) else {
                continue;
            };
            // SAFETY: valid `dest_dir_file` descriptor and NUL-terminated `c_temp`; mode `0o600`.
            let fd = unsafe {
                libc::openat(
                    dest_dir_file.as_raw_fd(),
                    c_temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if fd >= 0 {
                // SAFETY: freshly created valid FD owned exclusively here.
                Ok(unsafe { FsFile::from_raw_fd(fd) })
            } else {
                Err(io::Error::last_os_error())
            }
        };
        // Non-Unix (Windows/other platform) exclusive temporary file creation inside destination.
        #[cfg(not(unix))]
        let opened = {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            opts.open(&temp_path)
        };
        match opened {
            Ok(f) => {
                temp_in_dest = Some((temp_name, temp_path, f));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => {
                cleanup_verified_staging_handle(Some(handle), staging_path);
                return Err(
                    en("Could not create private temporary file in destination.").to_owned(),
                );
            }
        }
    }
    let Some((temp_name, temp_path, mut temp_file)) = temp_in_dest else {
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Could not allocate unique temporary file in destination.").to_owned());
    };

    if handle.seek(SeekFrom::Start(0)).is_err() {
        let _ = temp_file.set_len(0);
        drop(temp_file);
        remove_temp_in_dest(
            // Linux and macOS (unix): unlink relative to the held destination directory FD.
            #[cfg(unix)]
            &dest_dir_file,
            // Linux and macOS (unix): temp basename inside `dest_dir_file`.
            #[cfg(unix)]
            &temp_name,
            &temp_path,
        );
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(en("Could not rewind verified download handle.").to_owned());
    }

    let mut hasher = StreamingSha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut copied = 0u64;
    let copy_res: Result<(), String> = (|| {
        loop {
            if is_cancelled() {
                return Err(en("Download publication cancelled.").to_owned());
            }
            let n = handle
                .read(&mut buf)
                .map_err(|_| en("Failed reading verified download handle.").to_owned())?;
            if n == 0 {
                break;
            }
            temp_file
                .write_all(&buf[..n])
                .map_err(|_| en("Failed writing verified download to destination.").to_owned())?;
            hasher.update(&buf[..n]);
            copied = copied.saturating_add(n as u64);
            on_chunk(copied);
            if copied > expected_size {
                return Err(en("Download size changed during publication.").to_owned());
            }
        }
        if is_cancelled() {
            return Err(en("Download publication cancelled.").to_owned());
        }
        if copied != expected_size || hasher.finalize() != expected_sha256 {
            return Err(
                en("Download integrity re-verification failed during publication.").to_owned(),
            );
        }
        temp_file
            .sync_all()
            .map_err(|_| en("Could not sync published download to disk.").to_owned())?;
        Ok(())
    })();
    volatile_zero_bytes(&mut buf);

    if let Err(err) = copy_res {
        let _ = temp_file.set_len(0);
        drop(temp_file);
        remove_temp_in_dest(
            // Linux and macOS (unix): unlink relative to the held destination directory FD.
            #[cfg(unix)]
            &dest_dir_file,
            // Linux and macOS (unix): temp basename inside `dest_dir_file`.
            #[cfg(unix)]
            &temp_name,
            &temp_path,
        );
        cleanup_verified_staging_handle(Some(handle), staging_path);
        return Err(err);
    }

    // POSIX/Unix: atomically publish the hidden verified `temp_name` inside `dest_dir_file`
    // without EVER clobbering an existing file and without EVER writing partial bytes to any
    // visible final filename (B4).
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::io::AsRawFd;

        if is_cancelled() {
            let _ = temp_file.set_len(0);
            drop(temp_file);
            remove_temp_in_dest(&dest_dir_file, &temp_name, &temp_path);
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Download publication cancelled.").to_owned());
        }
        let _ = temp_file.set_permissions(fs::Permissions::from_mode(0o644));
        drop(temp_file);

        let dest_fd = dest_dir_file.as_raw_fd();
        let Ok(temp_cstr) = CString::new(temp_name.as_bytes()) else {
            remove_temp_in_dest(&dest_dir_file, &temp_name, &temp_path);
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Could not publish verified download to destination.").to_owned());
        };

        for attempt in 0..10_000u32 {
            if is_cancelled() {
                // SAFETY: `dest_fd` is valid and `temp_cstr` is NUL-terminated.
                unsafe {
                    libc::unlinkat(dest_fd, temp_cstr.as_ptr(), 0);
                }
                cleanup_verified_staging_handle(Some(handle), staging_path);
                return Err(en("Download publication cancelled.").to_owned());
            }
            let cand_name = candidate_name_for(attempt);
            let Ok(cand_cstr) = CString::new(cand_name.as_bytes()) else {
                break;
            };
            match atomic_publish_noreplace_unix(dest_fd, &temp_cstr, &cand_cstr) {
                Ok(()) => {
                    let _ = dest_dir_file.sync_all();
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Ok(target_dir.join(cand_name));
                }
                Err(err) if err.raw_os_error() == Some(libc::EEXIST) => continue,
                Err(_) => break,
            }
        }
        // SAFETY: `dest_fd` is valid and `temp_cstr` is NUL-terminated; remove hidden temp file cleanly.
        unsafe {
            libc::unlinkat(dest_fd, temp_cstr.as_ptr(), 0);
        }
        cleanup_verified_staging_handle(Some(handle), staging_path);
        Err(en("Could not pick an available filename in the downloads directory.").to_owned())
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MoveFileExW};
        use windows::core::PCWSTR;
        let _ = temp_name;
        if is_cancelled() {
            let _ = temp_file.set_len(0);
            drop(temp_file);
            remove_staging_file(&temp_path);
            cleanup_verified_staging_handle(Some(handle), staging_path);
            return Err(en("Download publication cancelled.").to_owned());
        }
        drop(temp_file);
        let src_wide: Vec<u16> = temp_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        for attempt in 0..10_000u32 {
            if is_cancelled() {
                remove_staging_file(&temp_path);
                cleanup_verified_staging_handle(Some(handle), staging_path);
                return Err(en("Download publication cancelled.").to_owned());
            }
            let target = target_dir.join(candidate_name_for(attempt));
            let dst_wide: Vec<u16> = target
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: `src_wide` and `dst_wide` are NUL-terminated UTF-16 paths; flags=0 forbids overwrite.
            let moved = unsafe {
                MoveFileExW(
                    PCWSTR(src_wide.as_ptr()),
                    PCWSTR(dst_wide.as_ptr()),
                    MOVE_FILE_FLAGS(0),
                )
            };
            match moved {
                Ok(()) => {
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Ok(target);
                }
                Err(err) if is_windows_file_exists_hresult(err.code().0) => continue,
                Err(err) => {
                    remove_staging_file(&temp_path);
                    cleanup_verified_staging_handle(Some(handle), staging_path);
                    return Err(format!("Could not publish verified download: {err}"));
                }
            }
        }
        remove_staging_file(&temp_path);
        cleanup_verified_staging_handle(Some(handle), staging_path);
        Err(en("Could not pick an available filename in the downloads directory.").to_owned())
    }

    // Non-Unix/non-Windows platform fallback where atomic non-clobber publish is unavailable.
    #[cfg(not(any(unix, windows)))]
    {
        let _ = temp_name;
        drop(temp_file);
        remove_staging_file(&temp_path);
        cleanup_verified_staging_handle(Some(handle), staging_path);
        Err(en("Download publishing is unsupported on this platform.").to_owned())
    }
}

/// Atomically publishes a verified hidden temp file `temp_name` to `cand_name` inside
/// `dest_fd` without ever clobbering an existing file and without exposing a partial file (B4).
// POSIX/Unix atomic non-clobbering rename (`renameat2` / `renameatx_np` / `linkat`+`unlinkat`).
#[cfg(unix)]
fn atomic_publish_noreplace_unix(
    dest_fd: libc::c_int,
    temp_name: &std::ffi::CStr,
    cand_name: &std::ffi::CStr,
) -> io::Result<()> {
    // 1. Linux: atomic non-clobbering `renameat2(..., RENAME_NOREPLACE)` works across ext4,
    //    btrfs, xfs, tmpfs, FAT/vfat, exFAT, NTFS3, and FUSE without requiring hard links.
    #[cfg(target_os = "linux")]
    {
        const RENAME_NOREPLACE_FLAG: libc::c_uint = 1;
        // SAFETY: valid directory FD and NUL-terminated filenames; `SYS_renameat2` with
        // `RENAME_NOREPLACE` atomically moves without clobbering (`EEXIST` if target exists).
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                dest_fd,
                temp_name.as_ptr(),
                dest_fd,
                cand_name.as_ptr(),
                RENAME_NOREPLACE_FLAG,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            return Err(err);
        }
        if !matches!(
            err.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
        ) {
            return Err(err);
        }
    }

    // 2. macOS: atomic non-clobbering `renameatx_np(..., RENAME_EXCL)` works on APFS/HFS+/FAT/exFAT.
    #[cfg(target_os = "macos")]
    {
        const RENAME_EXCL_FLAG: libc::c_uint = 0x0000_0004;
        // SAFETY: valid directory FD and NUL-terminated filenames; `RENAME_EXCL` forbids overwrite.
        let rc = unsafe {
            libc::renameatx_np(
                dest_fd,
                temp_name.as_ptr(),
                dest_fd,
                cand_name.as_ptr(),
                RENAME_EXCL_FLAG,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            return Err(err);
        }
        if !matches!(
            err.raw_os_error(),
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
        ) {
            return Err(err);
        }
    }

    // 3. Portable POSIX atomic non-clobbering fallback: `linkat` + `unlinkat`.
    // SAFETY: valid directory FD and NUL-terminated filenames; flags=0 forbids symlink follow.
    let rc = unsafe { libc::linkat(dest_fd, temp_name.as_ptr(), dest_fd, cand_name.as_ptr(), 0) };
    if rc == 0 {
        // SAFETY: valid directory FD and NUL-terminated hidden temp filename.
        unsafe {
            libc::unlinkat(dest_fd, temp_name.as_ptr(), 0);
        }
        return Ok(());
    }
    Err(io::Error::last_os_error())
}

fn split_filename(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

// ---------------------------------------------------------------------------
// Active & resumable file transfer state machine
// ---------------------------------------------------------------------------

/// How a managed workstation transfer was initiated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferOrigin {
    DirectDownload,
    DirectUpload,
    ClipboardDownload,
    ClipboardUpload,
}

/// Pending TLS `RWBN` file negotiation awaiting the host's authenticated reply.
pub enum PendingFileNegotiation {
    /// `RWBN` kind `11` (`begin_direct_file`).
    Direct {
        transfer_id: u64,
        pending: PendingDirectFile,
        cancelled: bool,
    },
    /// `RWBN` kind `8` (`begin_resume_file`).
    Resume {
        transfer_id: u64,
        pending: PendingDirectFile,
        previous_stream: Option<[u8; 16]>,
        cancelled: bool,
    },
    /// `RWBN` kind `7` (`work_files::Pending::negotiate` for clipboard offers).
    Clipboard {
        transfer_id: u64,
        offer_id: Option<u64>,
        negotiation: Negotiation,
        cancelled: bool,
    },
}

impl PendingFileNegotiation {
    pub fn transfer_id(&self) -> u64 {
        match self {
            Self::Direct { transfer_id, .. }
            | Self::Resume { transfer_id, .. }
            | Self::Clipboard { transfer_id, .. } => *transfer_id,
        }
    }

    pub fn clipboard_offer_id(&self) -> Option<u64> {
        match self {
            Self::Clipboard { offer_id, .. } => *offer_id,
            Self::Direct { .. } | Self::Resume { .. } => None,
        }
    }

    pub fn previous_stream(&self) -> Option<[u8; 16]> {
        match self {
            Self::Resume {
                previous_stream, ..
            } => *previous_stream,
            Self::Direct { .. } | Self::Clipboard { .. } => None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Direct { cancelled, .. }
            | Self::Resume { cancelled, .. }
            | Self::Clipboard { cancelled, .. } => *cancelled,
        }
    }

    pub fn mark_cancelled(&mut self) {
        match self {
            Self::Direct { cancelled, .. }
            | Self::Resume { cancelled, .. }
            | Self::Clipboard { cancelled, .. } => *cancelled = true,
        }
    }
}

/// One live, paused/resumable, or completed workstation file transfer.
/// Redacts all local paths and filenames in `Debug`.
pub struct ManagedFileTransfer {
    pub transfer_id: u64,
    pub display_name: String,
    pub origin: TransferOrigin,
    pub wire_file: WireFile,
    pub transfer: Option<Transfer>,
    /// Last host-authenticated stream id for this transfer (including while paused).
    pub stream_id: Option<[u8; 16]>,
    pub staging_path: Option<PathBuf>,
    pub staging_reservation: Option<StagingReservation>,
    pub download_dest_dir: Option<PathBuf>,
    pub status: TransferStatus,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub awaiting_ack: bool,
    pub awaiting_commit: bool,
    pub publishing_in_background: bool,
    pub pending_download_ack: Option<Vec<u8>>,
    pub user_paused: bool,
    pub requires_fresh_consent: bool,
    pub integrity_verified: bool,
    pub detail: Option<String>,
}

impl fmt::Debug for ManagedFileTransfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedFileTransfer")
            .field("transfer_id", &self.transfer_id)
            .field("origin", &self.origin)
            .field("status", &self.status)
            .field("bytes_done", &self.bytes_done)
            .field("bytes_total", &self.bytes_total)
            .field("integrity_verified", &self.integrity_verified)
            .finish_non_exhaustive()
    }
}

impl Drop for ManagedFileTransfer {
    fn drop(&mut self) {
        self.transfer = None;
        if let Some(path) = self.staging_path.take()
            && !self.integrity_verified
            && !self.publishing_in_background
        {
            remove_staging_file(&path);
        }
        self.staging_reservation = None;
    }
}

impl ManagedFileTransfer {
    pub fn direction(&self) -> TransferDirection {
        match self.wire_file.direction {
            Direction::Upload => TransferDirection::Upload,
            Direction::Download => TransferDirection::Download,
        }
    }

    pub fn to_ui_model(&self) -> WorkFileTransfer {
        WorkFileTransfer {
            transfer_id: self.transfer_id,
            name: self.display_name.clone(),
            direction: self.direction(),
            origin: match self.origin {
                TransferOrigin::ClipboardDownload | TransferOrigin::ClipboardUpload => {
                    UiTransferOrigin::Clipboard
                }
                TransferOrigin::DirectDownload | TransferOrigin::DirectUpload => {
                    UiTransferOrigin::Direct
                }
            },
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total,
            status: self.status,
            integrity_verified: self.integrity_verified,
            requires_fresh_consent: self.requires_fresh_consent,
            detail: self.detail.clone(),
        }
    }

    /// Transitions an active transfer into resumable paused state across disconnect /
    /// connection loss while retaining its `Transfer` handle & staging file.
    pub fn mark_disconnected_resumable(&mut self) {
        if self.transfer.is_some()
            && matches!(
                self.status,
                TransferStatus::InProgress
                    | TransferStatus::PausedResumable
                    | TransferStatus::VerifyingIntegrity
            )
        {
            self.status = TransferStatus::PausedResumable;
            self.awaiting_ack = false;
            self.awaiting_commit = false;
            self.pending_download_ack = None;
            self.user_paused = false;
            self.requires_fresh_consent = true;
            self.detail = Some(en("Connection lost; confirm resume after reattaching.").to_owned());
        }
    }

    /// Removes an uncommitted private staging file after its owning handle has
    /// been dropped, then releases its staging budget reservation.
    pub fn discard_uncommitted_staging(&mut self) {
        if let Some(path) = self.staging_path.take() {
            remove_staging_file(&path);
        }
        self.staging_reservation = None;
    }

    /// Fails a resume attempt truthfully, dropping any consumed `Transfer`
    /// handle, releasing its staging-file reservation immediately, and removing
    /// the uncommitted private staging file so no orphan or retry loop remains.
    pub fn fail_resume(&mut self, detail: String) {
        self.transfer = None;
        self.stream_id = None;
        self.awaiting_ack = false;
        self.awaiting_commit = false;
        self.publishing_in_background = false;
        self.pending_download_ack = None;
        self.user_paused = false;
        self.requires_fresh_consent = false;
        self.status = TransferStatus::FailedIntegrity;
        self.detail = Some(detail);
        self.discard_uncommitted_staging();
    }

    /// Marks a pending negotiation cancelled while retaining its staging path
    /// until the outstanding negotiation drops its open staging handle.
    pub fn mark_pending_cancelled(&mut self) {
        self.transfer = None;
        self.stream_id = None;
        self.awaiting_ack = false;
        self.awaiting_commit = false;
        self.publishing_in_background = false;
        self.pending_download_ack = None;
        self.user_paused = false;
        self.requires_fresh_consent = false;
        self.status = TransferStatus::Cancelled;
        self.detail = Some(en("Transfer cancelled.").to_owned());
    }

    /// Cancels this transfer and removes any uncommitted private staging file immediately.
    pub fn cancel(&mut self) {
        self.transfer = None;
        self.stream_id = None;
        self.awaiting_ack = false;
        self.awaiting_commit = false;
        self.publishing_in_background = false;
        self.pending_download_ack = None;
        self.user_paused = false;
        self.requires_fresh_consent = false;
        self.status = TransferStatus::Cancelled;
        self.detail = Some(en("Transfer cancelled.").to_owned());
        self.discard_uncommitted_staging();
    }
}

// ---------------------------------------------------------------------------
// Bounded, cancellation-aware `/api/native/v1/workstation/files` + publish worker pool (B2 + M3)
// ---------------------------------------------------------------------------

/// Typed result emitted by [`WorkFilesWorker`] back to the main launcher thread,
/// strictly bound to the originating [`AttachmentIdentity`] and `operation_id` (B2 + H7).
pub enum WorkFilesWorkerEvent {
    SharesListed {
        identity: AttachmentIdentity,
        operation_id: u64,
        result: Result<FilesReply, String>,
    },
    DirectoryListed {
        identity: AttachmentIdentity,
        operation_id: u64,
        share_id: u64,
        parent_entry: Option<u64>,
        cursor: Option<String>,
        expected_policy_revision: Option<u64>,
        result: Result<FilesReply, String>,
    },
    StatForDownload {
        identity: AttachmentIdentity,
        operation_id: u64,
        share_id: u64,
        entry_id: u64,
        display_name: String,
        result: Result<FilesReply, String>,
    },
    UploadPrepared {
        identity: AttachmentIdentity,
        operation_id: u64,
        share_id: u64,
        parent_entry: Option<u64>,
        display_name: String,
        local_file: Option<FsFile>,
        size: u64,
        sha256: [u8; 32],
        result: Result<FilesReply, String>,
    },
    FilesPicked {
        identity: AttachmentIdentity,
        operation_id: u64,
        target: ApprovedUploadTarget,
        paths: Vec<PathBuf>,
    },
    ClipboardFilesPicked {
        identity: AttachmentIdentity,
        operation_id: u64,
        paths: Vec<PathBuf>,
    },
    ClipboardUploadPrepared {
        identity: AttachmentIdentity,
        operation_id: u64,
        display_name: String,
        local_file: Option<FsFile>,
        size: u64,
        sha256: [u8; 32],
        result: Result<(), String>,
    },
    DownloadPublished {
        identity: AttachmentIdentity,
        operation_id: u64,
        transfer_id: u64,
        result: Result<PathBuf, String>,
    },
}

impl fmt::Debug for WorkFilesWorkerEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SharesListed {
                identity,
                operation_id,
                result,
            } => f
                .debug_struct("SharesListed")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("ok", &result.is_ok())
                .finish(),
            Self::DirectoryListed {
                identity,
                operation_id,
                share_id,
                parent_entry,
                result,
                ..
            } => f
                .debug_struct("DirectoryListed")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("share_id", share_id)
                .field("parent_entry", parent_entry)
                .field("ok", &result.is_ok())
                .finish_non_exhaustive(),
            Self::StatForDownload {
                identity,
                operation_id,
                share_id,
                entry_id,
                result,
                ..
            } => f
                .debug_struct("StatForDownload")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("share_id", share_id)
                .field("entry_id", entry_id)
                .field("ok", &result.is_ok())
                .finish_non_exhaustive(),
            Self::UploadPrepared {
                identity,
                operation_id,
                share_id,
                size,
                result,
                ..
            } => f
                .debug_struct("UploadPrepared")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("share_id", share_id)
                .field("size", size)
                .field("ok", &result.is_ok())
                .finish_non_exhaustive(),
            Self::FilesPicked {
                identity,
                operation_id,
                target,
                paths,
            } => f
                .debug_struct("FilesPicked")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("target", target)
                .field("count", &paths.len())
                .finish(),
            Self::ClipboardFilesPicked {
                identity,
                operation_id,
                paths,
            } => f
                .debug_struct("ClipboardFilesPicked")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("count", &paths.len())
                .finish(),
            Self::ClipboardUploadPrepared {
                identity,
                operation_id,
                size,
                result,
                ..
            } => f
                .debug_struct("ClipboardUploadPrepared")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("size", size)
                .field("ok", &result.is_ok())
                .finish_non_exhaustive(),
            Self::DownloadPublished {
                identity,
                operation_id,
                transfer_id,
                result,
            } => f
                .debug_struct("DownloadPublished")
                .field("identity", identity)
                .field("operation_id", operation_id)
                .field("transfer_id", transfer_id)
                .field("ok", &result.is_ok())
                .finish(),
        }
    }
}

/// Host routing target for a background `/api/native/v1/workstation/files` call.
#[derive(Clone)]
pub struct FilesHostTarget {
    pub host_id: u64,
    pub identity: Arc<ClientIdentity>,
    pub record: HostRecord,
}

/// Parameters for listing one directory page on the bounded worker pool.
pub struct ListDirectoryJob {
    pub target: FilesHostTarget,
    pub attachment_identity: AttachmentIdentity,
    pub operation_id: u64,
    pub cancel: Arc<AtomicBool>,
    pub share_id: u64,
    pub parent_entry: Option<u64>,
    pub cursor: Option<String>,
    pub expected_policy_revision: Option<u64>,
    pub request: FilesRequest,
}

/// Parameters for statting one file before `RWBN` kind `11` download negotiation.
pub struct StatForDownloadJob {
    pub target: FilesHostTarget,
    pub attachment_identity: AttachmentIdentity,
    pub operation_id: u64,
    pub cancel: Arc<AtomicBool>,
    pub share_id: u64,
    pub entry_id: u64,
    pub display_name: String,
    pub request: FilesRequest,
}

/// Parameters for preparing a direct `RWBN` kind `11` upload reservation.
pub struct PrepareUploadJob {
    pub target: FilesHostTarget,
    pub attachment_identity: AttachmentIdentity,
    pub operation_id: u64,
    pub cancel: Arc<AtomicBool>,
    pub attachment: String,
    pub generation: u64,
    pub request_id: u64,
    pub share_id: u64,
    pub parent_entry: Option<u64>,
    pub local_path: PathBuf,
}

/// Parameters for hashing one explicitly selected local file for a clipboard file upload
/// (`RWBN` kind `7`). Never calls `POST /workstation/files`; only opens and hashes the file the
/// user picked off the UI thread.
pub struct PrepareClipboardUploadJob {
    pub attachment_identity: AttachmentIdentity,
    pub operation_id: u64,
    pub cancel: Arc<AtomicBool>,
    pub local_path: PathBuf,
}

/// Parameters for off-main-thread handle-preserving download verification & atomic publish (B4 + M3).
pub struct PublishDownloadJob {
    pub attachment_identity: AttachmentIdentity,
    pub operation_id: u64,
    /// Per-transfer cancellation flag controlled by `CancelTransfer` (B4).
    pub cancel: Arc<AtomicBool>,
    /// Attachment-wide cancellation flag controlled by `invalidate_active_attachment` (B2 + B4).
    pub attachment_cancel: Arc<AtomicBool>,
    pub transfer_id: u64,
    pub handle: FsFile,
    pub staging_path: Option<PathBuf>,
    pub staging_reservation: Option<StagingReservation>,
    pub expected_sha256: [u8; 32],
    pub expected_size: u64,
    pub display_name: String,
    pub dest_dir: Option<PathBuf>,
    #[cfg(test)]
    pub force_cross_fs: bool,
    #[cfg(test)]
    pub on_chunk: Option<Box<dyn FnMut(u64) + Send>>,
}

impl PublishDownloadJob {
    /// M3: Truncates the open verified staging handle and unlinks its staging file STRICTLY
    /// BEFORE dropping the staging budget reservation (used when worker queue send fails).
    pub fn cleanup_staging(self) {
        let Self {
            handle,
            staging_path,
            staging_reservation,
            ..
        } = self;
        cleanup_verified_staging_handle(Some(handle), staging_path.as_deref());
        drop(staging_reservation);
    }
}

enum WorkerTask {
    ListShares {
        target: FilesHostTarget,
        attachment_identity: AttachmentIdentity,
        operation_id: u64,
        cancel: Arc<AtomicBool>,
        request: FilesRequest,
    },
    ListDirectory(ListDirectoryJob),
    StatForDownload(StatForDownloadJob),
    PrepareUpload(PrepareUploadJob),
    PrepareClipboardUpload(PrepareClipboardUploadJob),
    PublishDownload(PublishDownloadJob),
}

/// Bounded, cancellation-aware worker pool dispatching `POST /workstation/files`,
/// streaming upload hashing, off-main-thread download publishing, and native OS file picker
/// selections without unbounded thread spawning (B2 + M3).
pub struct WorkFilesWorker {
    tx: Sender<WorkFilesWorkerEvent>,
    rx: Receiver<WorkFilesWorkerEvent>,
    jobs_tx: SyncSender<WorkerTask>,
}

impl Default for WorkFilesWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkFilesWorker {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let (jobs_tx, jobs_rx) = mpsc::sync_channel::<WorkerTask>(WORK_FILES_QUEUE_CAP);
        let shared_rx = Arc::new(Mutex::new(jobs_rx));
        for idx in 0..WORK_FILES_POOL_THREADS {
            let worker_rx = Arc::clone(&shared_rx);
            let worker_tx = tx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("nightjar-work-files-{idx}"))
                .spawn(move || {
                    loop {
                        let task = {
                            let Ok(guard) = worker_rx.lock() else {
                                break;
                            };
                            guard.recv()
                        };
                        let Ok(task) = task else {
                            break;
                        };
                        run_worker_task(task, &worker_tx);
                    }
                });
        }
        Self { tx, rx, jobs_tx }
    }

    /// Creates a saturated/disconnected test worker pool with zero worker threads so unit
    /// tests can deterministically verify queue-full staging cleanup (M3).
    #[cfg(test)]
    pub(crate) fn disconnected_for_test() -> Self {
        let (tx, rx) = mpsc::channel();
        let (jobs_tx, jobs_rx) = mpsc::sync_channel::<WorkerTask>(0);
        drop(jobs_rx);
        Self { tx, rx, jobs_tx }
    }

    #[cfg(test)]
    pub(crate) fn inject_event_for_test(&self, ev: WorkFilesWorkerEvent) {
        let _ = self.tx.send(ev);
    }

    /// Drains all completed worker replies without blocking.
    pub fn drain(&self) -> Vec<WorkFilesWorkerEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn spawn_list_shares(
        &self,
        target: FilesHostTarget,
        attachment_identity: AttachmentIdentity,
        operation_id: u64,
        cancel: Arc<AtomicBool>,
        request: FilesRequest,
    ) -> bool {
        self.jobs_tx
            .try_send(WorkerTask::ListShares {
                target,
                attachment_identity,
                operation_id,
                cancel,
                request,
            })
            .is_ok()
    }

    pub fn spawn_list_directory(&self, job: ListDirectoryJob) -> bool {
        self.jobs_tx
            .try_send(WorkerTask::ListDirectory(job))
            .is_ok()
    }

    pub fn spawn_stat_for_download(&self, job: StatForDownloadJob) -> bool {
        self.jobs_tx
            .try_send(WorkerTask::StatForDownload(job))
            .is_ok()
    }

    /// Hashes `job.local_path` incrementally on the bounded worker pool, checking `cancel`
    /// before reading and before sending `PrepareUpload` (B2 + M3).
    pub fn spawn_prepare_upload(&self, job: PrepareUploadJob) -> bool {
        self.jobs_tx
            .try_send(WorkerTask::PrepareUpload(job))
            .is_ok()
    }

    /// Opens and hashes one user-picked clipboard upload source off the UI thread. Never reads
    /// the OS clipboard or sends any host request before the explicit clipboard offer.
    pub fn spawn_prepare_clipboard_upload(&self, job: PrepareClipboardUploadJob) -> bool {
        self.jobs_tx
            .try_send(WorkerTask::PrepareClipboardUpload(job))
            .is_ok()
    }

    /// Publishes a committed, verified download handle on the bounded worker pool off the SDL
    /// event loop (B4 + M3). On queue saturation or disconnection, returns `Err(job)` so the
    /// caller cleans up the verified staging handle/file BEFORE releasing its budget reservation.
    pub fn spawn_publish_download(
        &self,
        job: PublishDownloadJob,
    ) -> Result<(), Box<PublishDownloadJob>> {
        match self.jobs_tx.try_send(WorkerTask::PublishDownload(job)) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(WorkerTask::PublishDownload(job)))
            | Err(mpsc::TrySendError::Disconnected(WorkerTask::PublishDownload(job))) => {
                Err(Box::new(job))
            }
            Err(_) => unreachable!("spawn_publish_download only sends PublishDownload"),
        }
    }

    /// Opens the native SDL3 multi-file picker without blocking the UI loop, binding the
    /// callback to `identity`, `operation_id`, `target`, and `cancel` (B2).
    pub fn open_file_picker(
        &self,
        identity: AttachmentIdentity,
        operation_id: u64,
        target: ApprovedUploadTarget,
        cancel: Arc<AtomicBool>,
        parent_window: *mut sdl3_sys::everything::SDL_Window,
    ) {
        let tx = self.tx.clone();
        nightjar_desktop_media::sdl::choose_files(
            parent_window,
            Box::new(move |result| {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(paths) = result
                    && !paths.is_empty()
                {
                    let _ = tx.send(WorkFilesWorkerEvent::FilesPicked {
                        identity,
                        operation_id,
                        target,
                        paths,
                    });
                }
            }),
        );
    }

    /// Opens the native SDL3 file picker for one explicit clipboard file upload, binding the
    /// callback to `identity`, `operation_id`, and `cancel`. No OS clipboard content is read.
    pub fn open_clipboard_file_picker(
        &self,
        identity: AttachmentIdentity,
        operation_id: u64,
        cancel: Arc<AtomicBool>,
        parent_window: *mut sdl3_sys::everything::SDL_Window,
    ) {
        let tx = self.tx.clone();
        nightjar_desktop_media::sdl::choose_files(
            parent_window,
            Box::new(move |result| {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let paths = result.unwrap_or_default();
                let _ = tx.send(WorkFilesWorkerEvent::ClipboardFilesPicked {
                    identity,
                    operation_id,
                    paths,
                });
            }),
        );
    }
}

fn run_worker_task(task: WorkerTask, tx: &Sender<WorkFilesWorkerEvent>) {
    match task {
        WorkerTask::ListShares {
            target,
            attachment_identity,
            operation_id,
            cancel,
            request,
        } => {
            if cancel.load(Ordering::SeqCst) || target.host_id != attachment_identity.host_id {
                return;
            }
            let result = execute_files_request(&target.identity, &target.record, &request);
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::SharesListed {
                identity: attachment_identity,
                operation_id,
                result,
            });
        }
        WorkerTask::ListDirectory(job) => {
            if job.cancel.load(Ordering::SeqCst)
                || job.target.host_id != job.attachment_identity.host_id
            {
                return;
            }
            let result =
                execute_files_request(&job.target.identity, &job.target.record, &job.request);
            if job.cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::DirectoryListed {
                identity: job.attachment_identity,
                operation_id: job.operation_id,
                share_id: job.share_id,
                parent_entry: job.parent_entry,
                cursor: job.cursor,
                expected_policy_revision: job.expected_policy_revision,
                result,
            });
        }
        WorkerTask::StatForDownload(job) => {
            if job.cancel.load(Ordering::SeqCst)
                || job.target.host_id != job.attachment_identity.host_id
            {
                return;
            }
            let result =
                execute_files_request(&job.target.identity, &job.target.record, &job.request);
            if job.cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::StatForDownload {
                identity: job.attachment_identity,
                operation_id: job.operation_id,
                share_id: job.share_id,
                entry_id: job.entry_id,
                display_name: job.display_name,
                result,
            });
        }
        WorkerTask::PrepareUpload(job) => {
            if job.cancel.load(Ordering::SeqCst)
                || job.target.host_id != job.attachment_identity.host_id
            {
                return;
            }
            let raw_name = job
                .local_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let Some(display_name) = safe_file_basename(raw_name) else {
                let _ = tx.send(WorkFilesWorkerEvent::UploadPrepared {
                    identity: job.attachment_identity,
                    operation_id: job.operation_id,
                    share_id: job.share_id,
                    parent_entry: job.parent_entry,
                    display_name: "upload".to_owned(),
                    local_file: None,
                    size: 0,
                    sha256: [0; 32],
                    result: Err(en("The PC doesn’t allow that filename on the second desktop.").to_owned()),
                });
                return;
            };
            let (local_file, sha256, size) =
                match open_and_hash_local_file(&job.local_path, &job.cancel) {
                    Ok(triple) => triple,
                    Err(err) => {
                        if job.cancel.load(Ordering::SeqCst) {
                            return;
                        }
                        let _ = tx.send(WorkFilesWorkerEvent::UploadPrepared {
                            identity: job.attachment_identity,
                            operation_id: job.operation_id,
                            share_id: job.share_id,
                            parent_entry: job.parent_entry,
                            display_name,
                            local_file: None,
                            size: 0,
                            sha256: [0; 32],
                            result: Err(err),
                        });
                        return;
                    }
                };
            if job.cancel.load(Ordering::SeqCst) {
                drop(local_file);
                return;
            }
            let req = FilesRequest {
                attachment: job.attachment,
                generation: job.generation.max(1),
                request_id: job.request_id,
                operation: FilesOperation::PrepareUpload {
                    share: job.share_id,
                    parent_entry: job.parent_entry,
                    name: display_name.clone(),
                    size,
                    sha256: sha256_to_hex(&sha256),
                },
            };
            let result = match req.validate() {
                Ok(()) => execute_files_request(&job.target.identity, &job.target.record, &req),
                Err(_) => Err(en("The upload request failed local validation.").to_owned()),
            };
            if job.cancel.load(Ordering::SeqCst) {
                drop(local_file);
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::UploadPrepared {
                identity: job.attachment_identity,
                operation_id: job.operation_id,
                share_id: job.share_id,
                parent_entry: job.parent_entry,
                display_name,
                local_file: Some(local_file),
                size,
                sha256,
                result,
            });
        }
        WorkerTask::PrepareClipboardUpload(job) => {
            if job.cancel.load(Ordering::SeqCst) || job.attachment_identity.host_id == 0 {
                return;
            }
            let raw_name = job
                .local_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let Some(display_name) = safe_file_basename(raw_name) else {
                let _ = tx.send(WorkFilesWorkerEvent::ClipboardUploadPrepared {
                    identity: job.attachment_identity,
                    operation_id: job.operation_id,
                    display_name: "file".to_owned(),
                    local_file: None,
                    size: 0,
                    sha256: [0; 32],
                    result: Err(en("The PC doesn’t allow that filename on the second desktop.").to_owned()),
                });
                return;
            };
            let (local_file, sha256, size) =
                match open_and_hash_local_file(&job.local_path, &job.cancel) {
                    Ok(triple) => triple,
                    Err(err) => {
                        if job.cancel.load(Ordering::SeqCst) {
                            return;
                        }
                        let _ = tx.send(WorkFilesWorkerEvent::ClipboardUploadPrepared {
                            identity: job.attachment_identity,
                            operation_id: job.operation_id,
                            display_name,
                            local_file: None,
                            size: 0,
                            sha256: [0; 32],
                            result: Err(err),
                        });
                        return;
                    }
                };
            if job.cancel.load(Ordering::SeqCst) {
                drop(local_file);
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::ClipboardUploadPrepared {
                identity: job.attachment_identity,
                operation_id: job.operation_id,
                display_name,
                local_file: Some(local_file),
                size,
                sha256,
                result: Ok(()),
            });
        }
        WorkerTask::PublishDownload(mut job) => {
            let _reservation = job.staging_reservation.take();
            let cancel_job = Arc::clone(&job.cancel);
            let cancel_att = Arc::clone(&job.attachment_cancel);
            let is_cancelled =
                || cancel_job.load(Ordering::SeqCst) || cancel_att.load(Ordering::SeqCst);
            #[cfg(test)]
            let force_cross_fs = job.force_cross_fs;
            #[cfg(not(test))]
            let force_cross_fs = false;
            #[cfg(test)]
            let mut on_chunk_hook = job.on_chunk.take();
            let result = publish_verified_download_with_cancel(
                job.handle,
                job.staging_path.as_deref(),
                job.expected_sha256,
                job.expected_size,
                &job.display_name,
                job.dest_dir.as_deref(),
                is_cancelled,
                force_cross_fs,
                |copied| {
                    #[cfg(test)]
                    if let Some(cb) = on_chunk_hook.as_mut() {
                        cb(copied);
                    }
                    let _ = copied;
                },
            );
            if is_cancelled() {
                if let Ok(published_path) = result {
                    // B4: If cancellation raced with the final atomic rename, remove the
                    // destination file immediately so zero files survive a cancelled publish!
                    remove_staging_file(&published_path);
                }
                return;
            }
            let _ = tx.send(WorkFilesWorkerEvent::DownloadPublished {
                identity: job.attachment_identity,
                operation_id: job.operation_id,
                transfer_id: job.transfer_id,
                result,
            });
        }
    }
}

fn describe_files_http_error(error: &nightjar_core::http::Error) -> String {
    use nightjar_core::http::Error;
    match error {
        Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => {
            en("The PC did not answer.").into()
        }
        Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            en("The PC refused the connection. Is its streaming app running?").into()
        }
        Error::Io(_) => en("The connection to the PC failed.").into(),
        Error::Tls(_) => en("Secure connection to the PC failed.").into(),
        Error::CertificateMismatch => crate::hosts::ANOTHER_PC_ANSWERS.into(),
        Error::Status { code: 401, .. } | Error::NotPaired => en("This PC is not paired.").into(),
        Error::Status { code: 403, .. } => en("This device can’t access files on the second desktop.").into(),
        Error::Status { .. } | Error::OtherAccount { .. } => {
            en("The host rejected the files request.").into()
        }
        Error::NotFound(_) => en("Second desktop files aren’t available on this PC.").into(),
        Error::Api { status: 401, .. } => en("This PC is not paired.").into(),
        Error::Api { status: 403, .. } => en("This device can’t access files on the second desktop.").into(),
        Error::Api { status: 404, .. } => en("Second desktop files aren’t available on this PC.").into(),
        Error::Api { .. } => en("The host rejected the files request.").into(),
        Error::Malformed(_) => en("The host returned an invalid files response.").into(),
        Error::InvalidIdentity(_) => en("Client identity or paired PC is unavailable.").into(),
        Error::InvalidArgument(_) => en("Could not prepare the files request.").into(),
        Error::Cancelled => en("Files request cancelled.").into(),
    }
}

fn execute_files_request(
    identity: &Arc<ClientIdentity>,
    record: &HostRecord,
    request: &FilesRequest,
) -> Result<FilesReply, String> {
    let client = crate::hosts::client_for(identity, record, &record.address)
        .map_err(|_| en("Client identity or paired PC is unavailable.").to_owned())?;
    let reply = client
        .workstation_files(request)
        .map_err(|err| describe_files_http_error(&err))?;
    reply
        .validate()
        .map_err(|_| en("The host returned an invalid files response.").to_owned())?;
    Ok(reply)
}

/// Formats a Unix millisecond timestamp as a compact human-readable label (UTC date/time)
/// without pulling in external date crates.
pub fn format_unix_ms_label(unix_ms: u64) -> String {
    if unix_ms == 0 {
        return String::new();
    }
    let total_secs = unix_ms / 1000;
    let days = (total_secs / 86_400) as i64;
    let day_secs = total_secs % 86_400;
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// Howard Hinnant's civil-from-days algorithm (exact Gregorian calendar date from Unix days).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_sha256_matches_nist_vectors_and_nightjar_core() {
        let empty = StreamingSha256::new().finalize();
        assert_eq!(
            sha256_to_hex(&empty),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        let mut abc = StreamingSha256::new();
        abc.update(b"a");
        abc.update(b"bc");
        let abc_digest = abc.finalize();
        assert_eq!(
            sha256_to_hex(&abc_digest),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            parse_sha256_hex(&sha256_to_hex(&abc_digest)),
            Some(abc_digest)
        );

        // Cross-check multi-block message against nightjar_core::update::sha256_hex.
        let payload = vec![0x5Au8; 100_000];
        let mut streamed = StreamingSha256::new();
        for chunk in payload.chunks(137) {
            streamed.update(chunk);
        }
        assert_eq!(
            sha256_to_hex(&streamed.finalize()),
            nightjar_core::update::sha256_hex(&payload)
        );
    }

    #[test]
    fn wire_id_conventions_match_wave_19a_host_contract() {
        let digest = [0x42u8; 32];
        let stat = FileEntrySummary {
            entry_id: 99,
            name: "design.pdf".into(),
            is_dir: false,
            size: 4096,
            version: 5,
            modified_unix_ms: 1_766_000_000_000,
            sha256: Some(sha256_to_hex(&digest)),
        };
        // Convention #1: RWBN kind 11 direct download sets source == destination == entry_id.
        let dl = direct_download_file(7, &stat).unwrap();
        assert_eq!(dl.direction, Direction::Download);
        assert_eq!(dl.share, 7);
        assert_eq!(dl.source, 99);
        assert_eq!(dl.destination, 99);
        assert_eq!(dl.version, 5);
        assert_eq!(dl.size, 4096);
        assert_eq!(dl.sha256, digest);

        // Convention #2: RWBN kind 11 direct upload uses exact PreparedUpload reservation IDs.
        let prep = PreparedUpload {
            share_id: 7,
            source_id: 101,
            destination_id: 202,
            version: 3,
            policy_revision: 12,
        };
        let ul = direct_upload_file(&prep, 8192, digest).unwrap();
        assert_eq!(ul.direction, Direction::Upload);
        assert_eq!(ul.share, 7);
        assert_eq!(ul.source, 101);
        assert_eq!(ul.destination, 202);
        assert_eq!(ul.version, 3);
        assert_eq!(ul.size, 8192);

        // Convention #3: RWBN kind 7 clipboard download sets destination == entry.source.
        let entry = FileEntry {
            share: 4,
            source: 55,
            version: 2,
            size: 1024,
            sha256: digest,
            name: "report.pdf".into(),
        };
        let clip_dl = clipboard_download_file(&entry).unwrap();
        assert_eq!(clip_dl.direction, Direction::Download);
        assert_eq!(clip_dl.source, 55);
        assert_eq!(clip_dl.destination, 55);

        // Convention #4: RWBN kind 7 clipboard upload keeps destination == 1.
        let clip_ul = clipboard_upload_file(&entry).unwrap();
        assert_eq!(clip_ul.direction, Direction::Upload);
        assert_eq!(clip_ul.destination, 1);
    }

    #[test]
    fn safe_basename_staging_and_publish_never_leak_paths_or_overwrite() {
        assert_eq!(
            safe_file_basename("report.pdf").as_deref(),
            Some("report.pdf")
        );
        // L1: leading/trailing spaces & controls are rejected directly, never silently trimmed.
        assert!(safe_file_basename(" report.pdf").is_none());
        assert!(safe_file_basename("report.pdf ").is_none());
        assert!(safe_file_basename("report.pdf\n").is_none());
        assert!(safe_file_basename("../escape.txt").is_none());
        assert!(safe_file_basename("a/b.txt").is_none());
        assert!(safe_file_basename("CON.txt").is_none());
        assert!(safe_file_basename("trailing.").is_none());

        // L1: version == 0 on direct download is rejected instead of substituted with 1.
        let zero_ver_stat = FileEntrySummary {
            entry_id: 99,
            name: "bad.bin".into(),
            is_dir: false,
            size: 16,
            version: 0,
            modified_unix_ms: 1_766_000_000_000,
            sha256: Some(sha256_to_hex(&[0x11; 32])),
        };
        assert!(direct_download_file(7, &zero_ver_stat).is_err());

        // B4: handle-preserving atomic publish without overwriting existing files.
        let payload1 = b"verified-payload";
        let mut h1 = StreamingSha256::new();
        h1.update(payload1);
        let sha1 = h1.finalize();
        let (staging, mut handle, _res1) =
            create_private_staging_file(77, payload1.len() as u64).unwrap();
        handle.write_all(payload1).unwrap();
        handle.sync_all().unwrap();

        let dest_dir = std::env::temp_dir().join(format!(
            "nightjar-work-dl-test-{}",
            STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let cancel = AtomicBool::new(false);
        let first = publish_verified_download(
            handle,
            Some(&staging),
            sha1,
            payload1.len() as u64,
            "report.pdf",
            Some(&dest_dir),
            &cancel,
        )
        .unwrap();
        assert_eq!(fs::read(&first).unwrap(), payload1);
        assert!(!staging.exists());

        // Second download with the same name never overwrites the existing file.
        let payload2 = b"second-payload";
        let mut h2 = StreamingSha256::new();
        h2.update(payload2);
        let sha2 = h2.finalize();
        let (staging2, mut handle2, _res2) =
            create_private_staging_file(78, payload2.len() as u64).unwrap();
        handle2.write_all(payload2).unwrap();
        handle2.sync_all().unwrap();
        let second = publish_verified_download(
            handle2,
            Some(&staging2),
            sha2,
            payload2.len() as u64,
            "report.pdf",
            Some(&dest_dir),
            &cancel,
        )
        .unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(&first).unwrap(), payload1);
        assert_eq!(fs::read(&second).unwrap(), payload2);

        // B4: digest mismatch fails cleanly on BOTH same-FS Path 1 and cross-path publish,
        // never exposing an unverified file in `dest_dir`.
        let payload3 = b"third-payload";
        let (staging3, mut handle3, _res3) =
            create_private_staging_file(79, payload3.len() as u64).unwrap();
        handle3.write_all(payload3).unwrap();
        handle3.sync_all().unwrap();
        assert!(
            publish_verified_download(
                handle3,
                None,
                [0xFF; 32], // wrong SHA-256
                payload3.len() as u64,
                "bad.bin",
                Some(&dest_dir),
                &cancel,
            )
            .is_err()
        );
        assert!(!dest_dir.join("bad.bin").exists());
        remove_staging_file(&staging3);

        let (staging4, mut handle4, _res4) =
            create_private_staging_file(80, payload3.len() as u64).unwrap();
        handle4.write_all(payload3).unwrap();
        handle4.sync_all().unwrap();
        assert!(
            publish_verified_download(
                handle4,
                Some(&staging4),
                [0xFF; 32], // wrong SHA-256 even with staging_path present (same-FS Path 1)
                payload3.len() as u64,
                "bad-same-fs.bin",
                Some(&dest_dir),
                &cancel,
            )
            .is_err()
        );
        assert!(!dest_dir.join("bad-same-fs.bin").exists());
        assert!(!staging4.exists());

        // B4: symlink staging directory is rejected by prepare_private_staging_dir.
        // POSIX/Unix symlink security test.
        #[cfg(unix)]
        {
            let real_dir = dest_dir.join("real-stage");
            fs::create_dir_all(&real_dir).unwrap();
            let link_dir = dest_dir.join("link-stage");
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
            assert!(prepare_private_staging_dir(&link_dir).is_err());
        }

        let _ = fs::remove_dir_all(&dest_dir);

        // Debug redacts filenames and OS paths.
        let managed = ManagedFileTransfer {
            transfer_id: 1,
            display_name: "secret-contract.pdf".into(),
            origin: TransferOrigin::DirectDownload,
            wire_file: WireFile {
                direction: Direction::Download,
                share: 1,
                source: 2,
                version: 1,
                destination: 2,
                size: 16,
                sha256: [1; 32],
            },
            transfer: None,
            stream_id: None,
            staging_path: Some(PathBuf::from("/secret/local/path/staging.part")),
            staging_reservation: None,
            download_dest_dir: None,
            status: TransferStatus::InProgress,
            bytes_done: 0,
            bytes_total: 16,
            awaiting_ack: false,
            awaiting_commit: false,
            publishing_in_background: false,
            pending_download_ack: None,
            user_paused: false,
            requires_fresh_consent: false,
            integrity_verified: true, // prevent Drop from touching fake path
            detail: None,
        };
        let dbg = format!("{managed:?}");
        assert!(!dbg.contains("secret-contract.pdf"));
        assert!(!dbg.contains("/secret/local/path"));
    }

    #[test]
    fn b4_cross_fs_atomic_publish_non_clobbering_and_cancelled_mid_stream_leaves_zero_partial_file()
    {
        let dest_dir =
            std::env::temp_dir().join(format!("nightjar-work-b4-cross-fs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dest_dir);
        fs::create_dir_all(&dest_dir).unwrap();

        // 1. Cross-filesystem atomic publish (`force_cross_fs = true`) MUST NEVER clobber an
        //    existing file and MUST leave zero hidden `.part` temp files behind!
        let existing_path = dest_dir.join("report.txt");
        fs::write(&existing_path, b"original-must-not-be-clobbered").unwrap();

        let payload = b"verified-cross-fs-payload-content".to_vec();
        let mut h = StreamingSha256::new();
        h.update(&payload);
        let digest = h.finalize();
        let (staging1, mut handle1, _res1) =
            create_private_staging_file(901, payload.len() as u64).unwrap();
        handle1.write_all(&payload).unwrap();
        handle1.sync_all().unwrap();
        let cancel1 = AtomicBool::new(false);
        let published = publish_verified_download_inner(
            handle1,
            Some(&staging1),
            digest,
            payload.len() as u64,
            "report.txt",
            Some(&dest_dir),
            &cancel1,
            true,
            |_| {},
        )
        .expect("cross-fs atomic publish succeeds");

        assert_ne!(published, existing_path);
        assert_eq!(
            fs::read(&existing_path).unwrap(),
            b"original-must-not-be-clobbered"
        );
        assert_eq!(fs::read(&published).unwrap(), payload);
        assert!(
            !staging1.exists(),
            "staging file must be cleaned up after cross-fs publish"
        );
        let remaining_names: Vec<String> = fs::read_dir(&dest_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !remaining_names.iter().any(|n| n.ends_with(".part")),
            "zero hidden .part temp files may remain after cross-fs publish: {remaining_names:?}"
        );

        // 2. Cancelled mid-stream cross-filesystem publish (192 KiB -> cancelled after first 64 KiB
        //    chunk): MUST return Err, leave ZERO visible partial file at final path, ZERO hidden
        //    `.part` temp files in dest_dir, and delete the staging file!
        let large_payload = vec![0xABu8; 192 * 1024];
        let mut h2 = StreamingSha256::new();
        h2.update(&large_payload);
        let digest2 = h2.finalize();
        let (staging2, mut handle2, _res2) =
            create_private_staging_file(902, large_payload.len() as u64).unwrap();
        handle2.write_all(&large_payload).unwrap();
        handle2.sync_all().unwrap();
        let cancel2 = AtomicBool::new(false);
        let mut saw_mid_chunk = false;
        let cancelled_res = publish_verified_download_inner(
            handle2,
            Some(&staging2),
            digest2,
            large_payload.len() as u64,
            "stream.bin",
            Some(&dest_dir),
            &cancel2,
            true,
            |copied| {
                // While copying into hidden temp file, visible final filename MUST NOT exist!
                assert!(
                    !dest_dir.join("stream.bin").exists(),
                    "visible final filename must never exist before atomic publish"
                );
                if copied >= 64 * 1024 {
                    saw_mid_chunk = true;
                    cancel2.store(true, Ordering::SeqCst);
                }
            },
        );
        assert!(saw_mid_chunk);
        assert!(
            cancelled_res.is_err(),
            "mid-stream cancelled cross-fs publish must fail"
        );
        assert!(
            !dest_dir.join("stream.bin").exists(),
            "cancelled cross-fs publish must leave ZERO visible partial file at final path"
        );
        assert!(
            !staging2.exists(),
            "cancelled cross-fs publish must clean up staging file"
        );
        let after_cancel_names: Vec<String> = fs::read_dir(&dest_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            !after_cancel_names.iter().any(|n| n.ends_with(".part")),
            "cancelled cross-fs publish must leave ZERO hidden .part temp files: {after_cancel_names:?}"
        );

        let _ = fs::remove_dir_all(&dest_dir);
    }

    #[test]
    fn v1_files_http_errors_map_to_localized_messages() {
        use nightjar_core::http::Error;

        let malformed = describe_files_http_error(&Error::Malformed(
            "workstation files reply: bad policy_revision".into(),
        ));
        assert!(!malformed.contains("policy_revision"));
        assert!(!malformed.contains("workstation files reply:"));

        let invalid_arg = describe_files_http_error(&Error::InvalidArgument(
            "workstation files request: missing entry".into(),
        ));
        assert!(!invalid_arg.contains("workstation files request:"));

        let tls = describe_files_http_error(&Error::Tls("rustls handshake failure".into()));
        assert!(!tls.contains("rustls"));

        let forbidden = describe_files_http_error(&Error::Status {
            code: 403,
            message: "raw server 403".into(),
        });
        assert!(!forbidden.contains("raw server 403"));

        let not_found = describe_files_http_error(&Error::NotFound("/workstation/files".into()));
        assert!(!not_found.contains("/workstation/files"));

        let cancelled = describe_files_http_error(&Error::Cancelled);
        assert!(!cancelled.is_empty());

        let api_raw = describe_files_http_error(&Error::Api {
            status: 409,
            error: Box::new(nightjar_core::http::native_api::error::ApiError::new(
                nightjar_core::http::native_api::error::ErrorCode::SessionBusy,
                "raw untranslated server message",
            )),
        });
        assert!(!api_raw.contains("raw untranslated server message"));
        assert_eq!(api_raw, en("The host rejected the files request."));

        let api_403 = describe_files_http_error(&Error::Api {
            status: 403,
            error: Box::new(nightjar_core::http::native_api::error::ApiError::new(
                nightjar_core::http::native_api::error::ErrorCode::Forbidden,
                "raw 403 detail",
            )),
        });
        assert!(!api_403.contains("raw 403 detail"));
        assert_eq!(api_403, en("This device can’t access files on the second desktop."));
    }

    #[test]
    fn fallback_downloads_dir_is_uid_scoped_on_unix() {
        let dir = fallback_downloads_dir();
        let name = dir.file_name().unwrap().to_string_lossy();
        // Linux and macOS (unix): assert effective UID suffix on Unix fallback downloads dir.
        #[cfg(unix)]
        {
            // SAFETY: `geteuid` takes no arguments and cannot fail.
            let uid = unsafe { libc::geteuid() };
            assert_eq!(name, format!("nightjar-work-downloads-{uid}"));
        }
        // Non-Unix targets (Windows): assert plain fallback downloads dir name.
        #[cfg(not(unix))]
        assert_eq!(name, "nightjar-work-downloads");
    }

    #[cfg(windows)]
    #[test]
    fn windows_move_retry_only_matches_file_exists_errors() {
        use windows::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS,
        };
        assert!(is_windows_file_exists_hresult(
            ERROR_ALREADY_EXISTS.to_hresult().0
        ));
        assert!(is_windows_file_exists_hresult(
            ERROR_FILE_EXISTS.to_hresult().0
        ));
        assert!(!is_windows_file_exists_hresult(
            ERROR_ACCESS_DENIED.to_hresult().0
        ));
    }
}
