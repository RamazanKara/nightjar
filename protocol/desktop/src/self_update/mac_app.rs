//! Update now for a Mac's app bundle: the release's disk image is mounted, its `Nightjar.app` is
//! copied into a hidden folder beside the installed bundle and checked (`prepare`, on the
//! download's thread, as it takes seconds), then the two are swapped by renames and the new one
//! is opened (`install`).
//!
//! A copy is such a bundle only where this user can replace it (`copy`). One that macOS runs from
//! somewhere else (App Translocation, for a download that was never moved by hand), one on a
//! mounted disk image, one in a folder this user cannot write to and one that belongs to another
//! user keep the link to the release page.
//!
//! The release is ad-hoc signed and not notarized, so no certificate vouches for it: the size and
//! SHA-256 from GitHub's release answer do (self_update.rs), as for the AppImage. `codesign
//! --verify` only says that the copied bundle is whole. Nightjar downloads the image itself, so it
//! carries no quarantine flag — but whether macOS re-asks TCC grants (Microphone, Local Network,
//! Input Monitoring, Bluetooth) for the swapped-in ad-hoc bundle is untested on a device: a
//! changed code identity may reset them. Device test: grant each, Update now, retest each.
//!
//! The old bundle stays in the hidden folder, as Nightjar is still running from it. A later
//! launch removes the folder (`remove_stale`), as it does one whose copy was never used: the
//! update was cancelled or refused just as the copy was done. It also unmounts the image of a
//! Nightjar that ended while it was mounted (`unmounted`).

#[cfg(target_os = "macos")]
use std::ffi::{CString, OsStr};
use std::path::Path;
#[cfg(any(target_os = "macos", test))]
use std::path::PathBuf;
// macOS production installer uses POSIX process groups and `poll`; Unix test builds also exercise `finish`.
#[cfg(any(target_os = "macos", all(test, unix)))]
use std::process::{Command, Stdio};
// macOS production installer uses `AtomicBool` cancel flags; Unix test builds also exercise `finish`.
#[cfg(any(target_os = "macos", all(test, unix)))]
use std::sync::atomic::{AtomicBool, Ordering};
// macOS production installer enforces wall-clock deadlines; Unix test builds also exercise `finish`.
#[cfg(any(target_os = "macos", all(test, unix)))]
use std::time::{Duration, Instant};

use super::CopyKind;
#[cfg(target_os = "macos")]
use super::{Asset, Failure};

/// CFBundleIdentifier, as package-macos.py writes it.
#[cfg(any(target_os = "macos", test))]
const BUNDLE_ID: &str = "io.github.ramazankara.nightjar.macos";
/// The bundle in the disk image (package-macos-universal.py).
#[cfg(any(target_os = "macos", test))]
const IMAGE_APP: &str = "Nightjar.app";
/// How long `open` gets to say that the new version does not start. It ends as soon as macOS has
/// started the app; after this long it is taken to be on its way.
#[cfg(target_os = "macos")]
const OPEN_WATCH: Duration = Duration::from_secs(10);
/// How long one of the system's tools gets. Each takes a second or two here; one that never ends
/// (hdiutil did once, making a test's image) must not keep the update waiting for ever.
#[cfg(target_os = "macos")]
const TOOL_PATIENCE: Duration = Duration::from_secs(60);
/// Maximum bytes retained per stdout/stderr pipe when running a macOS system tool (`finish`).
/// The non-blocking poll loop still drains to EOF so a noisy tool never deadlocks on a full pipe.
// macOS production installer drains tool pipes with this cap; Unix test builds also exercise `finish`.
#[cfg(any(target_os = "macos", all(test, unix)))]
const PIPE_CAP: usize = 64 * 1024;

/// The release's one disk image, for both architectures.
pub(super) fn asset(version: &str) -> String {
    format!("nightjar-desktop-{version}-macos-universal.dmg")
}

