//! Hands a link to the Nightjar that is already open.
//!
//! The system starts a new Nightjar for every link it opens. That one offers the link here first
//! and exits when an open window took it; with no window open it becomes the window itself. A
//! start without a link never asks, and a second window simply has no channel: more than one can
//! be open, as ever.
//!
//! The channel carries one link and a newline, answered by [`DELIVERED`]. It is local to this
//! user: a named pipe open to this user alone, refusing remote clients and with an owner the sender
//! checks, on Windows; a Unix socket in `XDG_RUNTIME_DIR` whose peer each side checks elsewhere. Every step has a
//! time limit, so neither side can hang the other. What arrives is only ever a link for
//! the window to ask about, or one to a game (`play_link`), and it is never written to the log.
//!
//! `control_channel` asks the open windows for their state over channels of the same kind.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use rubylight_protocol::pairing_uri::MAX_LEN;

use crate::hosts::Waker;

const DELIVERED: u8 = b'k';

/// The link waiting for the window: the newest one, so a page opening links in a loop cannot pile
/// up dialogs behind each other.
#[derive(Default)]
pub struct Inbox(Mutex<Option<String>>);

impl Inbox {
    pub fn put(&self, link: String) {
        // Command-line links on a Mac bypass SDL's check of the reserved page host.
        #[cfg(target_os = "macos")]
        if crate::apple_page_link::is_page_link(&link)
            && crate::apple_page_link::Destination::parse(&link).is_none()
        {
            return;
        }
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(link);
    }

    pub fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
    pub fn discard_if(&self, kind: impl Fn(&str) -> bool) {
        let mut waiting = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if waiting.as_deref().is_some_and(kind) {
            *waiting = None;
        }
    }

    /// Whether the link that waits is one `kind` says yes to.
    pub fn waits_with(&self, kind: impl Fn(&str) -> bool) -> bool {
        let waiting = self.0.lock().unwrap_or_else(|e| e.into_inner());
        waiting.as_deref().is_some_and(kind)
    }
}

/// Gives the link to the open Nightjar. False when none took it: this process opens the window.
pub fn send(link: &str) -> bool {
    os::address().is_some_and(|address| os::send_to(&address, link))
}

/// Starts taking links for this window. An error is no failure of the window: it means links
/// start their own window, because another one has the channel or there is none.
pub fn listen(inbox: Arc<Inbox>, wake: Waker) -> Result<(), String> {
    let address = os::address().ok_or("this system offers no private channel")?;
    os::listen_at(&address, inbox, wake)
}

/// What goes over the channel. A link the reader would refuse for its size or its line breaks
/// goes as an empty line, which the window refuses the same way.
fn wire(link: &str) -> Vec<u8> {
    let link = link.trim();
    let plain = link.len() <= MAX_LEN && !link.contains(['\r', '\n']);
    let mut out = Vec::with_capacity(link.len() + 1);
    if plain {
        out.extend_from_slice(link.as_bytes());
    }
    out.push(b'\n');
    out
}

/// The sender's side of one connection.
fn hand_over(conn: &mut (impl Read + Write), link: &str) -> bool {
    let mut answer = [0];
    conn.write_all(&wire(link)).is_ok()
        && conn.flush().is_ok()
        && conn.read_exact(&mut answer).is_ok()
        && answer[0] == DELIVERED
}

/// Reads one line, at most a link's length. None when the connection ended without one (a start
/// checking for this window); an empty text when what came cannot be a link.
fn receive(conn: &mut impl Read) -> Option<String> {
    let mut line = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        let count = match conn.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(count) => count,
        };
        if let Some(end) = chunk[..count].iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&chunk[..end]);
            let fits = line.len() <= MAX_LEN;
            return Some(
                String::from_utf8(line)
                    .ok()
                    .filter(|_| fits)
                    .unwrap_or_default(),
            );
        }
        line.extend_from_slice(&chunk[..count]);
        if line.len() > MAX_LEN {
            return Some(String::new());
        }
    }
}

/// The window's side of one connection.
fn serve(conn: &mut (impl Read + Write), inbox: &Inbox, wake: &Waker) {
    if let Some(link) = receive(conn) {
        inbox.put(link);
        wake();
        // A sender that is gone already opened its own window; nothing to tell it.
        let _ = conn.write_all(&[DELIVERED]).and_then(|()| conn.flush());
    }
}

/// `$XDG_RUNTIME_DIR/nightjar-link`. A Flatpak's own one is new for every start: it shares only
/// `app/<id>` in there between them.
#[cfg(any(target_os = "linux", test))]
fn socket_path(
    runtime_dir: Option<std::ffi::OsString>,
    flatpak_id: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    let mut path = std::path::PathBuf::from(runtime_dir.filter(|dir| !dir.is_empty())?);
    if let Some(id) = flatpak_id.filter(|id| !id.is_empty()) {
        path.push("app");
        path.push(id);
    }
    path.push("nightjar-link");
    Some(path)
}

