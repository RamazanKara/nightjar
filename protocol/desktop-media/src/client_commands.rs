//! Desktop stream commands. Only local settings can supply executable text.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_desktop_config::config::Store;
use nightjar_policy::client_commands::{Commands, Layer, START_WAIT_LIMIT_MS};
use sha2::{Digest, Sha256};

use crate::stream::pipeline::{Notice, Shared};
use crate::strings::{tr, trf};

pub fn offered() -> bool {
    cfg!(any(windows, target_os = "linux", target_os = "macos"))
        && !(cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists())
}

/// A launch plan and its retries share one run. Dropping the last plan also covers
/// discarded reconnects, replacement prompts and failures before a session exists.
#[derive(Default)]
pub struct ClientCommandRun {
    commands: Commands,
    layer: Layer,
    config_dir: PathBuf,
    ended: AtomicBool,
    // Outer Some means armed, inner Some means recovery is available.
    state: Mutex<Option<Option<Note>>>,
}

impl Drop for ClientCommandRun {
    fn drop(&mut self) {
        self.end();
    }
}

impl ClientCommandRun {
    pub fn new(commands: Commands, layer: Layer, config_dir: PathBuf) -> Self {
        Self {
            commands,
            layer,
            config_dir,
            ended: Default::default(),
            state: Default::default(),
        }
    }

    pub fn start_before_launch(
        &self,
        shared: &Arc<Shared>,
        interrupt: &nightjar_core::session::Interrupt,
    ) {
        if self.commands.is_empty() || !offered() || interrupt.is_interrupted() {
            return;
        }
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.is_some() || self.ended.load(Ordering::Acquire) {
            return;
        }
        let note = if self.commands.end.trim().is_empty() {
            None
        } else {
            Note::create(&self.config_dir, &self.commands.end, self.layer)
                .inspect_err(|_| eprintln!("nightjar: could not save client command recovery note"))
                .ok()
        };
        let child = if self.commands.start.trim().is_empty() {
            None
        } else {
            match spawn_shell(&self.commands.start) {
                Ok(child) => Some(child),
                Err(e) => {
                    eprintln!(
                        "nightjar: client start command ({:?}) failed: {:?}",
                        self.layer,
                        e.raw_os_error()
                    );
                    shared.notify(Notice::ClientCommand(
                        tr("The start command could not start.").to_owned(),
                    ));
                    if let Some(note) = note {
                        note.consume();
                    }
                    return;
                }
            }
        };
        *state = Some(note);
        drop(state);
        // Cancellation never waits on disk I/O, process creation or the optional wait.
        if self.ended.load(Ordering::Acquire) {
            self.end();
        }
        if let Some(child) = child {
            wait_start(
                child,
                self.commands.wait,
                interrupt,
                shared.clone(),
                self.layer,
                Duration::from_millis(START_WAIT_LIMIT_MS),
            );
        }
    }

    pub fn end(&self) {
        self.ended.store(true, Ordering::Release);
        if let Ok(mut state) = self.state.try_lock()
            && let Some(note) = state.take()
            && !self.commands.end.trim().is_empty()
        {
            run_end(&self.commands.end, self.layer, note);
        }
    }
}

const NOTE_PREFIX: &str = "client-command-pending-";
static NEXT_NOTE: AtomicU64 = AtomicU64::new(0);

struct Note(PathBuf, File);

fn fingerprint(end: &str, layer: Layer) -> [u8; 32] {
    Sha256::new()
        .chain_update(layer.key())
        .chain_update(end)
        .finalize()
        .into()
}