/// The version in a disk image's name: the bundle inside has to be that one.
#[cfg(any(target_os = "macos", test))]
fn asset_version(name: &str) -> Option<&str> {
    name.strip_prefix("nightjar-desktop-")?
        .strip_suffix("-macos-universal.dmg")
        .filter(|v| !v.is_empty())
}

/// A bundle to replace only when this program is `<name>.app/Contents/MacOS/<program>` at an
/// absolute path and `replaceable` says this user can swap that bundle. Every other Mac copy
/// keeps the link.
pub(super) fn copy(exe: &Path, replaceable: impl Fn(&Path) -> bool) -> CopyKind {
    let exe = exe.canonicalize().unwrap_or_else(|_| exe.to_path_buf());
    match bundle_of(&exe) {
        Some(bundle) if bundle.is_absolute() && !translocated(bundle) && replaceable(bundle) => {
            CopyKind::MacApp(bundle.to_path_buf())
        }
        _ => CopyKind::Sideloaded("macos"),
    }
}

fn bundle_of(exe: &Path) -> Option<&Path> {
    let bundle = exe
        .parent()
        .filter(|folder| folder.ends_with("Contents/MacOS"))?
        .parent()?
        .parent()?;
    bundle
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        .then_some(bundle)
}

/// Gatekeeper runs a downloaded app that was never moved by hand from a read-only copy at a random
/// path: that path is not where the app is.
pub(crate) fn translocated(bundle: &Path) -> bool {
    bundle
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
}

/// Whether `path` is a real directory (not a symlink to one).
#[cfg(any(target_os = "macos", test))]
fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Ensures a path passed to `hdiutil` cannot be parsed as an option flag (`-foo`): absolute paths
/// begin with `/`, and relative paths are prefixed with `./`.
#[cfg(any(target_os = "macos", test))]
fn hdiutil_path(path: &Path) -> PathBuf {
    if path.is_absolute() || path.starts_with(".") {
        path.to_path_buf()
    } else {
        Path::new(".").join(path)
    }
}

/// Whether a `proc_pidpath` executable path belongs to a Nightjar binary.
#[cfg(any(target_os = "macos", test))]
fn is_nightjar_path(path: &[u8]) -> bool {
    path.ends_with(b"/nightjar")
}

/// Creates a staging or mount directory accessible only to this user (`0o700`).
#[cfg(target_os = "macos")]
fn create_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// Whether this user can swap `bundle` for another: `bundle` is an absolute path, its folder takes
/// new entries for our effective UID (not a mounted disk image; /Applications only for an
/// administrator), and the bundle is this user's own real directory, so its files can be removed
/// afterwards.
#[cfg(target_os = "macos")]
pub(super) fn replaceable(bundle: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    if !bundle.is_absolute() {
        return false;
    }
    let Some(folder) = bundle
        .parent()
        .and_then(|folder| CString::new(folder.as_os_str().as_bytes()).ok())
    else {
        return false;
    };
    // SAFETY: a NUL-terminated path that outlives the call, and `geteuid` takes nothing and cannot fail.
    let (writable, me) = unsafe {
        (
            libc::faccessat(
                libc::AT_FDCWD,
                folder.as_ptr(),
                libc::W_OK,
                libc::AT_EACCESS,
            ) == 0,
            libc::geteuid(),
        )
    };
    writable
        && std::fs::symlink_metadata(bundle).is_ok_and(|meta| meta.is_dir() && meta.uid() == me)
}

/// Only a Mac has bundles to replace.
#[cfg(not(target_os = "macos"))]
pub(super) fn replaceable(_: &Path) -> bool {
    false
}

/// The hidden folder beside `bundle` that one download's update works in: on the bundle's
/// volume, so the swap is atomic (`RENAME_SWAP`) or two renames, and named as the download, which
/// `remove_stale` knows. In it the new bundle is `new` and the replaced one `old`, without `.app`,
/// so nothing lists a second Nightjar.
#[cfg(target_os = "macos")]
fn work_dir(part: &Path, bundle: &Path) -> Option<PathBuf> {
    bundle
        .parent()
        .zip(part.file_stem())
        .map(|(folder, name)| folder.join(name))
}

