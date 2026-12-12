//! The helper's files and what an administrator's password changes about them: installing the
//! helper where only root writes and telling launchd of it, approving a device for a user, and
//! removing all of it again. Each runs as root, from macOS's administrator prompt.
//!
//! Three files: the helper itself ([`super::INSTALLED`]), a copy whose bytes are written anew
//! so that nothing of the downloaded bundle's quarantine comes with it; the property list that
//! has launchd listen on the helper's socket and start the helper for each connection
//! ([`super::PLIST`]), written here for the same reason (macOS 27's launchd loads no
//! quarantined one); and the list of approved devices ([`super::APPROVED`]), one `<user id>
//! <vendor:product>` a line, which the helper believes only while root alone can write it.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{ids_text, parse_ids, APPROVED, INSTALLED, LABEL, NOT_LOADED, PLIST, SOCKET};

/// What the approved list starts with, for whoever opens it.
const APPROVED_HEAD: &str = "# The USB devices Nightjar's helper takes from macOS without asking, by user id and\n# vendor:product. An administrator approved each; Nightjar's stream controls remove them all.\n";
/// How often launchd is asked again to take the helper, and how long apart: it refuses while
/// the job it had is still on its way out.
const LOAD_TRIES: u32 = 40;
const LOAD_WAIT: Duration = Duration::from_millis(250);

/// How long a helper that has a device may take to give it back once it is told to end, and
/// how often the removal looks whether it has.
const LET_GO: Duration = Duration::from_secs(5);
const LET_GO_LOOK: Duration = Duration::from_millis(50);

/// The program process `pid` runs, None when it has ended or may not be asked about.
fn program_of(pid: libc::pid_t) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: proc_pidpath writes at most the length it is given into the buffer of that
    // length, and returns how much it wrote, 0 or less when it wrote nothing.
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    usize::try_from(length).ok().filter(|&length| length > 0).and_then(|length| path.get(..length)).map(|path| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
}

/// Every process there is now.
fn processes() -> Vec<libc::pid_t> {
    let mut pids: Vec<libc::pid_t> = vec![0; 4096];
    loop {
        let Ok(bytes) = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())) else { return Vec::new() };
        // SAFETY: proc_listallpids writes at most `bytes` bytes into the buffer of that size,
        // and returns how many process ids it wrote, less than 0 when it failed.
        let listed = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        let Ok(listed) = usize::try_from(listed) else { return Vec::new() };
        // A full buffer may have left some out.
        if listed < pids.len() {
            pids.truncate(listed);
            return pids;
        }
        pids.resize(pids.len() * 2, 0);
    }
}

/// Where the helper's files are and who owns them.
pub struct Layout {
    helper: PathBuf,
    plist: PathBuf,
    approved: PathBuf,
    socket: PathBuf,
    /// Who owns the files, and must own the approved list alone for it to count: root.
    owner: u32,
    /// Whether launchd is told of what changed.
    launchd: bool,
}

impl Layout {
    /// The Mac's own: root's files, which launchd loads.
    pub fn system() -> Self {
        Self { helper: INSTALLED.into(), plist: PLIST.into(), approved: APPROVED.into(), socket: SOCKET.into(), owner: 0, launchd: true }
    }

    /// The same files under `root` as the user who runs this owns them, with launchd told
    /// nothing: for checks that run without root.
    pub fn under(root: &Path) -> Self {
        let at = |path: &str| root.join(path.trim_start_matches('/'));
        // SAFETY: geteuid has no preconditions and always succeeds.
        let owner = unsafe { libc::geteuid() };
        Self { helper: at(INSTALLED), plist: at(PLIST), approved: at(APPROVED), socket: at(SOCKET), owner, launchd: false }
    }

    /// Whether a helper is installed, of whichever version.
    pub fn installed(&self) -> bool {
        self.helper.is_file() || self.plist.is_file() || self.approved.is_file()
    }

    /// Only run an installed copy or locate its processes when the file and
    /// its directory are still protected. A partial install can be removed
    /// using the bundled copy.
    pub fn trusted_helper(&self) -> bool {
        self.helper.parent().is_some_and(|directory| self.owned_directory(directory))
            && self.owned_file(&self.helper)
    }