impl Note {
    fn create(dir: &Path, end: &str, layer: Layer) -> io::Result<Self> {
        let next = NEXT_NOTE.fetch_add(1, Ordering::Relaxed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = dir.join(format!(
            "{NOTE_PREFIX}{}-{now}-{next}.ref",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        // Linux and macOS: only this user reads the note; Windows keeps it in the user's own profile.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        // Publish only after locking, so another startup cannot discard a half-written note.
        let temp = path.with_extension("tmp");
        let mut file = options.write(true).create_new(true).open(&temp)?;
        file.try_lock()?;
        file.write_all(&fingerprint(end, layer))?;
        std::fs::rename(temp, &path)?;
        Ok(Self(path, file))
    }

    fn consume(self) {
        // A competing reader may already have the file open. Invalidate it under lock.
        let _ = self.1.set_len(0);
        let _ = std::fs::remove_file(self.0);
    }
}

pub fn run_pending_notes(store: &Store) {
    if !offered() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(store.dir()) else {
        return;
    };
    let mut allowed = std::collections::HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .is_some_and(|s| s.starts_with(NOTE_PREFIX) && s.ends_with(".ref"))
            || !entry.file_type().is_ok_and(|t| t.is_file())
        {
            continue;
        }
        let mut options = OpenOptions::new();
        // Linux and macOS: never through a link, and a pipe in its place does not block.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut options,
            libc::O_NOFOLLOW | libc::O_NONBLOCK,
        );
        let Ok(mut file) = options.read(true).write(true).open(entry.path()) else {
            continue;
        };
        if file.try_lock().is_err() {
            continue;
        }
        // Linux and macOS: only this user's own regular file. Windows profiles are private already.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions.
            let user = unsafe { libc::geteuid() };
            if !file
                .metadata()
                .is_ok_and(|m| m.uid() == user && m.mode() & 0o077 == 0 && m.nlink() == 1)
            {
                continue;
            }
        }
        let mut id = [0; 32];
        if !file.metadata().is_ok_and(|m| m.len() == 32) || file.read_exact(&mut id).is_err() {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        if allowed.is_empty() {
            let mut add = |end: &str, layer| {
                if !end.trim().is_empty() {
                    allowed.insert(fingerprint(end, layer), (end.to_owned(), layer));
                }
            };
            add(&store.settings().client_command_end, Layer::All);
            for host in store.hosts() {
                for (overrides, layer) in host
                    .settings
                    .iter()
                    .map(|o| (o, Layer::Pc))
                    .chain(host.app_settings.values().map(|o| (o, Layer::Game)))
                {
                    if let Some(end) = overrides
                        .value("client_command_end")
                        .and_then(|v| v.as_str())
                    {
                        add(end, layer);
                    }
                }
            }
        }
        if let Some((end, layer)) = allowed.get(&id) {
            run_end(end, *layer, Some(Note(entry.path(), file)));
        } else {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn run_end(end: &str, layer: Layer, note: Option<Note>) {
    match spawn_shell(end) {
        Ok(child) => {
            if let Some(note) = note {
                note.consume();
            }
            monitor(child, "end", layer, None);
        }
        Err(e) => eprintln!(
            "nightjar: client end command ({layer:?}) failed: {:?}",
            e.raw_os_error()
        ),
    }
}

fn wait_start(
    mut child: Child,
    wait: bool,
    interrupt: &nightjar_core::session::Interrupt,
    shared: Arc<Shared>,
    layer: Layer,
    limit: Duration,
) {
    let deadline = Instant::now() + limit;
    while wait && !interrupt.is_interrupted() {
        match child.try_wait() {
            Ok(Some(status)) => return report(status, "start", layer, Some(&shared)),
            Err(_) => break,
            Ok(None) => {}
        }
        if Instant::now() >= deadline {
            shared.notify(Notice::ClientCommand(
                tr("The start command did not finish within 10 seconds.").to_owned(),
            ));
            return monitor(child, "start", layer, None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    monitor(child, "start", layer, Some(&shared));
}

fn monitor(mut child: Child, stage: &'static str, layer: Layer, shared: Option<&Arc<Shared>>) {
    let shared = shared.map(Arc::downgrade);
    let _ = std::thread::Builder::new()
        .name("client-command".into())
        .spawn(move || {
            if let Ok(status) = child.wait() {
                report(
                    status,
                    stage,
                    layer,
                    shared.and_then(|s| s.upgrade()).as_ref(),
                );
            }
        });
}

fn report(
    status: std::process::ExitStatus,
    stage: &str,
    layer: Layer,
    shared: Option<&Arc<Shared>>,
) {
    let code = status.code().unwrap_or(-1);
    eprintln!("nightjar: client {stage} command ({layer:?}) exited with code {code}");
    if code != 0
        && let Some(shared) = shared
    {
        shared.notify(Notice::ClientCommand(
            trf("The start command failed with exit code {}.", &[&code]).to_owned(),
        ));
    }
}

fn spawn_shell(command: &str) -> io::Result<Child> {
    if !nightjar_policy::client_commands::valid_command(command) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    shell(command)
}

#[cfg(windows)]
struct Child(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Child {
    fn status(&self, timeout: u32) -> io::Result<Option<std::process::ExitStatus>> {
        use std::os::windows::{io::AsRawHandle, process::ExitStatusExt};
        use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
        let handle = HANDLE(self.0.as_raw_handle());
        let mut code = 0;
        // SAFETY: the owned process handle remains open for both calls.
        unsafe {
            match WaitForSingleObject(handle, timeout) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    GetExitCodeProcess(handle, &mut code)?;
                    Ok(Some(std::process::ExitStatus::from_raw(code)))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.status(0)
    }
    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.status(u32::MAX)?.ok_or(io::ErrorKind::TimedOut.into())
    }
}

#[cfg(windows)]
fn shell(command: &str) -> io::Result<Child> {
    use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::*;
    use windows::core::{PCWSTR, PWSTR};
    let mut system = [0u16; 32768];
    // SAFETY: the slice receives at most its length in UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
    if len == 0 || len >= system.len() {
        return Err(io::Error::last_os_error());
    }
    let home = std::env::home_dir()
        .filter(|dir| dir.is_dir())
        .map(|dir| dir.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>());
    let cwd = home.as_deref().unwrap_or(&system);
    let path: Vec<_> = system[..len]
        .iter()
        .copied()
        .chain("\\cmd.exe".encode_utf16())
        .chain([0])
        .collect();
    let mut line: Vec<u16> = format!("cmd.exe /D /S /C \"{command}\"")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut info = PROCESS_INFORMATION::default();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: mutable NUL-terminated command line, live output buffers. No inherited
    // handles. The thread handle is closed here and Child takes the process handle.
    unsafe {
        CreateProcessW(
            PCWSTR(path.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
            None,
            PCWSTR(cwd.as_ptr()),
            &startup,
            &mut info,
        )?;
        let _ = CloseHandle(info.hThread);
        Ok(Child(std::os::windows::io::OwnedHandle::from_raw_handle(
            info.hProcess.0,
        )))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn shell(command: &str) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut shell = Command::new("/bin/sh");
    shell
        .current_dir(
            std::env::home_dir()
                .filter(|dir| dir.is_dir())
                .unwrap_or_else(|| PathBuf::from("/")),
        )
        .arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: query limits before fork. After fork use only a syscall or fcntl.
    // CLOEXEC preserves Rust's exec-error pipe until exec succeeds.
    unsafe {
        let max = libc::sysconf(libc::_SC_OPEN_MAX);
        shell.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == 0
            {
                return Ok(());
            }
            if !(3..=i32::MAX as libc::c_long).contains(&max) {
                return Err(io::Error::from_raw_os_error(libc::EINVAL));
            }
            for fd in 3..max as i32 {
                if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() != Some(libc::EBADF) {
                        return Err(e);
                    }
                }
            }
            Ok(())
        });
    }
    shell.spawn()
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn shell(_: &str) -> io::Result<Child> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, any(windows, target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-client-commands-{name}-{}-{}",
            std::process::id(),
            NEXT_NOTE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(target_os = "linux")]
    fn wait_file(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if path.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{} was not written", path.display());
    }

    fn wait_text(path: &Path, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if std::fs::read_to_string(path).is_ok_and(|text| text == expected) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{} did not become {expected:?}", path.display());
    }

    // Linux and macOS run commands in sh; the Windows tests write for cmd.
    #[cfg(unix)]
    fn marker_command(path: &Path, word: &str) -> String {
        format!(
            "printf '{word}' > '{}'",
            path.to_string_lossy().replace('\'', "'\\''")
        )
    }

    // Used by the sh tests on Linux and macOS only.
    #[cfg(unix)]
    fn interrupted() -> nightjar_core::session::Interrupt {
        nightjar_core::session::Interrupt::default()
    }

    // sh on Linux and macOS.
    #[cfg(unix)]
    #[test]
    fn a_start_command_runs_as_typed_and_its_failure_is_reported() {
        let dir = temp_dir("start-unix");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let marker = dir.join("started marker");
        let run = ClientCommandRun::new(
            Commands {
                start: marker_command(&marker, "done"),
                ..Default::default()
            },
            Layer::Game,
            dir.clone(),
        );
        run.start_before_launch(&shared, &interrupted());
        wait_text(&marker, "done");
        // The end command runs once, and the start command never runs a second time on a retry.
        let end = dir.join("ended marker");
        let run = ClientCommandRun::new(
            Commands {
                start: marker_command(&marker, "twice"),
                end: marker_command(&end, "uncleaned"),
                ..Default::default()
            },
            Layer::Pc,
            dir.clone(),
        );
        run.start_before_launch(&shared, &interrupted());
        run.start_before_launch(&shared, &interrupted());
        run.end();
        run.end();
        wait_text(&marker, "twice");
        wait_text(&end, "uncleaned");

        let failed = ClientCommandRun::new(
            Commands {
                start: "exit 7".into(),
                ..Default::default()
            },
            Layer::All,
            dir.clone(),
        );
        failed.start_before_launch(&shared, &interrupted());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
            if let Some(Notice::ClientCommand(text)) = notices
                .iter()
                .find(|notice| matches!(*notice, Notice::ClientCommand(_)))
            {
                assert!(text.contains("7"), "{text}");
                break;
            }
            assert!(Instant::now() < deadline, "failure notice did not arrive");
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // sh on Linux and macOS.
    #[cfg(unix)]
    #[test]
    fn a_waited_command_blocks_a_little_and_a_slow_one_times_out_without_stopping_the_launch() {
        let dir = temp_dir("wait-unix");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let marker = dir.join("waited");
        let run = ClientCommandRun::new(
            Commands {
                start: marker_command(&marker, "waited"),
                wait: true,
                ..Default::default()
            },
            Layer::All,
            dir.clone(),
        );
        let began = Instant::now();
        run.start_before_launch(&shared, &interrupted());
        assert!(marker.exists(), "the waited-for command finished first");
        assert!(began.elapsed() < Duration::from_secs(5));

        // A short test wait exercises the same timeout path as the fixed 10 seconds, without
        // making every test spend ten seconds.
        let child = spawn_shell("sleep 0.3; exit 7").unwrap();
        let began = Instant::now();
        wait_start(
            child,
            true,
            &interrupted(),
            shared.clone(),
            Layer::Game,
            Duration::from_millis(80),
        );
        assert!(began.elapsed() < Duration::from_secs(1));
        let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
        assert!(
            notices
                .iter()
                .any(|notice| matches!(notice, Notice::ClientCommand(text) if text.contains("10 seconds"))),
            "the timeout gives one notice"
        );
        std::thread::sleep(Duration::from_millis(450));
        assert!(
            shared.notices.lock().unwrap().is_empty(),
            "no second notice on late failure"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    fn marker_command(path: &Path, word: &str) -> String {
        format!(r#"<nul set /p "={word}">"{}""#, path.display())
    }

    #[test]
    fn killed_stream_owner() {
        let Some(dir) = std::env::var_os("NIGHTJAR_TEST_COMMAND_OWNER") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let run = ClientCommandRun::new(
            Commands {
                start: marker_command(&dir.join("started"), "ready"),
                end: marker_command(&dir.join("ended"), "done"),
                wait: true,
            },
            Layer::All,
            dir.clone(),
        );
        run.start_before_launch(&Shared::new(Arc::new(|| {}), 2), &Default::default());
        std::thread::sleep(Duration::from_secs(15));
        drop(run);
    }

    #[test]
    fn killing_one_window_leaves_its_end_for_the_next_window() {
        let dir = temp_dir("killed");
        let store = Store::at(dir.clone()).unwrap();
        let marker = dir.join("ended");
        store
            .save_settings(&nightjar_desktop_config::config::Settings {
                client_command_end: marker_command(&marker, "done"),
                ..Default::default()
            })
            .unwrap();
        store.finish_saves().unwrap();
        let mut owner = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "client_commands::tests::killed_stream_owner"])
            .env("NIGHTJAR_TEST_COMMAND_OWNER", &dir)
            .spawn()
            .unwrap();
        wait_text(&dir.join("started"), "ready");
        run_pending_notes(&store);
        assert!(!marker.exists());
        owner.kill().unwrap();
        owner.wait().unwrap();
        run_pending_notes(&store);
        wait_text(&marker, "done");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn child_uses_the_players_home() {
        let dir = temp_dir("cwd");
        let marker = dir.join("cwd");
        // sh on Linux and macOS, cmd on Windows.
        #[cfg(unix)]
        let command = format!("pwd > '{}'", marker.display());
        #[cfg(windows)]
        let command = format!(r#"cd > "{}""#, marker.display());
        assert!(spawn_shell(&command).unwrap().wait().unwrap().success());
        let actual = std::fs::read_to_string(marker).unwrap();
        assert_eq!(
            std::fs::canonicalize(actual.trim()).unwrap(),
            std::env::home_dir().unwrap().canonicalize().unwrap()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retyping_an_old_end_does_not_revive_a_stale_note() {
        let dir = temp_dir("stale");
        let store = Store::at(dir.clone()).unwrap();
        let marker = dir.join("old");
        let old = marker_command(&marker, "old");
        let note = Note::create(&dir, &old, Layer::All).unwrap();
        let path = note.0.clone();
        drop(note);
        for end in [marker_command(&dir.join("changed"), "new"), old] {
            store
                .save_settings(&nightjar_desktop_config::config::Settings {
                    client_command_end: end,
                    ..Default::default()
                })
                .unwrap();
            store.finish_saves().unwrap();
            run_pending_notes(&store);
            assert!(!path.exists());
            assert!(!marker.exists() && !dir.join("changed").exists());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_an_abandoned_note_matching_local_settings_is_recovered() {
        let dir = temp_dir("note");
        let store = Store::at(dir.clone()).unwrap();
        let marker = dir.join("end marker");
        let end = marker_command(&marker, "done");
        store
            .save_settings(&nightjar_desktop_config::config::Settings {
                client_command_end: end.clone(),
                ..Default::default()
            })
            .unwrap();
        store.finish_saves().unwrap();
        let live = Note::create(&dir, &end, Layer::All).unwrap();
        let path = live.0.clone();
        let forged = dir.join(format!("{NOTE_PREFIX}forged.ref"));
        nightjar_desktop_config::config::write_private(
            &forged,
            serde_json::json!({"end":end,"layer":"pc"})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let other = Note::create(
            &dir,
            &marker_command(&dir.join("untrusted"), "bad"),
            Layer::Pc,
        )
        .unwrap();
        let unknown = other.0.clone();
        drop(other);
        run_pending_notes(&store);
        assert!(path.exists(), "another Nightjar is still streaming");
        assert!(!marker.exists());
        drop(live);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| run_pending_notes(&Store::at(dir.clone()).unwrap()));
            }
        });
        wait_text(&marker, "done");
        assert!(!path.exists());
        assert!(!unknown.exists() && !forged.exists());
        assert!(!dir.join("untrusted").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    // sh on Linux and macOS.
    #[cfg(unix)]
    #[test]
    fn retries_and_final_drop_run_one_pair_but_cancel_before_launch_runs_neither() {
        let dir = temp_dir("lifetime");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let marker = dir.join("calls");
        let make = || {
            Arc::new(ClientCommandRun::new(
                Commands {
                    start: format!("printf S >> '{}'", marker.display()),
                    end: format!("printf E >> '{}'", marker.display()),
                    wait: true,
                },
                Layer::Pc,
                dir.clone(),
            ))
        };
        let cancelled = make();
        cancelled.end();
        cancelled.start_before_launch(&shared, &interrupted());
        assert!(!marker.exists());
        let run = make();
        let retry = run.clone();
        run.start_before_launch(&shared, &interrupted());
        drop(run);
        retry.start_before_launch(&shared, &interrupted());
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "S");
        drop(retry);
        wait_text(&marker, "SE");
        let next = make();
        next.start_before_launch(&shared, &interrupted());
        next.end();
        next.end();
        drop(next);
        wait_text(&marker, "SESE");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_rejected_start_does_not_arm_its_end() {
        let dir = temp_dir("rejected");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let run = ClientCommandRun::new(
            Commands {
                start: "bad\0command".into(),
                end: marker_command(&dir.join("bad"), "bad"),
                wait: true,
            },
            Layer::All,
            dir.clone(),
        );
        run.start_before_launch(&shared, &Default::default());
        assert!(run.state.lock().unwrap().is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    // sh on Linux and macOS.
    #[cfg(unix)]
    #[test]
    fn an_end_without_a_start_still_runs_and_its_note_is_removed_on_a_normal_end() {
        let dir = temp_dir("end-only-unix");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let ended = dir.join("ended");
        let run = ClientCommandRun::new(
            Commands {
                end: marker_command(&ended, "end"),
                ..Default::default()
            },
            Layer::Pc,
            dir.clone(),
        );
        run.start_before_launch(&shared, &interrupted());
        assert!(std::fs::read_dir(&dir).unwrap().flatten().next().is_some());
        run.end();
        wait_text(&ended, "end");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_runs_in_its_own_process_group() {
        let dir = temp_dir("group-unix");
        let marker = dir.join("pgrp");
        let command = format!(
            "{{ read -r pid comm state ppid pgrp rest </proc/self/stat; printf '%s %s' \"$pid\" \"$pgrp\"; }} > '{}'",
            marker.to_string_lossy().replace('\'', "'\\''")
        );
        let run = ClientCommandRun::new(
            Commands {
                start: command,
                ..Default::default()
            },
            Layer::All,
            dir.clone(),
        );
        let shared = Shared::new(Arc::new(|| {}), 2);
        run.start_before_launch(&shared, &interrupted());
        wait_file(&marker);
        let deadline = Instant::now() + Duration::from_secs(5);
        let text = loop {
            let text = std::fs::read_to_string(&marker).unwrap_or_default();
            if text.split_whitespace().count() >= 2 {
                break text;
            }
            assert!(Instant::now() < deadline, "process group was not written");
            std::thread::sleep(Duration::from_millis(10));
        };
        let mut parts = text.split_whitespace();
        let pid: i32 = parts.next().unwrap().parse().unwrap();
        let pgrp: i32 = parts.next().unwrap().parse().unwrap();
        assert_eq!(pid, pgrp, "the command is its own process-group leader");
        // SAFETY: getpgrp has no preconditions.
        let ours = unsafe { libc::getpgrp() };
        assert_ne!(pgrp, ours, "never Nightjar's own process group");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // File descriptors of Linux and macOS; Windows inherits no handle unless told to.
    #[cfg(unix)]
    #[test]
    fn a_child_does_not_inherit_another_descriptor() {
        use std::os::fd::AsRawFd;
        let dir = temp_dir("fds-unix");
        let file = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: F_DUPFD duplicates an open descriptor without close-on-exec.
        let leaked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 100) };
        assert!(leaked >= 3);
        let marker = dir.join("fds");
        let command = format!(
            "if [ -e /dev/fd/{leaked} ]; then echo leaked > '{}'; else echo clean > '{}'; fi",
            marker.display(),
            marker.display()
        );
        let run = ClientCommandRun::new(
            Commands {
                start: command,
                ..Default::default()
            },
            Layer::All,
            dir.clone(),
        );
        let shared = Shared::new(Arc::new(|| {}), 2);
        run.start_before_launch(&shared, &interrupted());
        wait_text(&marker, "clean\n");
        // SAFETY: leaked was returned by F_DUPFD and is closed once here.
        unsafe { libc::close(leaked) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn windows_shell_does_not_keep_an_inheritable_file_open() {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
        let dir = temp_dir("handles");
        let path = dir.join("exclusive");
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        // SAFETY: the file owns this handle until after CreateProcess returns.
        unsafe {
            SetHandleInformation(
                HANDLE(file.as_raw_handle()),
                HANDLE_FLAG_INHERIT.0,
                HANDLE_FLAG_INHERIT,
            )
            .unwrap();
        }
        let release = dir.join("release");
        let script = dir.join("wait.cmd");
        std::fs::write(&script,format!("@echo off\r\nfor /L %%i in (1,1,100000) do if exist \"{}\" exit /b 0\r\nexit /b 1\r\n",release.display())).unwrap();
        let mut child = spawn_shell(&format!(r#""{}""#, script.display())).unwrap();
        drop(file);
        let reopened = File::open(&path);
        assert!(child.try_wait().unwrap().is_none());
        std::fs::write(&release, b"").unwrap();
        assert!(child.wait().unwrap().success());
        drop(reopened.unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_start_command_runs_and_reports_its_exit_code() {
        let dir = temp_dir("start-win");
        let shared = Shared::new(Arc::new(|| {}), 2);
        let marker = dir.join("marker file.txt");
        let script = dir.join("quoted script (1).cmd");
        std::fs::write(&script, "@echo %~1>%2\r\n").unwrap();
        let run = ClientCommandRun::new(
            Commands {
                start: format!(
                    r#""{}" "done now" "{}""#,
                    script.display(),
                    marker.display()
                ),
                ..Default::default()
            },
            Layer::All,
            dir.clone(),
        );
        let interrupt = nightjar_core::session::Interrupt::default();
        run.start_before_launch(&shared, &interrupt);
        wait_text(&marker, "done now\r\n");

        let failed = ClientCommandRun::new(
            Commands {
                start: "exit /b 7".into(),
                ..Default::default()
            },
            Layer::Pc,
            dir.clone(),
        );
        failed.start_before_launch(&shared, &interrupt);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let notices = std::mem::take(&mut *shared.notices.lock().unwrap());
            if notices
                .iter()
                .any(|notice| matches!(notice, Notice::ClientCommand(text) if text.contains('7')))
            {
                break;
            }
            assert!(Instant::now() < deadline, "failure notice did not arrive");
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