/// On the download's thread, once the disk image `part` is verified: copies its bundle beside
/// `bundle` and checks it. Afterwards the copy waits for `install`, or nothing of this attempt is
/// left, the image included.
#[cfg(target_os = "macos")]
pub(super) fn prepare(
    part: &Path,
    asset: &Asset,
    bundle: &Path,
    cancel: &AtomicBool,
) -> Result<(), Failure> {
    let mut work_created = false;
    let prepared = match stage(part, &asset.name, bundle, cancel, &mut work_created) {
        _ if cancel.load(Ordering::SeqCst) => Err(Failure::Cancelled),
        Ok(()) => Ok(()),
        Err(why) => Err(Failure::Apply(why)),
    };
    if prepared.is_err() {
        if work_created {
            discard(part, bundle);
        } else {
            let _ = std::fs::remove_file(part);
        }
    }
    prepared
}

#[cfg(target_os = "macos")]
fn stage(
    part: &Path,
    asset_name: &str,
    bundle: &Path,
    cancel: &AtomicBool,
    work_created: &mut bool,
) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    let version = asset_version(asset_name)
        .ok_or_else(|| format!("{asset_name} is not Nightjar's disk image"))?;
    let work = work_dir(part, bundle).ok_or("no folder beside the app")?;
    create_private_dir(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    *work_created = true;
    // Mounted beside the download, in the user's own folder.
    extract(
        part,
        &part.with_extension("mount"),
        &work.join("new"),
        cancel,
    )
    .and_then(|()| check(&work.join("new"), version, Some(cancel)))
}

/// Removes what an attempt made: the image and the folder beside the bundle. Not that folder
/// while the old bundle is stuck in it, after a swap that could not be undone, and never follows
/// a symlink.
#[cfg(target_os = "macos")]
fn discard(part: &Path, bundle: &Path) {
    let _ = std::fs::remove_file(part);
    if let Some(work) = work_dir(part, bundle).filter(|work| {
        is_real_dir(work)
            && matches!(
                std::fs::symlink_metadata(work.join("old")),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            )
    }) && let Err(e) = std::fs::remove_dir_all(&work)
    {
        eprintln!("nightjar: update: leftover {}: {e}", work.display());
    }
}

/// Puts the bundle `prepare` made of the download `part` in `bundle`'s place and opens it. Ok
/// means the new version is starting and this one should exit. A swap that fails leaves `bundle`
/// as it was.
#[cfg(target_os = "macos")]
pub(super) fn install(part: &Path, bundle: &Path) -> Result<(), Failure> {
    if !bundle.is_absolute() {
        discard(part, bundle);
        return Err(Failure::Apply("bundle path is not absolute".into()));
    }
    let swapped = work_dir(part, bundle)
        .ok_or_else(|| "no folder beside the app".to_owned())
        .and_then(|work| swap(&work.join("new"), bundle, &work.join("old")));
    // The image goes either way; after a failure the copy does too.
    if swapped.is_ok() {
        let _ = std::fs::remove_file(part);
    } else {
        discard(part, bundle);
    }
    swapped.map_err(Failure::Apply)?;
    // `open`, not the program itself: the new version starts as an app of its own and not as this
    // one's child. -n because this one, which is still running, is the same app to macOS.
    let mut arguments = vec![
        "-n".to_owned(),
        bundle.to_string_lossy().into_owned(),
        "--args".to_owned(),
    ];
    arguments.extend(super::restart_arguments());
    super::start_watched(Path::new("/usr/bin/open"), &arguments, OPEN_WATCH, || false)
        .map_err(Failure::Restart)
}

/// Returns whether `folder` sits on a different device than its parent (i.e. is a mountpoint), or
/// `None` if either `lstat` fails so callers can fail closed.
#[cfg(target_os = "macos")]
fn is_mountpoint(folder: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let parent = folder.parent()?;
    let device = |path: &Path| std::fs::symlink_metadata(path).map(|data| data.dev()).ok();
    let (Some(child_dev), Some(parent_dev)) = (device(folder), device(parent)) else {
        return None;
    };
    Some(child_dev != parent_dev)
}

