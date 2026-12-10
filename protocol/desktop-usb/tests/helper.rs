//! The built `nightjar-usb-helper`, started as launchd starts it for a connection to its
//! socket: with the connection as its stdin, stdout and stderr. It runs as the user here, with
//! the Mac's own list of approved devices, so it is asked for a device no Mac has approved.
#![cfg(target_os = "macos")]

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use nightjar_desktop_usb::helper::{self, Answer, Layout, Request, EXIT_REFUSED, EXIT_USAGE, SAYS, VERSION};

/// A vendor and product no device has, which nobody approved.
const NOBODYS: (u16, u16) = (0xffff, 0xfffe);

/// The helper as launchd starts it for one connection, and Nightjar's end of that connection.
fn started() -> (UnixStream, Child) {
    started_from(env!("CARGO_BIN_EXE_nightjar-usb-helper").as_ref())
}

/// The same of the helper at `program`.
fn started_from(program: &std::path::Path) -> (UnixStream, Child) {
    let (ours, _, helper) = connected(program);
    (ours, helper)
}

/// The helper at `program` as launchd starts it, with both ends of its connection: Nightjar's
/// and the one the helper reads.
fn connected(program: &std::path::Path) -> (UnixStream, UnixStream, Child) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let end = || Stdio::from(OwnedFd::from(theirs.try_clone().unwrap()));
    let helper = Command::new(program).arg("serve").stdin(end()).stdout(end()).stderr(end()).spawn().unwrap();
    (ours, theirs, helper)
}

/// How much of what Nightjar sent the helper has yet to read from `theirs`, its end.
fn unread(theirs: &UnixStream) -> libc::c_int {
    let mut unread = 0;
    // SAFETY: FIONREAD writes one int, the bytes waiting to be read, through the pointer.
    assert_eq!(unsafe { libc::ioctl(theirs.as_raw_fd(), libc::FIONREAD, &raw mut unread) }, 0);
    unread
}

/// A folder of this check's own, removed with it.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("nightjar-usb-helper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Sends `line` as Nightjar sends its request, with a connection for what the helper says:
/// the helper's answer, what it said and its exit code.
fn asked(line: &str) -> (Answer, String, Option<i32>) {
    let (mut ours, mut helper) = started();
    let (mut log, theirs) = UnixStream::pair().unwrap();
    log.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    helper::send_with_fd(&ours, line.as_bytes(), theirs.as_raw_fd()).unwrap();
    drop(theirs);
    let mut answer = String::new();
    ours.read_to_string(&mut answer).unwrap();
    let mut said = String::new();
    log.read_to_string(&mut said).unwrap();
    (Answer::parse(&answer), said, helper.wait().unwrap().code())
}

#[test]
fn a_device_nobody_approved_is_refused_and_the_helper_says_so_where_nightjar_logs_it() {
    let request = Request { busid: "1-4".to_owned(), ids: NOBODYS };
    let (answer, said, code) = asked(&request.line());
    assert_eq!((answer, code), (Answer::Unapproved, Some(EXIT_REFUSED)));
    assert_eq!(said, format!("{SAYS} no administrator approved ffff:fffe for the user who asks\n"));
}

#[test]
fn a_request_of_another_version_is_answered_with_a_mismatch() {
    let (answer, said, code) = asked(&format!("{} hold 1-4 ffff:fffe\n", VERSION + 1));
    assert_eq!((answer, code), (Answer::Mismatch, Some(EXIT_USAGE)));
    assert!(said.starts_with(SAYS), "{said:?}");
    // Nothing but the one request is one.
    let (answer, _, code) = asked("install 501 ffff:fffe\n");
    assert_eq!((answer, code), (Answer::Mismatch, Some(EXIT_USAGE)));
}

#[test]
fn a_program_that_connects_and_says_nothing_is_let_go() {
    let (ours, mut helper) = started();
    drop(ours);
    assert_eq!(helper.wait().unwrap().code(), Some(helper::EXIT_BROKE));
}

#[test]
fn run_by_hand_it_does_nothing() {
    let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_nightjar-usb-helper")).args(args).stdin(Stdio::null()).output().unwrap();
    let by_hand = run(&["serve"]);
    assert_eq!(by_hand.status.code(), Some(EXIT_USAGE));
    assert!(String::from_utf8_lossy(&by_hand.stderr).starts_with(SAYS));
    assert_eq!(run(&[]).status.code(), Some(EXIT_USAGE));
    assert_eq!(String::from_utf8_lossy(&run(&["--version"]).stdout).trim(), VERSION.to_string());
    // SAFETY: geteuid has no preconditions and always succeeds.
    if unsafe { libc::geteuid() } != 0 {
        // Installing, approving and removing take root.
        for args in [&["install", "501", "ffff:fffe"][..], &["approve", "501", "ffff:fffe"], &["remove"]] {
            assert_eq!(run(args).status.code(), Some(EXIT_REFUSED), "{args:?}");
        }
    }
}

#[test]
fn removing_the_helper_ends_one_that_is_still_on_a_connection() {
    // launchd ends no helper it started for a connection when their job goes, so the removal
    // tells each to end. Installed under a folder of the check's own, as the user.
    let scratch = Scratch::new("removal");
    let installed = scratch.0.join(helper::INSTALLED.trim_start_matches('/'));
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_nightjar-usb-helper"), &installed).unwrap();
    // One that launchd started and that waits on its connection, as one that serves a device
    // does; and one that is not installed there, which is none of the removal's.
    let (mut ours, its_end, mut serving) = connected(&installed);
    let (theirs, mut other) = started();
    // Once it reads its connection, which is when a signal no longer ends it at once: the
    // start of a request that never ends.
    std::io::Write::write_all(&mut ours, b"1").unwrap();
    let by = std::time::Instant::now() + Duration::from_secs(10);
    while unread(&its_end) > 0 {
        assert!(std::time::Instant::now() < by, "the helper never read its connection");
        std::thread::sleep(Duration::from_millis(2));
    }
    let asked = std::time::Instant::now();
    assert_eq!(Layout::under(&scratch.0).remove(), Ok(()));
    // It ended by itself, as it does to give its device back first: no signal killed it.
    let ended = serving.try_wait().unwrap().expect("the removal waits for the helper to end");
    assert!(ended.code().is_some(), "{ended:?}");
    assert!(asked.elapsed() < Duration::from_secs(2), "it would have ended by itself after its wait for a request");
    assert!(!installed.exists());
    assert_eq!(other.try_wait().unwrap(), None, "a helper installed elsewhere is left alone");
    drop((ours, theirs));
    other.wait().unwrap();
}
