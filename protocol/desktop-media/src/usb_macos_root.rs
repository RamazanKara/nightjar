//! Forwarding a USB device macOS keeps for one of its own drivers (a joystick, a gamepad, a
//! disk). libusb takes such a device from its driver only as root or with Apple's
//! `com.apple.vm.device-access` entitlement, which Nightjar's build doesn't carry. So a helper
//! that runs as root takes it ([`nightjar_desktop_usb::helper`]): it opens the device through
//! libusb as Nightjar does, which as root takes it from macOS's driver, and serves it as a
//! USB/IP server on its connection to Nightjar. The PC's tunnel is relayed to that connection
//! ([`nightjar_core::usb::UsbDevice::relay`]), as it is to Linux's usbip-host
//! ([`usb_linux`](crate::usb_linux)).
//!
//! The helper is installed once and each device is approved once, for this user, behind
//! macOS's administrator password prompt ([`authorize`]): `osascript` asks for the password
//! and runs the helper as root (AppleScript's `do shell script … with administrator
//! privileges`), Nightjar's own from its bundle to install itself, or the installed one to
//! approve another device. From then on launchd starts the installed helper whenever Nightjar
//! connects to its socket, and it takes an approved device without a prompt, by hand or for
//! the automatic attach (`usb::auto`). So a prompt comes up only for a device that has had
//! none, or when Nightjar brings a newer helper than the one installed, and the automatic
//! attach brings it up too; one still up when the stream ends goes away. The prompt is given
//! why Nightjar asks (`prompt`), which macOS 27 does not show: its prompt names Nightjar and a
//! script and nothing else, so the stream says it as well (`asking`). Asking through
//! Authorization Services instead (`AuthorizationCreate` with
//! `kAuthorizationEnvironmentPrompt`) gets the same prompt on macOS 27.2, so that is no way to
//! have the text shown either. The stream controls remove the helper and its approvals again,
//! behind the same prompt ([`remove`]); a helper that has a device then is told to end, which
//! launchd leaves to the removal, and gives the device back first.
//!
//! macOS lists the installed helper among System Settings' Login Items, where the user can
//! switch it off: launchd then drops it, and nothing listens. That stands ([`switched_off`]):
//! Nightjar says where to allow it again and asks for no password, which would have launchd
//! take the helper again with the switch still off.
//!
//! Nightjar sends the helper its request with one end of a second connection, on which it
//! reads what the helper says, into its log. The helper holds the device until Nightjar closes
//! its end (the attachment ended, or Nightjar quit or crashed), then lets go of it, which gives
//! it back to macOS's driver: macOS brings the device up again for that, as if it had been
//! unplugged and plugged in, and the automatic attach waits that out (`coming_back`). The
//! helper also watches for its device being unplugged, says so and ends, which ends the
//! attachment: the PC would keep a device that is no longer there.
//!
//! While a helper has a device, macOS gives no other program a handle to it, and libusb, in
//! Nightjar, leaves it out of its list. Nightjar knows which devices its helpers have
//! ([`held`]), and the list of devices adds those from macOS's registry: the device keeps its
//! row, with which it is detached, and the automatic attach keeps knowing that it had its
//! attach.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nightjar_core::usb::{wire, Completion, Reply, Transfer, Tunnel, UsbDevice};
use nightjar_desktop_usb::helper::{self, Answer, Request, UnixTunnel, SAYS, UNPLUGGED};

use crate::strings::{tr, trf};

/// Root, which the helper runs as, and launchd, which listens for it.
const ROOT: u32 = 0;
/// How often the wait for the prompt looks whether the stream still wants its device.
const PROMPT_POLL: Duration = Duration::from_millis(50);
/// How long the helper may take from its connection to the device's description: libusb
/// takes the device from its driver and claims every interface meanwhile.
const HANDSHAKE: Duration = Duration::from_secs(60);
/// How long after a helper let go of its device macOS may take to bring it up again for its
/// own driver: the device is missing from the list of devices meanwhile. Counted from when
/// Nightjar closes the helper's connection and again from when the helper has ended.
const COMING_BACK: Duration = Duration::from_secs(5);
/// How often the stream says again why macOS is asking, while it asks: sooner than a notice of
/// the stream goes away, so that it stays for as long as the prompt does.
const SAY_AGAIN: Duration = Duration::from_secs(3);
/// Monotonic counter so concurrent [`Staged::new`] calls in the same nanosecond never collide.
static STAGED_SEQ: AtomicU64 = AtomicU64::new(0);
/// Staged directories whose `osascript` was killed early while an administrator root child may
/// still be running against the binary; reaped after [`ABANDONED_GRACE`].
static ABANDONED_STAGED: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());
const ABANDONED_GRACE: Duration = Duration::from_secs(30);
const ORPHAN_STAGED_AGE: Duration = Duration::from_secs(60);
/// What macOS says of a background item the user switched off in System Settings' Login Items,
/// as `SMAppService.Status` numbers it (`requiresApproval`).
const REQUIRES_APPROVAL: isize = 2;
/// Held while macOS asks for the password and the helper does what it was given for: one
/// prompt at a time. Two devices attached at once would each install the helper otherwise,
/// and the second prompt's answer is not needed for what the first one's installed.
static AUTHORIZING: Mutex<()> = Mutex::new(());