/// Whether nothing is mounted at `folder`, one of this user's leftovers, so that it can be judged
/// and removed as any other. A disk image is still mounted there when its Nightjar ended in the
/// seconds between mounting and unmounting it (it was quit, stopped or crashed during an update):
/// nothing else unmounts it before the Mac restarts, and it is unmounted here. One whose Nightjar
/// is still running is in use and stays. Fails closed on metadata errors and only detaches
/// `.mount` directories.
#[cfg(target_os = "macos")]
pub(super) fn unmounted(folder: &Path) -> bool {
    let Some(mounted) = is_mountpoint(folder) else {
        return false;
    };
    if !mounted {
        return true;
    }
    if folder.extension() != Some(OsStr::new("mount")) {
        return false;
    }
    if maker(folder).is_none_or(running) {
        return false;
    }
    let mount_arg = hdiutil_path(folder);
    run(
        Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&mount_arg),
        None,
    )
    .map_err(|e| eprintln!("nightjar: update: leftover {}: {e}", folder.display()))
    .is_ok()
}

/// The process that named `folder`: a download and what is made of it are `<prefix><pid>-<count>`.
/// None for a name that is not one of those, which is nothing of ours to unmount.
#[cfg(target_os = "macos")]
fn maker(folder: &Path) -> Option<libc::pid_t> {
    folder
        .file_name()?
        .to_str()?
        .strip_prefix(super::PART_PREFIX)?
        .split('-')
        .next()?
        .parse()
        .ok()
        .filter(|pid| *pid > 0)
}

#[cfg(target_os = "macos")]
fn running(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 sends nothing: it only asks whether a process owned by us is there.
    // Another user's process (`EPERM`) cannot own our `.mount` in our private update folder.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buf` is valid for `buf.len()` writable bytes; `proc_pidpath` returns the written
    // byte count (<= buffersize) on success or <= 0 on error.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if len <= 0 {
        return true;
    }
    let path = &buf[..(len as usize).min(buf.len())];
    let path = path.split(|&b| b == 0).next().unwrap_or(path);
    if is_nightjar_path(path) {
        return true;
    }
    #[cfg(test)]
    if pid as u32 == std::process::id() {
        // Under `cargo test`, the test runner binary is `.../deps/nightjar-<hash>`.
        return true;
    }
    false
}

/// Unmounts `mount`, retrying with `-force` if needed. Never cancelled so cleanup always finishes.
#[cfg(target_os = "macos")]
fn detach_mount(mount: &Path) {
    let mount_arg = hdiutil_path(mount);
    let detach = |force: &[&str]| {
        run(
            Command::new("/usr/bin/hdiutil")
                .arg("detach")
                .args(force)
                .arg(&mount_arg),
            None,
        )
    };
    if let Err(e) = detach(&[]).or_else(|_| detach(&["-force"])) {
        eprintln!("nightjar: update: the disk image stays mounted: {e}");
    }
}

/// Mounts `image` at `mount`. A Mac whose disk service is busy refuses with "Resource temporarily
/// unavailable" and takes the same image a moment later, so only that answer is tried again.
#[cfg(target_os = "macos")]
fn attach(image: &Path, mount: &Path, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let mut left = 4;
    loop {
        let attached = run(
            Command::new("/usr/bin/hdiutil")
                .args([
                    "attach",
                    "-nobrowse",
                    "-readonly",
                    "-noautoopen",
                    "-mountpoint",
                ])
                .arg(hdiutil_path(mount))
                .arg(hdiutil_path(image)),
            cancel,
        );
        left -= 1;
        match attached {
            Err(e) if left > 0 && e.contains("temporarily unavailable") => {
                std::thread::sleep(Duration::from_secs(1));
            }
            attached => return attached,
        }
    }
}