    /// The property list: launchd listens on the socket, which any user may connect to (the
    /// helper looks up who did), and starts one helper for each connection with the connection
    /// as its stdin, at an app's priority, since a controller's input goes through it.
    pub fn plist(&self) -> String {
        let text = |path: &Path| path.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>serve</string>
	</array>
	<key>Sockets</key>
	<dict>
		<key>Listeners</key>
		<dict>
			<key>SockPathName</key>
			<string>{}</string>
			<key>SockPathMode</key>
			<integer>438</integer>
		</dict>
	</dict>
	<key>inetdCompatibility</key>
	<dict>
		<key>Wait</key>
		<false/>
	</dict>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
            text(&self.helper),
            text(&self.socket)
        )
    }

    /// Makes `path` the owner's alone to write, with `mode`.
    fn own(&self, path: &Path, mode: u32) -> std::io::Result<()> {
        if self.owner == 0 { std::os::unix::fs::chown(path, Some(0), Some(0))?; }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }

    fn owned_file(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|found| {
            found.is_file() && found.nlink() == 1 && found.uid() == self.owner && found.mode() & 0o022 == 0
        })
    }

    fn owned_directory(&self, path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok_and(|found| {
            found.is_dir() && found.uid() == self.owner && found.mode() & 0o022 == 0
        })
    }

    /// Create missing directories. Never change ownership or permissions of
    /// an existing directory, or follow a link in its place.
    fn check_directory(&self, directory: &Path, create: bool) -> Result<(), String> {
        if create {
            std::fs::DirBuilder::new().recursive(true).mode(0o755).create(directory)
                .map_err(|e| format!("{} could not be created: {e}", directory.display()))?;
        } else if std::fs::symlink_metadata(directory).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(());
        }
        if !self.owned_directory(directory) {
            return Err(format!("{} is not a protected directory", directory.display()));
        }
        Ok(())
    }

    /// Writes `bytes` as a new file that takes `path`'s place at once, so that a helper being
    /// started is the old one or the new one. A directory that is missing is made the owner's.
    fn write(&self, path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("{} could not be written: {e}", path.display());
        let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else { return Err(format!("{} is no file's path", path.display())) };
        self.check_directory(directory, true)?;
        let staged = directory.join(format!(".{}.{}", name.to_string_lossy(), std::process::id()));
        let _ = std::fs::remove_file(&staged);
        let written = (|| {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&staged)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            self.own(&staged, mode)?;
            std::fs::rename(&staged, path)
        })();
        if written.is_err() { let _ = std::fs::remove_file(&staged); }
        written.map_err(failed)
    }

    /// The approved devices, by user id. Nothing when anyone but the owner could have written
    /// the list or its directory.
    pub fn approved(&self) -> Vec<(u32, (u16, u16))> {
        if !self.approved.parent().is_some_and(|directory| self.owned_directory(directory)) || !self.owned_file(&self.approved) { return Vec::new(); }
        let Ok(list) = std::fs::read_to_string(&self.approved) else { return Vec::new() };
        let entry = |line: &str| {
            let (uid, ids) = line.trim().split_once(' ')?;
            Some((uid.parse().ok()?, parse_ids(ids)?))
        };
        list.lines().filter(|line| !line.starts_with('#')).filter_map(entry).collect()
    }

    /// Whether an administrator approved the device `ids` for the user `uid`.
    pub fn allows(&self, uid: u32, ids: (u16, u16)) -> bool {
        self.approved().contains(&(uid, ids))
    }

    /// Approves the device `ids` for the user `uid`: the helper takes it for that user from now
    /// on. A list anyone else could have written starts over.
    pub fn approve(&self, uid: u32, ids: (u16, u16)) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("{} could not be written: {e}", self.approved.display());
        let Some(directory) = self.approved.parent() else { return Err(format!("{} is no file's path", self.approved.display())) };
        self.check_directory(directory, true)?;
        if !self.owned_file(&self.approved) {
            match std::fs::remove_file(&self.approved) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
                _ => {}
            }
        }
        if self.allows(uid, ids) { return Ok(()); }
        // One line appended in one write: two prompts answered at once lose neither's device.
        let mut list = std::fs::OpenOptions::new().append(true).create(true).mode(0o644)
            .custom_flags(libc::O_NOFOLLOW).open(&self.approved).map_err(failed)?;
        let head = if list.metadata().map_err(failed)?.len() == 0 { APPROVED_HEAD } else { "" };
        list.write_all(format!("{head}{uid} {}\n", ids_text(ids)).as_bytes()).and_then(|()| list.sync_all()).map_err(failed)?;
        self.own(&self.approved, 0o644).map_err(failed)
    }

    /// Installs `program` as the helper, tells launchd of it and approves the device `ids` for
    /// the user `uid`. A helper that was installed before is replaced. launchd starts the one
    /// that is there for each connection, so it is told again only of a property list that
    /// changed, or when it does not listen: a helper that holds a device is left to it
    /// otherwise, and lets go of it when launchd takes the helper anew.
    pub fn install(&self, program: &Path, uid: u32, ids: (u16, u16)) -> Result<(), String> {
        let helper = std::fs::read(program).map_err(|e| format!("{} could not be read: {e}", program.display()))?;
        self.write(&self.helper, &helper, 0o755)?;
        let plist = self.plist();
        let told = self.plist.parent().is_some_and(|directory| self.owned_directory(directory))
            && self.owned_file(&self.plist) && std::fs::read(&self.plist).is_ok_and(|had| had == plist.as_bytes());
        if !told { self.write(&self.plist, plist.as_bytes(), 0o644)?; }
        self.approve(uid, ids)?;
        if self.launchd && !(told && self.listening()) { self.load()?; }
        Ok(())
    }

    /// Whether launchd listens on the helper's socket. The helper it starts for this hears
    /// nothing and ends.
    fn listening(&self) -> bool {
        UnixStream::connect(&self.socket).is_ok()
    }

    /// Has launchd take the helper as its property list now describes it.
    fn load(&self) -> Result<(), String> {
        let service = format!("system/{LABEL}");
        // It may have been switched off with launchctl, which an administrator just undid by
        // installing it; and launchd may not have it yet, which makes the bootout fail. One
        // switched off in System Settings' Login Items is not installed over: Nightjar asks
        // for no password then, since launchd would take it again with the switch still off
        // (macOS 27.2).
        let _ = launchctl(&["enable", &service]);
        let _ = launchctl(&["bootout", &service]);
        let plist = self.plist.to_string_lossy();
        let mut refused = String::new();
        for _ in 0..LOAD_TRIES {
            match launchctl(&["bootstrap", "system", &plist]) {
                Ok(()) => return Ok(()),
                Err(why) => refused = why,
            }
            std::thread::sleep(LOAD_WAIT);
        }
        Err(format!("{NOT_LOADED}: {refused}"))
    }

    /// The helpers that are serving a device now: every process but this one that runs the
    /// installed helper, which only launchd starts, one for a connection.
    fn serving(&self) -> Vec<libc::pid_t> {
        if !self.trusted_helper() { return Vec::new(); }
        let Ok(helper) = std::fs::canonicalize(&self.helper) else { return Vec::new() };
        // SAFETY: getpid has no preconditions and always succeeds.
        let this = unsafe { libc::getpid() };
        processes().into_iter().filter(|&pid| pid > 0 && pid != this && program_of(pid).is_some_and(|program| program == helper)).collect()
    }

    /// Tells every helper that is serving a device to end, which gives its device back to
    /// macOS's driver first, and waits until each has. launchd ends none of them when their
    /// job goes: macOS 27.2 left one serving its device, its own files removed.
    fn end_serving(&self) -> Result<(), String> {
        let serving = self.serving();
        for pid in &serving {
            // SAFETY: kill only sends a signal, here to a process that runs the helper,
            // which ends its serving on it.
            unsafe { libc::kill(*pid, libc::SIGTERM) };
        }
        let by = Instant::now() + LET_GO;
        loop {
            let still = self.serving();
            if still.is_empty() { return Ok(()); }
            if Instant::now() >= by { return Err(format!("a helper that has a device did not end (process {still:?})")); }
            std::thread::sleep(LET_GO_LOOK);
        }
    }

    /// Removes the helper, what tells launchd of it and every approval. A helper that holds a
    /// device lets go of it first.
    pub fn remove(&self) -> Result<(), String> {
        for path in [&self.plist, &self.helper, &self.approved] {
            if let Some(directory) = path.parent() { self.check_directory(directory, false)?; }
        }
        if self.launchd {
            let service = format!("system/{LABEL}");
            // A disabled or partly removed helper may already be unloaded.
            // If launchd still has the job, leave its files for a retry.
            if let Err(why) = launchctl(&["bootout", &service])
                && launchctl(&["print", &service]).is_ok()
            {
                return Err(why);
            }
        }
        let mut kept = Vec::new();
        // Keep the installed file on a timeout so removal can be retried.
        self.end_serving()?;
        for path in [&self.plist, &self.helper, &self.approved] {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => kept.push(format!("{} could not be removed: {e}", path.display())),
                _ => {}
            }
        }
        // Its directory goes when nothing else is in it.
        if let Some(directory) = self.approved.parent() { let _ = std::fs::remove_dir(directory); }
        if kept.is_empty() { Ok(()) } else { Err(kept.join("; ")) }
    }
}

/// Runs launchctl with `args`; what it said when it failed.
fn launchctl(args: &[&str]) -> Result<(), String> {
    let output = Command::new("/bin/launchctl").args(args).stdin(Stdio::null()).output().map_err(|e| format!("launchctl could not be started: {e}"))?;
    if output.status.success() { return Ok(()); }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said.lines().map(str::trim).find(|line| !line.is_empty()).map_or_else(|| format!("launchctl {} failed ({})", args[0], output.status), str::to_owned))
}