/// A channel beside the link's, open to this user alone in the same way: `nightjar-ctl-<slot>`.
pub(crate) fn slot_address(slot: usize) -> Option<os::Address> {
    os::address().map(|link| os::beside(link, slot))
}

/// Why there is no connection to a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Missed {
    /// No window of this user listens there.
    Nobody,
    /// Something is there, and it let nobody in for as long as this waited.
    Busy,
}

fn thread(run: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name("link-channel".into())
        .spawn(run)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// A short private socket path fits macOS's 104-byte limit even with a long TMPDIR.
// Unlink it at test exit, including on panic, while process-wide listeners still exist.
#[cfg(all(test, unix))]
pub(crate) fn socket_folder() -> crate::tests::Folder {
    crate::tests::Folder::new_in(std::path::Path::new("/tmp"), "lc")
}

// Linux and macOS (unix): single-instance deep-link IPC over Unix domain sockets (iOS stub returns None).
#[cfg(unix)]
pub(crate) mod os {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    pub type Address = PathBuf;

    pub fn beside(link: PathBuf, slot: usize) -> PathBuf {
        link.with_file_name(format!("nightjar-ctl-{slot}"))
    }

    /// A sender that does not finish its one line in this time is dropped.
    const PATIENCE: Duration = Duration::from_secs(2);

    pub(super) fn current_euid() -> u32 {
        // SAFETY: no arguments, and it cannot fail.
        unsafe { libc::geteuid() }
    }

    /// Maximum Unix socket path length in bytes kept safely below macOS's
    /// 104-byte `sockaddr_un.sun_path` (`SUN_LEN`) limit.
    #[cfg(any(
        not(any(target_os = "linux", target_os = "ios", target_os = "tvos")),
        test
    ))]
    const MAX_UNIX_SOCKET_PATH_BYTES: usize = 100;

    /// Per-user socket path inside a private `0700` directory under `base`.
    #[cfg(any(
        not(any(target_os = "linux", target_os = "ios", target_os = "tvos")),
        test
    ))]
    pub(super) fn private_socket_path(base: &Path, uid: u32) -> PathBuf {
        base.join(format!("nightjar-link-{uid}"))
            .join("nightjar-link")
    }

    /// Short per-user socket path under `/tmp` used when the preferred path
    /// would exceed macOS's `SUN_LEN` budget; its parent directory still goes
    /// through `0700` + UID ownership checks.
    #[cfg(any(
        not(any(target_os = "linux", target_os = "ios", target_os = "tvos")),
        test
    ))]
    pub(super) fn short_private_socket_path(uid: u32) -> PathBuf {
        Path::new("/tmp").join(format!("nj-lc-{uid}")).join("s")
    }

    /// Preferred per-user socket path under `base`, falling back to
    /// `/tmp/nj-lc-<uid>/s` whenever the preferred path exceeds `SUN_LEN`.
    #[cfg(any(
        not(any(target_os = "linux", target_os = "ios", target_os = "tvos")),
        test
    ))]
    pub(super) fn bounded_private_socket_path(base: &Path, uid: u32) -> PathBuf {
        let preferred = private_socket_path(base, uid);
        if preferred.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_BYTES {
            preferred
        } else {
            short_private_socket_path(uid)
        }
    }

    fn require_private_parent() -> bool {
        cfg!(target_os = "macos")
            || (!cfg!(target_os = "linux")
                && std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|dir| dir.is_empty()))
    }

    fn verify_private_dir(dir: &Path, expected_uid: u32) -> Result<(), String> {
        let meta = std::fs::symlink_metadata(dir)
            .map_err(|e| format!("cannot inspect socket directory: {e}"))?;
        if !meta.file_type().is_dir() {
            return Err("socket directory is not a directory".into());
        }
        if meta.uid() != expected_uid {
            return Err("socket directory is not owned by this user".into());
        }
        if (meta.mode() & 0o077) != 0 {
            return Err("socket directory permissions are too broad".into());
        }
        Ok(())
    }

    pub(super) fn ensure_private_dir(dir: &Path, expected_uid: u32) -> Result<(), String> {
        match std::fs::DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("cannot create socket directory: {e}")),
        }
        verify_private_dir(dir, expected_uid)
    }

    struct BoundSocket {
        listener: UnixListener,
        path: PathBuf,
        dev: u64,
        ino: u64,
    }

    impl Drop for BoundSocket {
        fn drop(&mut self) {
            let same_inode = std::fs::symlink_metadata(&self.path)
                .is_ok_and(|meta| meta.dev() == self.dev && meta.ino() == self.ino);
            if same_inode {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn address() -> Option<PathBuf> {
        Some(bounded_private_socket_path(
            &std::env::temp_dir(),
            current_euid(),
        ))
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    pub fn address() -> Option<PathBuf> {
        None
    }

    #[cfg(target_os = "linux")]
    pub fn address() -> Option<PathBuf> {
        socket_path(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("FLATPAK_ID"),
        )
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )))]
    pub fn address() -> Option<PathBuf> {
        socket_path(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("FLATPAK_ID"),
        )
        .or_else(|| {
            Some(bounded_private_socket_path(
                &std::env::temp_dir(),
                current_euid(),
            ))
        })
    }

    /// The user at the other end, as the kernel knows it.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    fn peer_user(conn: &UnixStream) -> Option<u32> {
        let (mut uid, mut gid) = (0, 0);
        // getpeereid returns the effective credentials of the connected local peer.
        (unsafe { libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
    }

    #[cfg(target_os = "linux")]
    fn peer_user(conn: &UnixStream) -> Option<u32> {
        // SAFETY: a zeroed ucred is a valid one, and the call writes at most its size.
        unsafe {
            let mut peer: libc::ucred = std::mem::zeroed();
            let mut size = size_of::<libc::ucred>() as libc::socklen_t;
            let read = libc::getsockopt(
                conn.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut peer).cast(),
                &mut size,
            );
            (read == 0 && size as usize == size_of::<libc::ucred>()).then_some(peer.uid)
        }
    }

    /// Whether a connection is with this user. The socket's directory comes from the environment
    /// and need not be private, so another user could have made the socket to read the links.
    fn with_this_user(conn: &UnixStream) -> bool {
        same_user(peer_user(conn), current_euid())
    }

    fn same_user(peer: Option<u32>, me: u32) -> bool {
        peer == Some(me)
    }

    fn connect_with(path: &Path, require_private_dir: bool) -> Result<UnixStream, Missed> {
        if require_private_dir
            && !path
                .parent()
                .is_some_and(|parent| verify_private_dir(parent, current_euid()).is_ok())
        {
            return Err(Missed::Nobody);
        }
        let conn = UnixStream::connect(path).map_err(|e| match e.kind() {
            // No socket, or one left by a Nightjar that ended.
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Missed::Nobody,
            _ => Missed::Busy,
        })?;
        if !with_this_user(&conn) {
            return Err(Missed::Nobody);
        }
        conn.set_read_timeout(Some(PATIENCE))
            .and_then(|()| conn.set_write_timeout(Some(PATIENCE)))
            .map_err(|_| Missed::Busy)?;
        Ok(conn)
    }

    /// A connection to this user's window at `path`. One that talks to somebody else still takes
    /// it, and answers in turn.
    pub fn connect(path: &Path) -> Result<UnixStream, Missed> {
        connect_with(path, require_private_parent())
    }

    fn send_with(path: &Path, link: &str, require_private_dir: bool) -> bool {
        connect_with(path, require_private_dir).is_ok_and(|mut conn| hand_over(&mut conn, link))
    }

    pub fn send_to(path: &Path, link: &str) -> bool {
        send_with(path, link, require_private_parent())
    }

    fn bind_at(path: &Path, require_private_dir: bool) -> Result<BoundSocket, String> {
        if require_private_dir {
            let parent = path.parent().ok_or("socket path has no parent directory")?;
            ensure_private_dir(parent, current_euid())?;
        }
        let listener = match UnixListener::bind(path) {
            Ok(listener) => listener,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                if UnixStream::connect(path).is_ok() {
                    return Err("another window has the channel".into());
                }
                // Left by a Nightjar that ended.
                std::fs::remove_file(path).map_err(|e| e.to_string())?;
                UnixListener::bind(path).map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        let meta =
            std::fs::symlink_metadata(path).map_err(|e| format!("cannot inspect socket: {e}"))?;
        if !meta.file_type().is_socket() {
            return Err("bound path is not a Unix socket".into());
        }
        let bound = BoundSocket {
            listener,
            path: path.to_path_buf(),
            dev: meta.dev(),
            ino: meta.ino(),
        };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("cannot restrict socket permissions: {e}"))?;
        Ok(bound)
    }

    pub fn listen_at(path: &Path, inbox: Arc<Inbox>, wake: Waker) -> Result<(), String> {
        serve_at(path, move |conn| serve(conn, &inbox, &wake))
    }

    /// Takes one connection of this user after the other and lets `answer` talk to it.
    pub fn serve_at(
        path: &Path,
        mut answer: impl FnMut(&mut UnixStream) + Send + 'static,
    ) -> Result<(), String> {
        let bound = bind_at(path, require_private_parent())?;
        thread(move || {
            loop {
                match bound.listener.accept() {
                    Ok((mut conn, _)) => {
                        if with_this_user(&conn)
                            && conn.set_read_timeout(Some(PATIENCE)).is_ok()
                            && conn.set_write_timeout(Some(PATIENCE)).is_ok()
                        {
                            answer(&mut conn);
                        }
                    }
                    Err(e) => {
                        eprintln!("nightjar: other starts cannot reach this window: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn bounded_private_socket_path_falls_back_under_sun_len_when_base_is_long() {
            let short_base = Path::new("/tmp/nj");
            assert_eq!(
                bounded_private_socket_path(short_base, 501),
                Path::new("/tmp/nj/nightjar-link-501/nightjar-link")
            );
            let long_base = PathBuf::from(format!("/var/folders/xx/{}/T", "a".repeat(64)));
            let preferred = private_socket_path(&long_base, 501);
            assert!(preferred.as_os_str().len() > MAX_UNIX_SOCKET_PATH_BYTES);
            let bounded = bounded_private_socket_path(&long_base, 501);
            assert_eq!(bounded, Path::new("/tmp/nj-lc-501/s"));
            assert!(bounded.as_os_str().len() <= MAX_UNIX_SOCKET_PATH_BYTES);
        }

        #[test]
        fn only_this_user_is_trusted_at_the_other_end() {
            let (near, _far) = UnixStream::pair().unwrap();
            assert!(with_this_user(&near));
            assert!(same_user(Some(1000), 1000));
            assert!(!same_user(Some(1001), 1000));
            assert!(!same_user(Some(0), 1000), "not root's either");
            assert!(!same_user(None, 1000));
        }

        #[test]
        fn private_socket_dir_is_0700_socket_is_0600_and_unlinked_on_drop() {
            let base = socket_folder();
            let uid = current_euid();
            let path = private_socket_path(&base, uid);
            let dir = path.parent().unwrap();
            assert_eq!(
                dir.file_name().unwrap(),
                format!("nightjar-link-{uid}").as_str()
            );

            let bound = bind_at(&path, true).unwrap();
            let dir_meta = std::fs::symlink_metadata(dir).unwrap();
            assert!(dir_meta.file_type().is_dir());
            assert_eq!(dir_meta.uid(), uid);
            assert_eq!(dir_meta.mode() & 0o777, 0o700);

            let sock_meta = std::fs::symlink_metadata(&path).unwrap();
            assert!(sock_meta.file_type().is_socket());
            assert_eq!(sock_meta.uid(), uid);
            assert_eq!(sock_meta.mode() & 0o777, 0o600);

            assert!(
                bind_at(&path, true).is_err(),
                "active socket cannot be replaced"
            );
            drop(bound);
            assert!(
                std::fs::symlink_metadata(&path).is_err(),
                "socket is unlinked when the listener drops"
            );
        }

        #[test]
        fn private_socket_dir_rejects_broad_permissions_and_symlinks() {
            let base = socket_folder();
            let uid = current_euid();
            let path = private_socket_path(&base, uid);
            let dir = path.parent().unwrap();

            std::fs::create_dir(dir).unwrap();
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(bind_at(&path, true).is_err());
            assert!(!send_with(&path, "rubylight://pair?v=1", true));
            std::fs::remove_dir(dir).unwrap();

            let target = base.join("real-target");
            ensure_private_dir(&target, uid).unwrap();
            std::os::unix::fs::symlink(&target, dir).unwrap();
            assert!(verify_private_dir(dir, uid).is_err());
            assert!(bind_at(&path, true).is_err());
            assert!(!send_with(&path, "rubylight://pair?v=1", true));
        }

        #[test]
        fn drop_does_not_unlink_a_replaced_socket() {
            let base = socket_folder();
            let path = private_socket_path(&base, current_euid());
            let first = bind_at(&path, true).unwrap();
            std::fs::remove_file(&path).unwrap();
            let second = bind_at(&path, true).unwrap();

            drop(first);
            assert!(path.exists(), "replacement socket remains intact");
            drop(second);
            assert!(std::fs::symlink_metadata(&path).is_err());
        }
    }
}

#[cfg(windows)]
pub(crate) mod os {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GENERIC_READ, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
    };
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
    };
    use windows::core::{PCWSTR, PWSTR};

    /// How long a busy pipe (the window is reading another start's link) is waited for.
    const BUSY_PATIENCE: Duration = Duration::from_millis(500);
    /// How long `nightjar json` waits for its turn: a window may take two seconds for the one
    /// before it, and a few can stand in line.
    const TURN_PATIENCE: Duration = Duration::from_secs(4);
    /// How long one read or write may take: a suspended window cannot hang a new start, which
    /// then opens its own window, and a stuck start cannot hold the window's channel.
    const PATIENCE: Duration = Duration::from_secs(2);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// This process's user. In u64s for the alignment of the `TOKEN_USER` inside.
    struct User(Vec<u64>);

    impl User {
        fn current() -> Option<Self> {
            // SAFETY: the token handle is this function's and closed in it; the buffer has the
            // size the first call asks for.
            unsafe {
                let mut token = HANDLE::default();
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
                let mut size = 0;
                let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
                let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
                let read = GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buffer.as_mut_ptr().cast()),
                    size,
                    &mut size,
                );
                let _ = CloseHandle(token);
                read.ok()?;
                Some(Self(buffer))
            }
        }

        fn sid(&self) -> PSID {
            // SAFETY: the buffer holds a TOKEN_USER, written by GetTokenInformation.
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }

        fn text(&self) -> Option<String> {
            let mut text = PWSTR::null();
            // SAFETY: a valid SID; the string is copied and freed here as the call asks.
            unsafe {
                ConvertSidToStringSidW(self.sid(), &mut text).ok()?;
                let copy = text.to_string().ok();
                let _ = LocalFree(Some(HLOCAL(text.0.cast())));
                copy
            }
        }

        /// Whether this user created the pipe. Pipe names are shared between users: another one
        /// could have made ours first to read the links.
        fn owns(&self, pipe: HANDLE) -> bool {
            let mut owner = PSID::default();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            // SAFETY: a handle opened with GENERIC_READ, which has READ_CONTROL; the owner points
            // into the descriptor, freed after the comparison.
            unsafe {
                if GetSecurityInfo(
                    pipe,
                    SE_KERNEL_OBJECT,
                    OWNER_SECURITY_INFORMATION,
                    Some(&mut owner),
                    None,
                    None,
                    None,
                    Some(&mut descriptor),
                )
                .is_err()
                {
                    return false;
                }
                let same = EqualSid(owner, self.sid()).is_ok();
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
                same
            }
        }
    }

    pub type Address = String;

    pub fn beside(link: String, slot: usize) -> String {
        format!("{link}-ctl-{slot}")
    }

    /// Each user has their own name.
    pub fn address() -> Option<String> {
        Some(format!(
            r"\\.\pipe\nightjar-link-{}",
            User::current()?.text()?
        ))
    }

    /// A handle this code closes.
    struct Owned(HANDLE);
    // SAFETY: a kernel handle; only one thread uses it at a time.
    unsafe impl Send for Owned {}

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle is this value's own.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// One end of the pipe, opened for overlapped I/O so that every step can give up.
    pub struct Conn {
        pipe: Owned,
        done: Owned,
    }

    impl Conn {
        fn new(pipe: Owned) -> io::Result<Self> {
            // SAFETY: an unnamed manual-reset event, as overlapped I/O asks.
            let done = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
            Ok(Self {
                pipe,
                done: Owned(done),
            })
        }

        fn overlapped(&self) -> OVERLAPPED {
            OVERLAPPED {
                hEvent: self.done.0,
                ..Default::default()
            }
        }

        /// Waits for what `started` began, up to `patience` milliseconds, and says how many bytes
        /// it moved. It returns only once the system is done with `overlapped` and the buffer.
        fn finish(
            &self,
            started: windows::core::Result<()>,
            overlapped: &OVERLAPPED,
            patience: u32,
        ) -> io::Result<u32> {
            let mut moved = 0;
            if let Err(e) = started {
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    return Err(e.into());
                }
                // SAFETY: both handles are this value's own, and `overlapped` stays alive and
                // unmoved until the wait below has seen the end of the operation.
                unsafe {
                    if WaitForSingleObject(self.done.0, patience) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(self.pipe.0, Some(overlapped));
                        let _ = GetOverlappedResult(self.pipe.0, overlapped, &mut moved, true);
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
            }
            // SAFETY: as above; the operation has ended.
            unsafe { GetOverlappedResult(self.pipe.0, overlapped, &mut moved, false) }?;
            Ok(moved)
        }

        /// Waits for a sender, for as long as it takes.
        fn accept(&self) -> io::Result<()> {
            let mut overlapped = self.overlapped();
            // SAFETY: a valid pipe; `finish` keeps `overlapped` alive until it is done.
            let started = unsafe { ConnectNamedPipe(self.pipe.0, Some(&raw mut overlapped)) };
            if matches!(&started, Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult()) {
                return Ok(());
            }
            self.finish(started, &overlapped, INFINITE).map(|_| ())
        }
    }

    impl Read for Conn {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut overlapped = self.overlapped();
            // SAFETY: a valid pipe; `finish` keeps the buffer and `overlapped` in use until it is done.
            let started = unsafe {
                ReadFile(
                    self.pipe.0,
                    Some(&mut *buffer),
                    None,
                    Some(&raw mut overlapped),
                )
            };
            self.finish(started, &overlapped, PATIENCE.as_millis() as u32)
                .map(|moved| moved as usize)
        }
    }

    impl Write for Conn {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let mut overlapped = self.overlapped();
            // SAFETY: as in `read`.
            let started =
                unsafe { WriteFile(self.pipe.0, Some(buffer), None, Some(&raw mut overlapped)) };
            self.finish(started, &overlapped, PATIENCE.as_millis() as u32)
                .map(|moved| moved as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Opens the pipe, waiting up to `patience` while it serves another start.
    fn open(name: &[u16], patience: Duration) -> Result<Owned, Missed> {
        let flags = FILE_FLAGS_AND_ATTRIBUTES(
            FILE_FLAG_OVERLAPPED.0 | SECURITY_SQOS_PRESENT.0 | SECURITY_IDENTIFICATION.0,
        );
        let began = Instant::now();
        loop {
            // SAFETY: a NUL-terminated name; the handle goes to the caller. The flags keep the
            // pipe's creator from acting as this user.
            let opened = unsafe {
                CreateFileW(
                    PCWSTR(name.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    flags,
                    None,
                )
            };
            match opened {
                Ok(pipe) => return Ok(Owned(pipe)),
                Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() => {
                    let left = patience.saturating_sub(began.elapsed()).as_millis() as u32;
                    // 0 would mean the pipe's own default wait.
                    if left == 0 {
                        return Err(Missed::Busy);
                    }
                    // Free again is not ours yet: another start can be faster.
                    // SAFETY: a NUL-terminated name.
                    let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), left) };
                }
                Err(_) => return Err(Missed::Nobody),
            }
        }
    }

    fn connect_within(name: &str, patience: Duration) -> Result<Conn, Missed> {
        let pipe = open(&wide(name), patience)?;
        if !User::current().is_some_and(|user| user.owns(pipe.0)) {
            return Err(Missed::Nobody);
        }
        Conn::new(pipe).map_err(|_| Missed::Busy)
    }

    /// A connection to this user's window at `name`, once it is this start's turn.
    pub fn connect(name: &str) -> Result<Conn, Missed> {
        connect_within(name, TURN_PATIENCE)
    }

    pub fn send_to(name: &str, link: &str) -> bool {
        connect_within(name, BUSY_PATIENCE).is_ok_and(|mut conn| hand_over(&mut conn, link))
    }

    /// The pipe, open to this user alone: under the default rules any local account can open it
    /// for reading, and with one instance that alone would keep the links from this window. The
    /// user owns it even in an elevated window, whose objects the Administrators group owns
    /// otherwise, so a sender that is not elevated still recognizes it.
    fn create(name: &str) -> Result<Owned, String> {
        let name = wide(name);
        let sid = User::current()
            .and_then(|user| user.text())
            .ok_or("this user has no SID")?;
        let rules = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let buffer = MAX_LEN as u32 + 1;
        // SAFETY: NUL-terminated strings and plain flags; the descriptor is freed after the call
        // that reads it. One instance, reused for every link, so the name is never free for
        // someone else while this window is open; the first-instance flag makes this fail when
        // someone has it now.
        let pipe = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(rules.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .map_err(|e| e.to_string())?;
            let attributes = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let pipe = CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                buffer,
                buffer,
                0,
                Some(&attributes),
            );
            let made = if pipe.is_invalid() {
                Err(io::Error::last_os_error().to_string())
            } else {
                Ok(Owned(pipe))
            };
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            made
        }?;
        Ok(pipe)
    }

    pub fn listen_at(name: &str, inbox: Arc<Inbox>, wake: Waker) -> Result<(), String> {
        serve_at(name, move |conn| serve(conn, &inbox, &wake))
    }

    /// Takes one connection of this user after the other and lets `answer` talk to it.
    pub fn serve_at(
        name: &str,
        answer: impl FnMut(&mut Conn) + Send + 'static,
    ) -> Result<(), String> {
        run(create(name)?, answer)
    }

    fn run(pipe: Owned, mut answer: impl FnMut(&mut Conn) + Send + 'static) -> Result<(), String> {
        let mut conn = Conn::new(pipe).map_err(|e| e.to_string())?;
        thread(move || {
            loop {
                match conn.accept() {
                    Ok(()) => {
                        answer(&mut conn);
                        // A disconnect throws away what the sender has not read yet, the answer
                        // included, and it would open a second window: wait for it to close, within
                        // the time limit of a read.
                        let _ = conn.read(&mut [0]);
                    }
                    // A start that came and went between two links: the disconnect below ends it,
                    // and only that readies the pipe again.
                    Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA.0 as i32) => {}
                    Err(e) => {
                        eprintln!("nightjar: other starts cannot reach this window: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
                // SAFETY: the pipe is this loop's own.
                let _ = unsafe { DisconnectNamedPipe(conn.pipe.0) };
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, GetAce,
            GetSecurityDescriptorControl, SE_DACL_PROTECTED,
        };
        use windows::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

        fn address(tag: &str) -> String {
            format!(
                r"\\.\pipe\nightjar-link-os-test-{}-{tag}",
                std::process::id()
            )
        }

        /// The accounts themselves are compared: as text the system shortens some of them, such as
        /// the built-in Administrator (LA), whom GitHub's runners use.
        #[test]
        fn the_pipe_is_this_users_alone() {
            let name = address("rules");
            let pipe = create(&name).unwrap();
            let user = User::current().unwrap();
            assert!(user.owns(pipe.0), "this user owns the pipe");

            let mut rules: *mut ACL = std::ptr::null_mut();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            // SAFETY: a valid pipe; the rules and the entry point into the descriptor, freed last.
            unsafe {
                GetSecurityInfo(
                    pipe.0,
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(&mut rules),
                    None,
                    Some(&mut descriptor),
                )
                .ok()
                .unwrap();
                let (mut control, mut revision) = (0, 0);
                GetSecurityDescriptorControl(descriptor, &mut control, &mut revision).unwrap();
                assert_ne!(control & SE_DACL_PROTECTED.0, 0, "nothing is inherited");
                assert!(!rules.is_null(), "without rules everyone may open it");
                assert_eq!((*rules).AceCount, 1, "one entry and no other");

                let mut entry = std::ptr::null_mut();
                GetAce(rules, 0, &mut entry).unwrap();
                let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
                let header = (*entry).Header;
                // Type 0 allows (ACCESS_ALLOWED_ACE_TYPE), and no flag limits the entry.
                assert_eq!((header.AceType, header.AceFlags), (0, 0));
                assert_eq!((*entry).Mask, FILE_ALL_ACCESS.0);
                let allowed = PSID((&raw mut (*entry).SidStart).cast());
                assert!(EqualSid(allowed, user.sid()).is_ok(), "it is this user's");
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            }
        }

        #[test]
        fn a_window_that_does_not_answer_cannot_hang_a_start() {
            let name = address("silent");
            // Made, and then never served: what a suspended window looks like from outside.
            let _pipe = create(&name).unwrap();
            let began = Instant::now();
            assert!(
                !send_to(&name, "rubylight://pair?v=1"),
                "this start opens its own window"
            );
            assert!(began.elapsed() < PATIENCE * 3, "{:?}", began.elapsed());
        }

        #[test]
        fn a_window_that_serves_somebody_else_is_not_a_window_that_is_not_there() {
            let name = address("taken");
            let missed = || connect_within(&name, Duration::from_millis(50)).err();
            assert_eq!(missed(), Some(Missed::Nobody));
            let _pipe = create(&name).unwrap();
            let _other = open(&wide(&name), BUSY_PATIENCE).unwrap();
            assert_eq!(missed(), Some(Missed::Busy));
        }

        #[test]
        fn a_start_that_came_and_went_between_two_links_does_not_end_the_channel() {
            let name = address("gone");
            let pipe = create(&name).unwrap();
            // The pipe waits, as it does right after a disconnect: open and closed before the
            // window asks for the next start, which then gets error 232 until a disconnect.
            drop(open(&wide(&name), BUSY_PATIENCE).unwrap());
            let inbox = Arc::new(Inbox::default());
            let wake: Waker = Arc::new(|| {});
            let links = inbox.clone();
            run(pipe, move |conn| serve(conn, &links, &wake)).unwrap();
            let began = Instant::now();
            let mut sent = false;
            while !sent && began.elapsed() < PATIENCE {
                sent = send_to(&name, "rubylight://pair?v=1");
            }
            assert!(sent);
            assert_eq!(inbox.take().as_deref(), Some("rubylight://pair?v=1"));
        }

        #[test]
        fn the_answer_waits_for_a_slow_sender() {
            let name = address("slow");
            let inbox = Arc::new(Inbox::default());
            let wake: Waker = Arc::new(|| {});
            listen_at(&name, inbox.clone(), wake).unwrap();
            let mut conn = Conn::new(open(&wide(&name), BUSY_PATIENCE).unwrap()).unwrap();
            conn.write_all(b"rubylight://pair?v=1\n").unwrap();
            while inbox.take().is_none() {
                std::thread::yield_now();
            }
            // Past the moment the window has written its answer.
            std::thread::sleep(Duration::from_millis(200));
            let mut answer = [0];
            conn.read_exact(&mut answer).unwrap();
            assert_eq!(answer[0], DELIVERED);
        }

        #[test]
        fn a_start_that_says_nothing_cannot_hold_the_channel() {
            let name = address("mute");
            let inbox = Arc::new(Inbox::default());
            let wake: Waker = Arc::new(|| {});
            listen_at(&name, inbox.clone(), wake).unwrap();
            let _mute = open(&wide(&name), BUSY_PATIENCE).unwrap();
            let began = Instant::now();
            let mut sent = false;
            while !sent && began.elapsed() < PATIENCE * 3 {
                sent = send_to(&name, "rubylight://pair?v=1");
            }
            assert!(
                sent,
                "the next start gets through once the silent one is dropped"
            );
            assert_eq!(inbox.take().as_deref(), Some("rubylight://pair?v=1"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A connection that reads from one buffer and writes to another.
    struct Fake {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Fake {
        fn new(input: &[u8]) -> Self {
            Self {
                input: Cursor::new(input.to_vec()),
                output: Vec::new(),
            }
        }
    }

    impl Read for Fake {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.input.read(buffer)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.output.write(buffer)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn counter() -> (Arc<AtomicUsize>, Waker) {
        let count = Arc::new(AtomicUsize::new(0));
        let inner = count.clone();
        (
            count,
            Arc::new(move || {
                inner.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    #[test]
    fn a_line_reaches_the_inbox_and_the_sender_hears_of_it() {
        let inbox = Inbox::default();
        let (woken, wake) = counter();
        let mut conn = Fake::new(b"rubylight://pair?v=1\n");
        serve(&mut conn, &inbox, &wake);
        assert_eq!(inbox.take().as_deref(), Some("rubylight://pair?v=1"));
        assert_eq!(inbox.take(), None);
        assert_eq!(conn.output, [DELIVERED]);
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_start_that_says_nothing_delivers_nothing() {
        let inbox = Inbox::default();
        let (woken, wake) = counter();
        for input in [&b""[..], b"no line end"] {
            let mut conn = Fake::new(input);
            serve(&mut conn, &inbox, &wake);
            assert_eq!(inbox.take(), None);
            assert!(conn.output.is_empty());
        }
        assert_eq!(woken.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn what_cannot_be_a_link_arrives_empty_for_the_window_to_refuse() {
        let long = vec![b'a'; 64 * 1024];
        assert_eq!(
            receive(&mut Fake::new(&long)),
            Some(String::new()),
            "no line end"
        );
        let mut line = vec![b'a'; MAX_LEN + 1];
        line.push(b'\n');
        assert_eq!(
            receive(&mut Fake::new(&line)),
            Some(String::new()),
            "ends just past the limit"
        );
        assert_eq!(
            receive(&mut Fake::new(b"\xff\xfe\n")),
            Some(String::new()),
            "not text"
        );
        let mut fits = vec![b'a'; MAX_LEN];
        fits.push(b'\n');
        assert_eq!(receive(&mut Fake::new(&fits)), Some("a".repeat(MAX_LEN)));
    }

    #[test]
    fn the_sender_sends_only_what_the_window_can_read() {
        assert_eq!(wire(" link \n"), b"link\n");
        assert_eq!(wire("two\nlines"), b"\n");
        assert_eq!(wire(&"a".repeat(MAX_LEN + 1)), b"\n");
    }

    #[test]
    fn the_newest_link_is_the_one_that_waits() {
        let inbox = Inbox::default();
        inbox.put("first".into());
        inbox.put("second".into());
        assert_eq!(inbox.take().as_deref(), Some("second"));
        assert_eq!(inbox.take(), None);
    }

    #[test]
    fn the_socket_is_in_the_private_directory() {
        let run = || Some(std::ffi::OsString::from("/run/user/1000"));
        let base = std::path::Path::new("/run/user/1000");
        assert_eq!(socket_path(run(), None), Some(base.join("nightjar-link")));
        assert_eq!(
            socket_path(run(), Some("io.github.ramazankara.nightjar".into())),
            Some(
                base.join("app")
                    .join("io.github.ramazankara.nightjar")
                    .join("nightjar-link")
            ),
            "shared between a Flatpak's starts"
        );
        assert_eq!(socket_path(None, None), None, "no channel without it");
        assert_eq!(socket_path(Some("".into()), None), None);
    }

    #[test]
    fn a_link_crosses_the_real_channel() {
        #[cfg(windows)]
        let address = format!(r"\\.\pipe\nightjar-link-test-{}-real", std::process::id());
        // Linux and macOS: keep the Unix socket directory until both links have arrived.
        #[cfg(unix)]
        let (_base, address) = {
            let base = socket_folder();
            let uid = os::current_euid();
            let path = os::private_socket_path(&base, uid);
            assert!(
                path.as_os_str().len() < 80,
                "socket path too long: {path:?}"
            );
            os::ensure_private_dir(path.parent().unwrap(), uid).unwrap();
            (base, path)
        };
        assert!(
            !os::send_to(&address, "rubylight://pair?v=1"),
            "no window yet: this process opens one"
        );
        let inbox = Arc::new(Inbox::default());
        let (woken, wake) = counter();
        os::listen_at(&address, inbox.clone(), wake.clone()).unwrap();
        assert!(
            os::listen_at(&address, Arc::new(Inbox::default()), wake).is_err(),
            "a second window has no channel"
        );
        for link in ["rubylight://pair?v=1", "rubylight://pair?v=2"] {
            assert!(os::send_to(&address, link), "{link}");
            assert_eq!(inbox.take().as_deref(), Some(link));
        }
        assert_eq!(woken.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_packages_give_the_system_the_link() {
        let entry = include_str!("../packaging/linux/io.github.ramazankara.nightjar.desktop");
        assert!(
            entry.lines().any(|line| line == "Exec=nightjar %u"),
            "the link is the one argument"
        );
        assert!(
            entry
                .lines()
                .any(|line| line == "MimeType=x-scheme-handler/rubylight;")
        );
        let setup = include_str!("../packaging/windows/nightjar.iss");
        assert!(setup.contains(
            r#"Subkey: "Software\Classes\rubylight"; ValueType: string; ValueName: "URL Protocol""#
        ));
        // Quoted, so a link is one argument however it is written.
        assert!(setup.contains(r#"ValueData: """{app}\nightjar.exe"" ""%1""""#));
    }
}