/// Copies the image's bundle to `new`. The image is mounted at `mount`, where Finder does not show
/// it, and unmounted again whatever came of the copy (including if `hdiutil attach` timed out or
/// errored after mounting).
#[cfg(target_os = "macos")]
fn extract(image: &Path, mount: &Path, new: &Path, cancel: &AtomicBool) -> Result<(), String> {
    create_private_dir(mount).map_err(|e| format!("{}: {e}", mount.display()))?;
    let copied = match attach(image, mount, Some(cancel)) {
        Ok(()) => {
            let source = mount.join(IMAGE_APP);
            let result = if is_real_dir(&source) {
                run(
                    Command::new("/usr/bin/ditto")
                        .arg("--")
                        .arg(&source)
                        .arg(new),
                    Some(cancel),
                )
            } else {
                Err(format!("the disk image holds no {IMAGE_APP} directory"))
            };
            detach_mount(mount);
            result
        }
        Err(e) => {
            if is_mountpoint(mount) != Some(false) {
                detach_mount(mount);
            }
            Err(e)
        }
    };
    let _ = std::fs::remove_dir(mount);
    copied
}

/// Whether the copied bundle is Nightjar, the version the release named, and whole. Its seal is
/// ad hoc: it says that nothing in the bundle changed since it was signed, not who signed it.
#[cfg(target_os = "macos")]
fn check(new: &Path, version: &str, cancel: Option<&AtomicBool>) -> Result<(), String> {
    let plist = new.join("Contents/Info.plist");
    let read = |key: &str| {
        finish(
            Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-", "--"])
                .arg(&plist)
                .stdout(Stdio::piped()),
            TOOL_PATIENCE,
            cancel,
        )
    };
    let (id, found) = (
        read("CFBundleIdentifier")?,
        read("CFBundleShortVersionString")?,
    );
    if id != BUNDLE_ID || found != version {
        return Err(format!(
            "the disk image holds {id} {found}, not Nightjar {version}"
        ));
    }
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "--"])
            .arg(new),
        cancel,
    )
}

/// Runs one of the system's tools to its end, whatever it prints.
#[cfg(target_os = "macos")]
fn run(command: &mut Command, cancel: Option<&AtomicBool>) -> Result<(), String> {
    finish(command.stdout(Stdio::null()), TOOL_PATIENCE, cancel).map(drop)
}

/// Sets `O_NONBLOCK` on a child pipe descriptor so the poll loop never stalls on pipe reads.
// macOS production installer drains child pipes via POSIX non-blocking I/O; Unix tests verify it.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn set_nonblocking(fd: libc::c_int) {
    // SAFETY: `fd` is an open pipe descriptor owned by `finish`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags >= 0 {
        // SAFETY: `fd` is open and `flags | O_NONBLOCK` is a valid `F_SETFL` mask.
        let _ = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    }
}

/// Appends `data` into `kept` with a 64 KiB cap (`keep_tail` retains the final bytes for stderr).
// macOS production installer caps captured tool output; Unix tests verify the cap logic.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn append_capped(kept: &mut Vec<u8>, data: &[u8], keep_tail: bool) {
    if keep_tail {
        if data.len() >= PIPE_CAP {
            kept.clear();
            kept.extend_from_slice(&data[data.len() - PIPE_CAP..]);
        } else {
            let total = kept.len() + data.len();
            if total > PIPE_CAP {
                kept.drain(..total - PIPE_CAP);
            }
            kept.extend_from_slice(data);
        }
    } else if kept.len() < PIPE_CAP {
        let take = (PIPE_CAP - kept.len()).min(data.len());
        kept.extend_from_slice(&data[..take]);
    }
}