/// Parses a `nightjar-usb-<pid>-<nanos>-<seq>` staged directory name created by [`Staged::new`],
/// ignoring unrelated temp entries such as `nightjar-usb-test-*`.
fn parse_staged_dir_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("nightjar-usb-")?;
    let mut parts = rest.splitn(3, '-');
    let pid: u32 = parts.next()?.parse().ok()?;
    let _nanos: u64 = parts.next()?.parse().ok()?;
    let _seq: u64 = parts.next()?.parse().ok()?;
    Some(pid)
}

fn is_dead_pid(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    let Ok(pid_t) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: Signal 0 checks process existence without delivering a signal.
    unsafe {
        libc::kill(pid_t, 0) == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
}

fn reap_abandoned(grace: Duration) {
    let now = Instant::now();
    let mut due = Vec::new();
    {
        let mut queue = ABANDONED_STAGED.lock().unwrap_or_else(PoisonError::into_inner);
        let mut idx = 0;
        while idx < queue.len() {
            if now.saturating_duration_since(queue[idx].1) >= grace {
                due.push(queue.swap_remove(idx).0);
            } else {
                idx += 1;
            }
        }
    }
    for dir in due {
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn reap_orphan_staged_dirs(temp_root: &Path, min_age: Duration) {
    let owner = me();
    let Ok(entries) = std::fs::read_dir(temp_root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(pid) = parse_staged_dir_pid(name) else { continue };
        if !is_dead_pid(pid) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() || meta.uid() != owner {
            continue;
        }
        let old_enough = meta
            .modified()
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if old_enough {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Nightjar's own helper, copied to a new directory only this user may enter, for the prompt
/// to run as root; removed with its directory when dropped (or deferred when cancelled early). A
/// copy, because macOS keeps a root program out of the user's Downloads, Documents and Desktop
/// folders, where Nightjar may be; and its bytes written anew, so that nothing of a downloaded
/// bundle's quarantine comes with it, which would keep it from running.
struct Staged(PathBuf, bool);

impl Staged {
    fn new(bundled: &Path) -> std::io::Result<Self> {
        reap_abandoned(ABANDONED_GRACE);
        reap_orphan_staged_dirs(&std::env::temp_dir(), ORPHAN_STAGED_AGE);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let seq = STAGED_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("nightjar-usb-{}-{nanos}-{seq}", std::process::id()));
        let helper = std::fs::read(bundled)?;
        // Fails when something is there already, so nothing another user made is used.
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let staged = Self(dir, false);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(staged.program())?.write_all(&helper)?;
        Ok(staged)
    }

    fn program(&self) -> PathBuf {
        self.0.join(helper::NAME)
    }

    fn defer_cleanup(&mut self) {
        self.1 = true;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.0.as_os_str().is_empty() {
            return;
        }
        if self.1 {
            // Leave the binary intact briefly so an already-launched root child isn't unlinked
            // underneath macOS's `osascript` authorization shell if `osascript` was killed early.
            ABANDONED_STAGED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((std::mem::take(&mut self.0), Instant::now()));
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

/// `text` as one word of an `sh` command line.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The `sh` command line that runs the helper `program` with `args`, which need no quoting.
fn command_line(program: &Path, args: &str) -> std::io::Result<String> {
    let program = program.to_str().ok_or_else(|| std::io::Error::other("the helper's path is not UTF-8"))?;
    Ok(format!("exec {} {args}", quoted(program)))
}

/// Starts `osascript`, which asks for an administrator's password with `text` and runs `line`
/// as root. It lives as long as what it runs, and says on its stderr how that ended.
fn ask(line: &str, text: &str) -> std::io::Result<Child> {
    let mut command = Command::new("/usr/bin/osascript");
    // The command line and the prompt go in as arguments: nothing of them is AppleScript.
    command.args(["-e", "on run argv", "-e", "do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges", "-e", "end run"]);
    command.arg(line).arg(text);
    // Its own process group: a Ctrl-C in Nightjar's terminal doesn't end the prompt. And a
    // directory root may stand in, which a folder of the user's need not be.
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0).current_dir("/");
    command.spawn()
}

/// What a prompt that was cancelled, or whose password was refused, leaves to say.
fn cancelled() -> String {
    tr("Forwarding this device needs your password, and the prompt was cancelled or failed.").to_owned()
}

/// The helper is installed and launchd does not run it, which is the user's to change: macOS
/// lists it among the background items (Login Items), where it was switched off
/// ([`switched_off`]), or it was installed a moment ago and still nothing answers.
fn not_started() -> String {
    tr("The USB helper is installed, but macOS doesn’t start it. Allow it under Login Items in System Settings > General, then try again.").to_owned()
}

/// What `osascript` said when it ended without the helper having done what it was run for. A
/// helper that ran and failed says so itself. Else the prompt was cancelled (AppleScript's error
/// -128) or the password refused (Authorization's -60005 and its neighbours), or the helper did
/// not start.
fn prompt_failure(code: Option<i32>, stderr: &str) -> String {
    eprintln!("nightjar: USB: the password prompt did not get the helper through (exit {code:?}): {}", stderr.trim());
    if let Some((_, said)) = stderr.split_once(SAYS) {
        let said: String = said.lines().next().unwrap_or_default().trim().chars().take(300).collect();
        if said.starts_with(helper::NOT_LOADED) { return not_started(); }
        return trf("The USB helper could not be started: {}", &[&said]);
    }
    if stderr.contains("(-128)") || stderr.contains("(-600") { return cancelled(); }
    let said = stderr.split_once("execution error: ").map_or(stderr, |(_, said)| said);
    let said: String = said.lines().next().unwrap_or_default().trim().chars().take(300).collect();
    trf("The USB helper could not be started: {}", &[&said])
}

/// Asks for an administrator's password with `text` and runs `line` as root ([`ask`]), and
/// waits for that to end ([`answered`]).
fn prompted(line: &str, text: &str, wanted: &dyn Fn() -> bool) -> Result<(), String> {
    // Another device's prompt may have outlived this stream.
    if !wanted() { return Err(tr("The stream ended.").to_owned()); }
    answered(ask(line, text), wanted)
}

fn prompted_staged(staged: &mut Staged, line: &str, text: &str, wanted: &dyn Fn() -> bool) -> Result<(), String> {
    if !wanted() { return Err(tr("The stream ended.").to_owned()); }
    answered_inner(ask(line, text), wanted, Some(staged))
}

/// Waits for the prompt `asking` to end, for as long as its device is `wanted`: a prompt still
/// up when the stream ends goes away, instead of asking for a device nothing forwards any more.
/// What failed, for the user.
fn answered(asking: std::io::Result<Child>, wanted: &dyn Fn() -> bool) -> Result<(), String> {
    answered_inner(asking, wanted, None)
}

fn answered_inner(asking: std::io::Result<Child>, wanted: &dyn Fn() -> bool, mut staged: Option<&mut Staged>) -> Result<(), String> {
    let failed = |e: std::io::Error| trf("The USB helper could not be started: {}", &[&e]);
    let mut asking = asking.map_err(failed)?;
    let status = loop {
        match asking.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if wanted() => std::thread::sleep(PROMPT_POLL),
            ended => {
                if let Some(s) = staged.as_deref_mut() {
                    s.defer_cleanup();
                }
                let _ = asking.kill();
                let _ = asking.wait();
                return Err(ended.map_or_else(failed, |_| tr("The stream ended.").to_owned()));
            }
        }
    };
    if status.success() { return Ok(()); }
    let mut said = String::new();
    if let Some(mut stderr) = asking.stderr.take() { let _ = stderr.read_to_string(&mut said); }
    Err(prompt_failure(status.code(), &said))
}

/// The devices helpers were asked for and have not given back, by busid, each with the number
/// of its asking: macOS hands no other program a device a helper has, so libusb, in Nightjar,
/// lists none of them ([`held`]).
static HELD: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
/// Numbers each asking of a helper, for [`HELD`].
static NEXT_HOLD: AtomicU64 = AtomicU64::new(1);

/// A helper is asked for the device at `busid`: the asking's number, for [`hold_ends`].
fn hold_begins(busid: &str) -> u64 {
    let hold = NEXT_HOLD.fetch_add(1, Ordering::Relaxed);
    HELD.lock().unwrap_or_else(PoisonError::into_inner).push((busid.to_owned(), hold));
    hold
}

/// The helper of asking `hold` did not take its device, was told to give it back, or ended.
/// A later asking for the same device stays.
fn hold_ends(hold: u64) {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).retain(|(_, of)| *of != hold);
}

/// The devices a helper of this Nightjar has now, by busid: plugged in, though libusb lists
/// none of them while it does. The list of devices adds them from macOS's registry.
pub(crate) fn held() -> Vec<String> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).iter().map(|(busid, _)| busid.clone()).collect()
}

/// The devices helpers gave back, by busid, and until when each may be missing from the list
/// of devices.
static BACK_BY: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
/// The devices unplugged while a helper had them, by busid, until the automatic attach hears
/// ([`take_unplugged`]).
static UNPLUGGED_HERE: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Unique id for each active password prompt in [`ASKING`].
static NEXT_ASKING_ID: AtomicU64 = AtomicU64::new(1);
/// Active macOS password prompts: `(id, why, last_said)` ([`asking`]).
static ASKING: Mutex<Vec<(u64, String, Option<Instant>)>> = Mutex::new(Vec::new());

/// Registers a prompt notice in [`ASKING`] for the lifetime of an [`open`] attempt, removing
/// only its own entry on return or unwind so concurrent opens never clobber one another.
struct AskingGuard(u64);

impl AskingGuard {
    fn new(why: String) -> Self {
        let id = NEXT_ASKING_ID.fetch_add(1, Ordering::Relaxed);
        ASKING.lock().unwrap_or_else(PoisonError::into_inner).push((id, why, None));
        Self(id)
    }
}

impl Drop for AskingGuard {
    fn drop(&mut self) {
        ASKING.lock().unwrap_or_else(PoisonError::into_inner).retain(|(id, _, _)| *id != self.0);
    }
}

/// A helper is letting go of the device at `busid`, or has: macOS brings the device up again
/// from now. Not when the device is `gone`: one that was unplugged does not come back.
fn gave_back(busid: &str, gone: &AtomicBool) {
    let mut back = BACK_BY.lock().unwrap_or_else(PoisonError::into_inner);
    if gone.load(Ordering::SeqCst) { return; }
    back.retain(|(at, _)| at != busid);
    back.push((busid.to_owned(), Instant::now() + COMING_BACK));
}

/// The helper said that the device at `busid` was unplugged: it is `gone`, and not on its way
/// back to macOS's driver, whichever of this and [`gave_back`] comes first.
fn unplugged(busid: &str, gone: &AtomicBool) {
    {
        let mut back = BACK_BY.lock().unwrap_or_else(PoisonError::into_inner);
        gone.store(true, Ordering::SeqCst);
        back.retain(|(at, _)| at != busid);
    }
    let mut left = UNPLUGGED_HERE.lock().unwrap_or_else(PoisonError::into_inner);
    if !left.iter().any(|at| at == busid) { left.push(busid.to_owned()); }
}

/// Whether a device a helper gave back may still be missing from the list of devices: macOS
/// brings it up again for its own driver, as if it had been unplugged and plugged in. The
/// automatic attach waits that out, so that it takes neither for a plug-in.
pub(crate) fn coming_back() -> bool {
    let (mut back, now) = (BACK_BY.lock().unwrap_or_else(PoisonError::into_inner), Instant::now());
    back.retain(|(_, by)| now < *by);
    !back.is_empty()
}

/// The devices that were unplugged while a helper had them, by busid, since this was last
/// asked: each may be plugged in again before the automatic attach has seen it missing, and is
/// then one to attach.
pub(crate) fn take_unplugged() -> Vec<String> {
    std::mem::take(&mut *UNPLUGGED_HERE.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Why macOS is asking for the password, for the stream to say now: once when the prompt comes
/// up and every [`SAY_AGAIN`] while it stays, None otherwise.
pub fn asking() -> Option<String> {
    let mut asking = ASKING.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, why, said) = asking.last_mut()?;
    if said.is_some_and(|at| at.elapsed() < SAY_AGAIN) { return None; }
    *said = Some(Instant::now());
    Some(why.clone())
}

/// Writes what the helper says on `log`, its stderr, to Nightjar's log until the helper ends:
/// the thread that does. A helper that `has` the device has given it back by then, and says
/// something only when serving it went wrong, or when the device was unplugged, which makes it
/// `gone`.
fn log_helper(log: UnixStream, busid: &str, hold: u64, has: Arc<AtomicBool>, gone: Arc<AtomicBool>) -> Option<std::thread::JoinHandle<()>> {
    let name = busid.to_owned();
    let spawned = std::thread::Builder::new().name("usb-helper-log".into()).spawn(move || {
        let (mut reader, mut line, mut complained) = (BufReader::new(log), Vec::new(), false);
        while reader.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
            let said = String::from_utf8_lossy(&line).trim().to_owned();
            line.clear();
            if said.strip_prefix(SAYS).is_some_and(|what| what.trim() == UNPLUGGED) {
                eprintln!("nightjar: USB {name}: unplugged; the helper ends, and its attachment with it");
                unplugged(&name, &gone);
            } else if !said.is_empty() {
                eprintln!("nightjar: USB {name}: the helper: {said}");
                complained |= has.load(Ordering::SeqCst);
            }
        }
        // However it ended (Nightjar closed its connection, a signal, a crash), the device
        // it had goes back to macOS's driver now, unless it was unplugged.
        hold_ends(hold);
        if has.load(Ordering::SeqCst) { gave_back(&name, &gone); }
        match (has.load(Ordering::SeqCst) && !gone.load(Ordering::SeqCst), complained) {
            (false, _) => {}
            (true, false) => eprintln!("nightjar: USB {name}: back with macOS's driver"),
            (true, true) => eprintln!("nightjar: USB {name}: the helper ended after what it said; if macOS doesn't see the device, unplug it and plug it in again"),
        }
    });
    spawned.inspect_err(|e| eprintln!("nightjar: USB {busid}: no thread for what the helper says: {e}")).ok()
}

/// What stands between a device and the installed helper taking it, which an administrator
/// can change ([`authorize`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Needs {
    /// No helper answers, or one of another version than this Nightjar's: this one's is
    /// installed, and the device approved with it.
    Helper,
    /// The helper has no approval of this device for this user.
    Approval,
}

/// Why the helper does not hold the device.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// An administrator has to allow it first.
    Needs(Needs),
    /// It failed, as the user reads it.
    Failed(String),
}

// ServiceManagement, for its `SMAppService` class, which is asked by name.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// What macOS says of the launchd job `plist` describes, as a background item of System
/// Settings' Login Items: `SMAppService.statusForLegacyPlist(at:)`, which asks the user
/// nothing and changes nothing. None when it can't be asked.
fn background_item_status(plist: &Path) -> Option<isize> {
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    /// `NSUTF8StringEncoding`.
    const UTF8: usize = 4;
    let path = plist.to_str()?;
    let service = AnyClass::get("SMAppService")?;
    objc2::rc::autoreleasepool(|_| {
        // SAFETY: the messages are sent as Foundation and ServiceManagement declare them. The
        // string is made from `path`'s bytes, which it copies, and is this function's to
        // release; the URL is the pool's, which outlives its use.
        unsafe {
            let text: *mut AnyObject = msg_send![class!(NSString), alloc];
            let text: *mut AnyObject = msg_send![text, initWithBytes: path.as_ptr().cast::<std::ffi::c_void>(), length: path.len(), encoding: UTF8];
            if text.is_null() { return None; }
            let url: *mut AnyObject = msg_send![class!(NSURL), fileURLWithPath: text];
            let status: Option<isize> = if url.is_null() { None } else { Some(msg_send![service, statusForLegacyURL: url]) };
            let _: () = msg_send![text, release];
            status
        }
    })
}

/// Whether the user switched Nightjar's installed helper off in System Settings' Login Items.
/// macOS then does not start it, and what the user set there stands.
fn switched_off() -> bool {
    background_item_status(Path::new(helper::PLIST)) == Some(REQUIRES_APPROVAL)
}

/// What the helper's refusal comes to when the helper may be `switched_off`. No helper
/// answering is then no reason to ask for the password, which would install it over the one
/// that is there and have launchd take it again against the switch: it is what failed, and the
/// user is told where to allow the helper.
fn standing(refused: Refused, switched_off: impl FnOnce() -> bool) -> Refused {
    match refused {
        Refused::Needs(Needs::Helper) if switched_off() => Refused::Failed(not_started()),
        other => other,
    }
}

/// What became of the connection to the helper when `e` is what writing to it or reading from
/// it failed with. It closed with nothing said: launchd took it and had no helper to start for
/// it, or the helper ended before it answered, which installing it again is what can help.
fn hung_up(e: std::io::Error) -> Refused {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    if matches!(e.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | UnexpectedEof) { return Refused::Needs(Needs::Helper); }
    Refused::Failed(trf("The device could not be opened: {}", &[&e]))
}

/// What the helper's refusal (a kind and libusb's words) is to the user.
fn refusal(why: &str) -> String {
    let (kind, words) = why.split_once(' ').unwrap_or((why, ""));
    match kind {
        "unplugged" => tr("The device was unplugged.").to_owned(),
        "busy" => tr("Another driver or program holds the device.").to_owned(),
        _ => trf("The device could not be taken from macOS: {}.", &[&words.trim()]),
    }
}

/// Hears from the helper whether it has the device, then imports it as the PC's driver would:
/// the helper's USB/IP server answers with the device as it opened it.
fn handshake(mut stream: &UnixStream, busid: &str, ids: (u16, u16)) -> Result<wire::Device, Refused> {
    let failed = |e: std::io::Error| Refused::Failed(trf("The device could not be opened: {}", &[&e]));
    // macOS refuses a timeout on a connection the other end has closed already, as a helper
    // that could not take the device has; its last words are still there to read.
    let (line, _) = helper::receive_line(stream, HANDSHAKE).map_err(hung_up)?;
    let _ = stream.set_read_timeout(Some(HANDSHAKE));
    match Answer::parse(&line) {
        Answer::Held => {}
        Answer::Refused(why) => return Err(Refused::Failed(refusal(&why))),
        Answer::Unapproved => return Err(Refused::Needs(Needs::Approval)),
        Answer::Mismatch => return Err(Refused::Needs(Needs::Helper)),
    }
    let request = wire::import_request(busid).ok_or_else(|| Refused::Failed(tr("The device was unplugged.").to_owned()))?;
    stream.write_all(&request).map_err(failed)?;
    let mut head = [0; wire::OP_HEADER_BYTES];
    stream.read_exact(&mut head).map_err(failed)?;
    let head = wire::OpHeader::decode(&head);
    let wrong = |what: String| Refused::Failed(trf("The device could not be opened: {}", &[&what]));
    if head.code != wire::OP_REP_IMPORT { return Err(wrong(format!("unexpected USB/IP reply {:#06x}", head.code))); }
    if head.status != 0 { return Err(wrong(format!("USB/IP import refused (status {})", head.status))); }
    let mut device = [0; wire::DEVICE_BYTES];
    stream.read_exact(&mut device).map_err(failed)?;
    let described = wire::Device::decode(&device).filter(|d| d.busid == busid && (d.vendor, d.product) == ids);
    let described = described.ok_or_else(|| wrong("the helper holds another device".to_owned()))?;
    // The relay waits on this connection for as long as the PC sends nothing.
    stream.set_read_timeout(None).map_err(failed)?;
    Ok(described)
}

/// A device the helper holds as root, which it serves to the PC on the connection relayed to
/// the tunnel.
pub struct Root {
    busid: String,
    described: wire::Device,
    class: u8,
    /// Nightjar's end of the connection the helper serves the device on.
    connection: Arc<UnixTunnel>,
    relayed: AtomicBool,
    released: AtomicBool,
    /// The helper said that the device was unplugged.
    gone: Arc<AtomicBool>,
    /// The number of the asking that got the device ([`HELD`]).
    hold: u64,
    /// The thread that logs what the helper says, which ends when the helper has.
    ended: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Root {
    /// Gives the device back: closing Nightjar's end ends the helper's server, and the helper
    /// lets go of the device and ends. `wait` waits for that (tests). False when it was given
    /// back before.
    fn release(&self, wait: bool) -> bool {
        if self.released.swap(true, Ordering::SeqCst) { return false; }
        hold_ends(self.hold);
        gave_back(&self.busid, &self.gone);
        self.connection.close();
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let (true, Some(ended)) = (wait, ended) { let _ = ended.join(); }
        true
    }
}

impl UsbDevice for Root {
    fn describe(&self) -> wire::Device {
        self.described.clone()
    }

    fn class(&self) -> u8 {
        self.class
    }

    fn submit(&self, _: Transfer, done: Completion) {
        // Never called: the server relays the tunnel to the helper instead.
        done.complete(Reply::failed(wire::EPROTO));
    }

    fn unlink(&self, _: u32) {}

    fn close(&self) {
        self.release(false);
    }

    fn relay(&self) -> Option<std::io::Result<Arc<dyn Tunnel>>> {
        if self.relayed.swap(true, Ordering::SeqCst) {
            return Some(Err(std::io::Error::other("the device was served once already")));
        }
        Some(Ok(self.connection.clone()))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        self.release(false);
    }
}

/// Asks the helper `connect` reaches, which must be `uid`'s, to take the device at `busid`,
/// whose class is `class`, and holds it until the returned device closes or drops. Nothing is
/// asked of the user: a helper that is not there or does not have the device approved says
/// what it [`Needs`].
fn open_with(busid: &str, ids: (u16, u16), class: u8, uid: u32, connect: impl FnOnce() -> std::io::Result<UnixStream>) -> Result<Arc<Root>, Refused> {
    let failed = |e: std::io::Error| Refused::Failed(trf("The device could not be opened: {}", &[&e]));
    // Nothing listens: no helper is installed, or macOS was told not to run it.
    let stream = connect().map_err(|e| {
        eprintln!("nightjar: USB {busid}: no helper listens ({e})");
        Refused::Needs(Needs::Helper)
    })?;
    // Only root can have made the helper's socket where it is; whoever listens there is asked.
    if helper::peer_uid(&stream) != Some(uid) {
        return Err(Refused::Failed(trf("The device could not be opened: {}", &[&"the helper's socket is not the system's"])));
    }
    // What the helper says comes on a connection of its own, whose other end goes to it with
    // the request.
    let (log, theirs) = UnixStream::pair().map_err(failed)?;
    let request = Request { busid: busid.to_owned(), ids };
    helper::send_with_fd(&stream, request.line().as_bytes(), theirs.as_raw_fd()).map_err(hung_up)?;
    drop(theirs);
    let (has, gone) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    // From here the helper may have the device, which libusb then no longer lists.
    let hold = hold_begins(busid);
    let ended = log_helper(log, busid, hold, has.clone(), gone.clone());
    let described = handshake(&stream, busid, ids).inspect_err(|_| {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        hold_ends(hold);
    })?;
    let connection = UnixTunnel::new(stream).map_err(failed).inspect_err(|_| {
        eprintln!("nightjar: USB {busid}: the helper's connection could not be shared between threads");
        hold_ends(hold);
    })?;
    has.store(true, Ordering::SeqCst);
    eprintln!("nightjar: USB {busid}: the helper has it, as root");
    Ok(Arc::new(Root { busid: busid.to_owned(), described, class, connection: Arc::new(connection), relayed: AtomicBool::new(false), released: AtomicBool::new(false), gone, hold, ended: Mutex::new(ended) }))
}

/// What macOS's password prompt is given to say, and the stream says while it is up
/// ([`asking`]; macOS 27's prompt shows none of it): what Nightjar wants with the device called
/// `name`, why that takes an administrator, when macOS gets the device back, and that the
/// password is not asked for again for this device. When the automatic attach asks
/// (`!by_hand`), nothing the user just did explains the prompt, so it says that too, and what
/// cancelling does.
fn prompt(name: &str, by_hand: bool) -> String {
    let why = trf("Nightjar wants to forward {} to the PC. macOS is using it, and only an administrator can take a device from macOS. macOS gets it back when you detach it or the stream ends.", &[&name]);
    let once = tr("Approval installs Nightjar’s USB helper if needed. Any app running under your account can then access devices of this model without another prompt.");
    if by_hand { return format!("{why} {once}"); }
    format!("{why} {once} {}", tr("Nightjar asks because this device comes along by itself. Cancel to leave it with macOS."))
}

/// Nightjar's own helper, beside Nightjar in its bundle.
fn bundled() -> Result<PathBuf, String> {
    let program = std::env::current_exe().map(|nightjar| nightjar.with_file_name(helper::NAME));
    // The hardware check below runs in the test binary, which is no Nightjar: it names one.
    #[cfg(test)]
    let program = std::env::var_os("NIGHTJAR_USB_HELPER").map_or(program, |named| Ok(PathBuf::from(named)));
    let program = program.map_err(|e| trf("The USB helper could not be started: {}", &[&e]))?;
    if program.is_file() { Ok(program) } else { Err(trf("The USB helper could not be started: {}", &[&format!("{} is missing", program.display())])) }
}

/// The user Nightjar runs as, whom a device is approved for and whom the helper sees connect.
fn me() -> u32 {
    // SAFETY: geteuid has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

/// Has an administrator allow what `needs` names for the device `ids`, behind macOS's password
/// prompt, which says `text`: Nightjar's own helper installs itself and approves the device,
/// or the installed one, which is root's own file, approves it. Blocks while the password is
/// asked for, as long as the device is `wanted`.
fn authorize(needs: Needs, ids: (u16, u16), text: &str, wanted: &dyn Fn() -> bool) -> Result<(), String> {
    let failed = |e: std::io::Error| trf("The USB helper could not be started: {}", &[&e]);
    let approval = format!("{} {}", me(), helper::ids_text(ids));
    match needs {
        Needs::Approval if helper::Layout::system().trusted_helper() => {
            prompted(&command_line(Path::new(helper::INSTALLED), &format!("approve {approval}")).map_err(failed)?, text, wanted)
        }
        Needs::Helper | Needs::Approval => {
            let mut staged = Staged::new(&bundled()?).map_err(failed)?;
            let line = command_line(&staged.program(), &format!("install {approval}")).map_err(failed)?;
            prompted_staged(&mut staged, &line, text, wanted)
        }
    }
}

/// Takes `local`, which libusb lists as `device` and macOS refuses to hand over, through the
/// helper that runs as root. Nothing is asked when the helper is installed and has the device
/// approved for this user. Else macOS asks for an administrator's password, once for the
/// device, also when the automatic attach started this (`!by_hand`), and for as long as the
/// device is `wanted`. The prompt counts ([`crate::usb::note_password_asked`]): when the
/// attach fails after it, here or later, the automatic attach leaves the device alone.
pub(crate) fn open(device: &rusb::Device<rusb::Context>, local: &crate::usb::Local, by_hand: bool, wanted: &dyn Fn() -> bool) -> Result<Arc<dyn UsbDevice>, String> {
    // bDeviceClass, or the first interface's class when that is 0.
    let class = match device.device_descriptor().map_or(0, |descriptor| descriptor.class_code()) {
        0 => device.active_config_descriptor().ok().and_then(|config| config.interfaces().next().and_then(|interface| interface.descriptors().next().map(|setting| setting.class_code()))).unwrap_or(0),
        class => class,
    };
    let ids = (local.vid, local.pid);
    let take = || open_with(&local.busid, ids, class, ROOT, || UnixStream::connect(helper::SOCKET)).map_err(|refused| standing(refused, || {
        let off = switched_off();
        if off { eprintln!("nightjar: USB {}: the helper is switched off in System Settings' Login Items; nothing is asked", local.busid); }
        off
    }));
    let held = open_asking(take, |needs| {
        let text = prompt(&local.name, by_hand);
        eprintln!("nightjar: USB {}: macOS keeps it for a driver and the helper may not take it yet ({needs:?}); asking for the password{}", local.busid, if by_hand { "" } else { ", for the automatic attach" });
        let _asking = AskingGuard::new(text.clone());
        authorize(needs, ids, &text, wanted)
    });
    Ok(held? as Arc<dyn UsbDevice>)
}

/// Has the helper `take` the device, and when an administrator has to allow that first, has
/// `authorize` ask for it and the helper take the device again. That prompt counts
/// ([`crate::usb::note_password_asked`]). One prompt is up at a time ([`AUTHORIZING`]): an
/// attach that had to wait for another's has the helper take its device again first, which
/// that prompt may have installed.
fn open_asking(take: impl Fn() -> Result<Arc<Root>, Refused>, authorize: impl FnOnce(Needs) -> Result<(), String>) -> Result<Arc<Root>, String> {
    let taken = || match take() {
        Ok(held) => Ok(Ok(held)),
        Err(Refused::Failed(why)) => Ok(Err(why)),
        Err(Refused::Needs(needs)) => Err(needs),
    };
    let mut needs = match taken() {
        Ok(done) => return done,
        Err(needs) => needs,
    };
    let _one_prompt = match AUTHORIZING.try_lock() {
        Ok(alone) => alone,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            let waited = AUTHORIZING.lock().unwrap_or_else(PoisonError::into_inner);
            needs = match taken() {
                Ok(done) => return done,
                Err(needs) => needs,
            };
            waited
        }
    };
    crate::usb::note_password_asked();
    authorize(needs)?;
    match take() {
        Ok(held) => Ok(held),
        Err(Refused::Failed(why)) => Err(why),
        // Installed and approved a moment ago, and still nothing takes the device.
        Err(Refused::Needs(_)) => Err(not_started()),
    }
}

/// Whether a helper is installed, which the stream controls then offer to remove.
pub(crate) fn installed() -> bool {
    helper::Layout::system().installed()
}

/// Removes the helper and every approval, behind macOS's administrator password prompt, which
/// the stream explains while it is up ([`asking`]). The installed helper removes itself, or
/// Nightjar's own what is left of one. A device the helper holds goes back to macOS.
pub(crate) fn remove(wanted: &dyn Fn() -> bool) -> Result<(), String> {
    let failed = |e: std::io::Error| trf("The USB helper could not be started: {}", &[&e]);
    let text = tr("Nightjar wants to remove its USB helper and forget the devices you allowed it. Only an administrator can do that.").to_owned();
    // After a prompt that installs the helper or allows it a device, not beside it.
    let _one_prompt = AUTHORIZING.lock().unwrap_or_else(PoisonError::into_inner);
    let _asking = AskingGuard::new(text.clone());
    let installed = Path::new(helper::INSTALLED);
    let removed = if helper::Layout::system().trusted_helper() {
        prompted(&command_line(installed, "remove").map_err(failed)?, &text, wanted)
    } else {
        let mut staged = Staged::new(&bundled()?).map_err(failed)?;
        let line = command_line(&staged.program(), "remove").map_err(failed)?;
        prompted_staged(&mut staged, &line, &text, wanted)
    };
    // A prompt the user cancelled leaves the helper where it is, and nothing to say.
    removed.or_else(|why| if why == cancelled() { Ok(()) } else { Err(why) })
}

#[cfg(test)]
mod tests;