/// Drains all currently buffered bytes from a non-blocking pipe `fd`.
/// Returns `true` when the pipe reached EOF or an unrecoverable error (caller should close it).
// macOS production installer drains pipes without background reader threads; Unix tests verify it.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn drain_nonblocking_fd(fd: libc::c_int, kept: &mut Vec<u8>, keep_tail: bool) -> bool {
    let mut chunk = [0u8; 4096];
    loop {
        // SAFETY: `fd` is an open non-blocking pipe owned by `finish` and `chunk` is writable.
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n > 0 {
            append_capped(kept, &chunk[..n as usize], keep_tail);
        } else if n == 0 {
            return true;
        } else {
            match std::io::Error::last_os_error().kind() {
                std::io::ErrorKind::Interrupted => continue,
                std::io::ErrorKind::WouldBlock => return false,
                _ => return true,
            }
        }
    }
}

/// Polls active child stdout/stderr pipes for up to `timeout_ms` and drains any ready bytes.
// macOS production installer uses `libc::poll` to drain stdout/stderr concurrently; Unix tests verify it.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn poll_and_drain_pipes(
    out_pipe: &mut Option<std::process::ChildStdout>,
    err_pipe: &mut Option<std::process::ChildStderr>,
    out_buf: &mut Vec<u8>,
    err_buf: &mut Vec<u8>,
    timeout_ms: libc::c_int,
) {
    use std::os::unix::io::AsRawFd;

    let mut pfds = [
        libc::pollfd {
            fd: -1,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: -1,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let mut out_slot = None;
    let mut err_slot = None;
    let mut nfds: libc::nfds_t = 0;
    if let Some(p) = out_pipe.as_ref() {
        out_slot = Some(nfds as usize);
        pfds[nfds as usize].fd = p.as_raw_fd();
        nfds += 1;
    }
    if let Some(p) = err_pipe.as_ref() {
        err_slot = Some(nfds as usize);
        pfds[nfds as usize].fd = p.as_raw_fd();
        nfds += 1;
    }
    if nfds == 0 {
        if timeout_ms > 0 {
            std::thread::sleep(Duration::from_millis(timeout_ms as u64));
        }
        return;
    }
    // SAFETY: `pfds` holds `nfds` valid live file descriptors owned by `out_pipe`/`err_pipe`.
    let ready = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
    if ready <= 0 {
        return;
    }
    let ready_mask = libc::POLLIN | libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
    if let Some(slot) = out_slot
        && (pfds[slot].revents & ready_mask) != 0
        && drain_nonblocking_fd(pfds[slot].fd, out_buf, false)
    {
        *out_pipe = None;
    }
    if let Some(slot) = err_slot
        && (pfds[slot].revents & ready_mask) != 0
        && drain_nonblocking_fd(pfds[slot].fd, err_buf, true)
    {
        *err_pipe = None;
    }
}

/// Terminates the child AND any grandchildren in its isolated process group cleanly.
// macOS production installer isolates tool process groups so cancel/timeout reaps grandchildren.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn kill_process_group(child: &mut std::process::Child) {
    let pid = child.id() as libc::pid_t;
    if pid > 0 {
        // SAFETY: `child` was spawned with `process_group(0)`, so `-pid` targets only its
        // isolated process group and never Nightjar's own process group.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs one of the system's tools to its end, or stops it after `patience` or when `cancel` is
/// set, draining stdout and stderr concurrently on the calling thread via non-blocking `poll`
/// with a 64 KiB cap so verbose output never deadlocks on full OS pipes and cancel/timeout
/// terminates the entire child process group without leaking detached reader threads. A failure
/// is the last line of its errors: on macOS 27 hdiutil first warns that `diskutil image` replaces
/// it, which macOS 13 does not have.
// macOS production installer runs tools via POSIX `process_group` + `poll`; Unix tests verify it.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn finish(
    command: &mut Command,
    patience: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    use std::os::unix::io::AsRawFd;
    use std::os::unix::process::CommandExt;

    let name = Path::new(command.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err(format!("{name}: cancelled"));
    }
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{name}: {e}"))?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    if let Some(p) = out_pipe.as_ref() {
        set_nonblocking(p.as_raw_fd());
    }
    if let Some(p) = err_pipe.as_ref() {
        set_nonblocking(p.as_raw_fd());
    }
    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let started = Instant::now();
    let status = loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            kill_process_group(&mut child);
            drop(out_pipe);
            drop(err_pipe);
            return Err(format!("{name}: cancelled"));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let elapsed = started.elapsed();
                if elapsed >= patience {
                    kill_process_group(&mut child);
                    drop(out_pipe);
                    drop(err_pipe);
                    return Err(format!("{name}: no answer in {} s", patience.as_secs()));
                }
                let remaining_ms =
                    patience.saturating_sub(elapsed).as_millis().clamp(1, 10) as libc::c_int;
                poll_and_drain_pipes(
                    &mut out_pipe,
                    &mut err_pipe,
                    &mut out_buf,
                    &mut err_buf,
                    remaining_ms,
                );
            }
            Err(e) => {
                kill_process_group(&mut child);
                drop(out_pipe);
                drop(err_pipe);
                return Err(format!("{name}: {e}"));
            }
        }
    };
    // Drain any already-buffered bytes left in the kernel pipe buffers after child exit without
    // ever blocking if an escaped grandchild kept a write descriptor open.
    if let Some(p) = out_pipe.as_ref() {
        let _ = drain_nonblocking_fd(p.as_raw_fd(), &mut out_buf, false);
    }
    if let Some(p) = err_pipe.as_ref() {
        let _ = drain_nonblocking_fd(p.as_raw_fd(), &mut err_buf, true);
    }
    drop(out_pipe);
    drop(err_pipe);

    let printed = String::from_utf8_lossy(&out_buf).into_owned();
    let errors = String::from_utf8_lossy(&err_buf).into_owned();
    if status.success() {
        return Ok(printed.trim().to_owned());
    }
    let why = errors
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map_or_else(|| status.to_string(), str::to_owned);
    Err(if why.starts_with(&name) {
        why
    } else {
        format!("{name}: {why}")
    })
}

/// Atomically exchanges `new` and `bundle` on macOS using `renamex_np(..., RENAME_SWAP)`.
#[cfg(target_os = "macos")]
fn atomic_swap_paths(new: &Path, bundle: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c_new = CString::new(new.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL byte")
    })?;
    let c_bundle = CString::new(bundle.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains NUL byte")
    })?;
    // SAFETY: both pointers are valid NUL-terminated C strings that outlive the call.
    if unsafe { libc::renamex_np(c_new.as_ptr(), c_bundle.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Puts `new` in `bundle`'s place and leaves the bundle that was there at `old`. A failure leaves
/// `bundle` as it was. On macOS prefers atomic `RENAME_SWAP`, falling back to two renames only on
/// `ENOTSUP`.
#[cfg(any(target_os = "macos", test))]
fn swap(new: &Path, bundle: &Path, old: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", bundle.display());
    if !is_real_dir(new) {
        return Err(failed(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "staged bundle is not a directory",
        )));
    }
    #[cfg(target_os = "macos")]
    match atomic_swap_paths(new, bundle) {
        Ok(()) => {
            if let Err(e) = std::fs::rename(new, old) {
                // `bundle` already holds the verified new app atomically; leave `work/new`
                // untouched so the running old binary keeps its resources until relaunch and
                // `remove_stale` cleans `work` on the next launch.
                eprintln!(
                    "nightjar: update: swapped {}, could not rename {} to {}: {e}",
                    bundle.display(),
                    new.display(),
                    old.display()
                );
            }
            return Ok(());
        }
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {
            // Filesystem lacks RENAME_SWAP; fall back to two renames below.
        }
        Err(e) => return Err(failed(e)),
    }
    std::fs::rename(bundle, old).map_err(failed)?;
    std::fs::rename(new, bundle).map_err(|e| {
        // Back where it was: Nightjar is running from it.
        if let Err(back) = std::fs::rename(old, bundle) {
            eprintln!(
                "nightjar: update: {} is left at {}: {back}",
                bundle.display(),
                old.display()
            );
        }
        failed(e)
    })
}

#[cfg(test)]
mod tests;
