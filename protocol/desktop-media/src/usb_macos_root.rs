//! Forwarding a USB device macOS keeps for one of its own drivers (a joystick, a gamepad, a
//! disk). libusb takes such a device from its driver only as root or with Apple's
//! `com.apple.vm.device-access` entitlement, which Nightjar's build doesn't carry. So Nightjar
//! starts itself once more as root, behind macOS's administrator password prompt, to hold that
//! one device: the helper ([`helper`]) opens it through libusb as Nightjar does, which as root
//! takes it from macOS's driver, and serves it as a USB/IP server on a connection back to
//! Nightjar. The PC's tunnel is relayed to that connection
//! ([`nightjar_core::usb::UsbDevice::relay`]), as it is to Linux's usbip-host
//! ([`usb_linux`](crate::usb_linux)).
//!
//! `osascript` asks for the password and runs the helper (AppleScript's `do shell script … with
//! administrator privileges`): every time, and nothing is installed. So the automatic attach
//! brings the prompt up too (`usb::auto`), and a prompt still up when the stream ends goes
//! away. The prompt is given why Nightjar asks (`prompt`), which macOS 27 does not show: its
//! prompt names Nightjar and a script and nothing else, so the stream says it as well
//! (`asking`). Asking through Authorization Services instead (`AuthorizationCreate` with
//! `kAuthorizationEnvironmentPrompt`) gets the same prompt on macOS 27.2, so that is no way to
//! have the text shown either. A command run that way gets none of Nightjar's
//! descriptors, so the helper connects to a Unix socket Nightjar listens on in a directory only
//! the user may enter; Nightjar takes the helper's two connections, from root only, and removes
//! the socket. The first carries what the helper says, into Nightjar's log; the second is the
//! device's. `osascript` waits for what it runs, busily, so the helper it runs only makes the
//! connections and starts the one that holds the device, with them as its stdin and stderr, and
//! ends, and `osascript` with it. That helper holds the device until Nightjar closes its end
//! (the attachment ended, or Nightjar quit or crashed), then lets go of it, which gives it back
//! to macOS's driver: macOS brings the device up again for that, as if it had been unplugged
//! and plugged in, and the automatic attach waits that out (`coming_back`). The helper also
//! watches for its device being unplugged (`watch`), says so and ends, which ends the
//! attachment: the PC would keep a device that is no longer there. The helper is given its one
//! device on the command line the password allowed and takes no other request, so a program
//! that reaches the socket gets nothing from it.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use nightjar_core::usb::{serve, wire, Completion, Reply, Transfer, Tunnel, UsbDevice};

use crate::strings::{tr, trf};

/// The first argument of a Nightjar started as the helper.
pub const FLAG: &str = "--usb-hold";
/// What starts each line the helper writes to its stderr, which `osascript` hands on when the
/// helper fails: it tells a helper's failure from a prompt that never ran it.
const SAYS: &str = "nightjar --usb-hold:";
/// In place of the socket's path, on the command line of the helper that holds the device: its
/// connections are its stdin (the device's) and its stderr (what it says).
const INHERITED: &str = "-";
/// The helper's first line on the connection once it has the device.
const HELD: &str = "held";
/// What starts that line when it could not take the device; a kind and libusb's words follow.
const REFUSED: &str = "refused";
/// The socket's name in its directory.
const SOCKET: &str = "usb";
/// The bytes of `sockaddr_un.sun_path` on macOS, with its NUL.
const SUN_PATH: usize = 104;
/// Root, which the helper runs as.
const ROOT: u32 = 0;
/// How often the wait for the helper's connection looks whether the prompt went away.
const ACCEPT_POLL: Duration = Duration::from_millis(50);
/// How long the helper may take from its connection to the device's description: libusb
/// takes the device from its driver and claims every interface meanwhile.
const HANDSHAKE: Duration = Duration::from_secs(60);
/// How long after a helper let go of its device macOS may take to bring it up again for its
/// own driver: the device is missing from the list of devices meanwhile. Counted from when
/// Nightjar closes the helper's connection and again from when the helper has ended.
const COMING_BACK: Duration = Duration::from_secs(5);
/// What the helper says, after [`SAYS`], when its device was unplugged, before it ends.
const UNPLUGGED: &str = "the device was unplugged";
/// How often the helper looks whether its device is still plugged in, and how many looks in a
/// row must miss it: one alone may come while the device is only being reset.
const WATCH: Duration = Duration::from_millis(200);
const WATCH_MISSES: u32 = 2;
/// How often the stream says again why macOS is asking, while it asks: sooner than a notice of
/// the stream goes away, so that it stays for as long as the prompt does.
const SAY_AGAIN: Duration = Duration::from_secs(3);
/// The helper's exit codes: its command line is not one, Nightjar's socket can't be reached,
/// the device could not be taken, serving it broke.
const EXIT_USAGE: i32 = 64;
const EXIT_NO_SOCKET: i32 = 69;
const EXIT_REFUSED: i32 = 1;
const EXIT_BROKE: i32 = 2;

/// The connection between Nightjar and its helper, as the USB/IP server and the relay use one.
struct UnixTunnel {
    reader: UnixStream,
    writer: Mutex<UnixStream>,
}

impl UnixTunnel {
    fn new(stream: UnixStream) -> std::io::Result<Self> {
        Ok(Self { writer: Mutex::new(stream.try_clone()?), reader: stream })
    }
}

impl Tunnel for UnixTunnel {
    fn read(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        loop {
            match (&self.reader).read(bytes) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }

    fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner).write_all(bytes)
    }

    /// A shutdown wakes a read blocked on a Unix socket, which then reads its end.
    fn close(&self) {
        let _ = self.reader.shutdown(std::net::Shutdown::Both);
    }
}

/// Monotonic counter so concurrent [`Private::new`] calls in the same nanosecond never collide.
static PRIVATE_SEQ: AtomicU64 = AtomicU64::new(0);

/// A new directory only this user may enter, removed with what is in it when dropped.
struct Private(PathBuf);

impl Private {
    fn new() -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let seq = PRIVATE_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("nightjar-usb-{}-{nanos}-{seq}", std::process::id());
        // The user's own temporary directory, unless a socket's path there is too long to bind.
        let mut dir = std::env::temp_dir().join(&name);
        if dir.as_os_str().len() + 1 + SOCKET.len() >= SUN_PATH { dir = Path::new("/tmp").join(&name); }
        // Fails when something is there already, so nothing another user made is used.
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `text` as one word of an `sh` command line.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The `sh` command line that runs `program` as the helper for the device at `busid`.
fn command_line(program: &str, socket: &str, busid: &str, (vid, pid): (u16, u16)) -> String {
    format!("exec {} {FLAG} {} {} {vid:04x}:{pid:04x}", quoted(program), quoted(socket), quoted(busid))
}

/// Starts `osascript`, which asks for an administrator's password with `text` and runs `line`
/// as root. It lives as long as what it runs, which is until the helper has started the one
/// that holds the device, and says on its stderr how that ended.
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

/// The user id of the program at the other end of `stream`.
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: `stream` is an open socket, and both pointers are to locals getpeereid fills.
    (unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
}

/// What `osascript` said when it ended without the helper having connected. A helper that
/// started and failed says so itself. Else the prompt was cancelled (AppleScript's error -128)
/// or the password refused (Authorization's -60005 and its neighbours), or the helper did not
/// start: macOS keeps a root program out of the user's Downloads, Documents and Desktop
/// folders, so a Nightjar that runs from one can't load its libraries there.
fn prompt_failure(code: Option<i32>, stderr: &str) -> String {
    if let Some((_, said)) = stderr.split_once(SAYS) {
        let said = said.lines().next().unwrap_or_default().trim();
        return trf("The device could not be opened: {}", &[&said]);
    }
    eprintln!("nightjar: USB: the password prompt did not run the helper (exit {code:?}): {}", stderr.trim());
    if stderr.contains("(-128)") || stderr.contains("(-600") {
        return tr("Forwarding this device needs your password, and the prompt was cancelled or failed.").to_owned();
    }
    if stderr.contains("sandbox blocked") || stderr.contains("Operation not permitted") {
        return tr("macOS doesn’t let the USB helper read Nightjar where it is now. Move Nightjar to the Applications folder, then try again.").to_owned();
    }
    let said = stderr.split_once("execution error: ").map_or(stderr, |(_, said)| said);
    let said: String = said.lines().next().unwrap_or_default().trim().chars().take(300).collect();
    trf("The USB helper could not be started: {}", &[&said])
}

/// Waits for the helper `asking` runs to connect, or for `asking` to end without it, or for the
/// device to be no longer `wanted` (the stream ended with the prompt up). Only a program that
/// runs as `uid` is the helper; any other that finds the socket is turned away.
fn accept(listener: &UnixListener, asking: &mut Child, uid: u32, wanted: &dyn Fn() -> bool) -> Result<UnixStream, String> {
    let failed = |e: std::io::Error| trf("The device could not be opened: {}", &[&e]);
    listener.set_nonblocking(true).map_err(failed)?;
    // What the prompt said when it ended. The helper connects before its prompt ends, so the
    // connections of one that ended well wait here: the socket is looked at once more.
    let mut ended: Option<(Option<i32>, String)> = None;
    loop {
        match listener.accept() {
            Ok((stream, _)) if peer_uid(&stream) == Some(uid) => {
                // macOS hands the listener's non-blocking mode on to the connection.
                stream.set_nonblocking(false).map_err(failed)?;
                return Ok(stream);
            }
            Ok(_) => eprintln!("nightjar: USB: a program that is not the helper connected to its socket; turned away"),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if let Some((code, said)) = &ended { return Err(prompt_failure(*code, said)); }
                match asking.try_wait().map_err(failed)? {
                    Some(status) => {
                        let mut said = String::new();
                        if let Some(mut stderr) = asking.stderr.take() { let _ = stderr.read_to_string(&mut said); }
                        ended = Some((status.code(), said));
                    }
                    None if !wanted() => return Err(tr("The stream ended.").to_owned()),
                    None => std::thread::sleep(ACCEPT_POLL),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(failed(e)),
        }
    }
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
fn log_helper(log: UnixStream, busid: &str, has: Arc<AtomicBool>, gone: Arc<AtomicBool>) -> Option<std::thread::JoinHandle<()>> {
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
        if has.load(Ordering::SeqCst) { gave_back(&name, &gone); }
        match (has.load(Ordering::SeqCst) && !gone.load(Ordering::SeqCst), complained) {
            (false, _) => {}
            (true, false) => eprintln!("nightjar: USB {name}: back with macOS's driver"),
            (true, true) => eprintln!("nightjar: USB {name}: the helper ended after what it said; if macOS doesn't see the device, unplug it and plug it in again"),
        }
    });
    spawned.inspect_err(|e| eprintln!("nightjar: USB {busid}: no thread for what the helper says: {e}")).ok()
}

/// Waits, on a thread, for the prompt to end, and logs what it said: it says something only
/// when it, or the helper it ran, failed.
fn wait_for(asking: Child, busid: &str) {
    let busid = busid.to_owned();
    let _ = std::thread::Builder::new().name("usb-helper-wait".into()).spawn(move || {
        if let Ok(output) = asking.wait_with_output() {
            let said = String::from_utf8_lossy(&output.stderr);
            if !said.trim().is_empty() { eprintln!("nightjar: USB {busid}: the password prompt: {}", said.trim()); }
        }
    });
}

/// The helper's first line: it has the device, or why not.
fn read_line(mut stream: &UnixStream) -> std::io::Result<String> {
    let mut line = Vec::new();
    let mut byte = [0];
    while line.len() < 512 {
        if stream.read(&mut byte)? == 0 { return Err(std::io::ErrorKind::UnexpectedEof.into()); }
        if byte[0] == b'\n' { break; }
        line.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&line).into_owned())
}

/// What the helper's refusal (`refused <kind> <libusb's words>`) is to the user.
fn refusal(line: &str) -> String {
    let rest = line.strip_prefix(REFUSED).unwrap_or(line).trim();
    let (kind, words) = rest.split_once(' ').unwrap_or((rest, ""));
    match kind {
        "unplugged" => tr("The device was unplugged.").to_owned(),
        "busy" => tr("Another driver or program holds the device.").to_owned(),
        _ => trf("The device could not be taken from macOS: {}.", &[&words.trim()]),
    }
}

/// Hears from the helper whether it has the device, then imports it as the PC's driver would:
/// the helper's USB/IP server answers with the device as it opened it.
fn handshake(mut stream: &UnixStream, busid: &str, ids: (u16, u16)) -> Result<wire::Device, String> {
    let failed = |e: std::io::Error| trf("The device could not be opened: {}", &[&e]);
    // macOS refuses a timeout on a connection the other end has closed already, as a helper
    // that could not take the device has; its last words are still there to read.
    let _ = stream.set_read_timeout(Some(HANDSHAKE));
    let line = read_line(stream).map_err(failed)?;
    if line != HELD { return Err(refusal(&line)); }
    let request = wire::import_request(busid).ok_or_else(|| tr("The device was unplugged.").to_owned())?;
    stream.write_all(&request).map_err(failed)?;
    let mut head = [0; wire::OP_HEADER_BYTES];
    stream.read_exact(&mut head).map_err(failed)?;
    let head = wire::OpHeader::decode(&head);
    if head.code != wire::OP_REP_IMPORT {
        return Err(trf("The device could not be opened: {}", &[&format!("unexpected USB/IP reply {:#06x}", head.code)]));
    }
    if head.status != 0 {
        return Err(trf("The device could not be opened: {}", &[&format!("USB/IP import refused (status {})", head.status)]));
    }
    let mut device = [0; wire::DEVICE_BYTES];
    stream.read_exact(&mut device).map_err(failed)?;
    let described = wire::Device::decode(&device).filter(|d| d.busid == busid && (d.vendor, d.product) == ids);
    let described = described.ok_or_else(|| trf("The device could not be opened: {}", &[&"the helper holds another device"]))?;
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
    /// The thread that logs what the helper says, which ends when the helper has.
    ended: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Root {
    /// Gives the device back: closing Nightjar's end ends the helper's server, and the helper
    /// lets go of the device and ends. `wait` waits for that (tests). False when it was given
    /// back before.
    fn release(&self, wait: bool) -> bool {
        if self.released.swap(true, Ordering::SeqCst) { return false; }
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

/// Has a helper take the device at `busid`, whose class is `class`, and holds it until the
/// returned device closes or drops. `launch` starts what asks for the password and runs the
/// helper as `uid` with the socket it is given. Blocks while the password is asked for, as
/// long as the device is `wanted`: a prompt still up when the stream ends goes away, instead
/// of asking for a device nothing forwards any more. The prompt counts
/// ([`crate::usb::note_password_asked`]): when the attach fails after it, here or later, the
/// automatic attach leaves the device alone.
fn open_with(busid: &str, ids: (u16, u16), class: u8, uid: u32, wanted: &dyn Fn() -> bool, launch: impl FnOnce(&Path) -> std::io::Result<Child>) -> Result<Arc<Root>, String> {
    let failed = |e: std::io::Error| trf("The device could not be opened: {}", &[&e]);
    crate::usb::note_password_asked();
    let private = Private::new().map_err(failed)?;
    let socket = private.0.join(SOCKET);
    let listener = UnixListener::bind(&socket).map_err(failed)?;
    let mut asking = launch(&socket).map_err(|e| trf("The USB helper could not be started: {}", &[&e]))?;
    // What the helper says first, then the device's connection, as the helper makes them.
    let connected = accept(&listener, &mut asking, uid, wanted).and_then(|log| Ok((log, accept(&listener, &mut asking, uid, wanted)?)));
    let (has, gone) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let held = connected.and_then(|(log, stream)| {
        // The helper's two connections: nothing listens from here on.
        drop(listener);
        drop(private);
        let ended = log_helper(log, busid, has.clone(), gone.clone());
        let described = handshake(&stream, busid, ids).inspect_err(|_| { let _ = stream.shutdown(std::net::Shutdown::Both); })?;
        let connection = UnixTunnel::new(stream).map_err(failed).inspect_err(|_| eprintln!("nightjar: USB {busid}: the helper's connection could not be shared between threads"))?;
        Ok((described, Arc::new(connection), ended))
    });
    if held.is_err() {
        // The prompt, if it is still up, goes away; a helper that connected saw its
        // connection close and ends by itself.
        let _ = asking.kill();
    }
    wait_for(asking, busid);
    let (described, connection, ended) = held?;
    has.store(true, Ordering::SeqCst);
    eprintln!("nightjar: USB {busid}: the helper has it, as root");
    Ok(Arc::new(Root { busid: busid.to_owned(), described, class, connection, relayed: AtomicBool::new(false), released: AtomicBool::new(false), gone, ended: Mutex::new(ended) }))
}

/// What macOS's password prompt is given to say, and the stream says while it is up
/// ([`asking`]; macOS 27's prompt shows none of it): what Nightjar wants with the device called
/// `name`, why that takes an administrator, and when macOS gets the device back. When the
/// automatic attach asks (`!by_hand`), nothing the user just did explains the prompt, so it
/// says that too, and what cancelling does.
fn prompt(name: &str, by_hand: bool) -> String {
    let why = trf("Nightjar wants to forward {} to the PC. macOS is using it, and only an administrator can take a device from macOS. macOS gets it back when you detach it or the stream ends.", &[&name]);
    if by_hand { return why; }
    format!("{why} {}", tr("Nightjar is asking by itself because Automatic is ticked for this device. Cancel to leave it with macOS."))
}

/// Takes `local`, which libusb lists as `device` and macOS refuses to hand over, through a
/// helper that runs as root: macOS asks for an administrator's password first, every time,
/// also when the automatic attach started this (`!by_hand`), and for as long as the device is
/// `wanted`.
pub(crate) fn open(device: &rusb::Device<rusb::Context>, local: &crate::usb::Local, by_hand: bool, wanted: &dyn Fn() -> bool) -> Result<Arc<dyn UsbDevice>, String> {
    let program = std::env::current_exe();
    // The hardware check below runs in the test binary, which is no Nightjar: it names one.
    #[cfg(test)]
    let program = std::env::var_os("NIGHTJAR_USB_HELPER").map_or(program, |named| Ok(PathBuf::from(named)));
    let program = program.map_err(|e| trf("The USB helper could not be started: {}", &[&e]))?;
    // bDeviceClass, or the first interface's class when that is 0.
    let class = match device.device_descriptor().map_or(0, |descriptor| descriptor.class_code()) {
        0 => device.active_config_descriptor().ok().and_then(|config| config.interfaces().next().and_then(|interface| interface.descriptors().next().map(|setting| setting.class_code()))).unwrap_or(0),
        class => class,
    };
    let text = prompt(&local.name, by_hand);
    eprintln!("nightjar: USB {}: macOS keeps it for a driver; asking for the password to take it as root{}", local.busid, if by_hand { "" } else { ", for the automatic attach" });
    let ids = (local.vid, local.pid);
    let _asking = AskingGuard::new(text.clone());
    let held = open_with(&local.busid, ids, class, ROOT, wanted, |socket| {
        let (Some(program), Some(socket)) = (program.to_str(), socket.to_str()) else {
            return Err(std::io::Error::other("Nightjar's path is not UTF-8"));
        };
        ask(&command_line(program, socket, &local.busid, ids), &text)
    });
    Ok(held? as Arc<dyn UsbDevice>)
}

/// The helper's connection to Nightjar, for [`let_go`].
static HOLDING: AtomicI32 = AtomicI32::new(-1);

/// A signal that would end the helper closes its connection instead, so that it stops serving
/// and gives the device back to macOS's driver before it ends.
extern "C" fn let_go(_: libc::c_int) {
    let connection = HOLDING.load(Ordering::Acquire);
    // SAFETY: shutdown is async-signal-safe, and on anything but an open socket it only fails.
    if connection >= 0 { unsafe { libc::shutdown(connection, libc::SHUT_RDWR) }; }
}

/// Clears [`HOLDING`] and signals `stop` to the unplug watcher before the held socket
/// descriptor closes, even on early return or panic unwind.
struct HoldGuard<'a> {
    fd: i32,
    stop: &'a AtomicBool,
    tunnel: Option<Arc<UnixTunnel>>,
}

impl Drop for HoldGuard<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = HOLDING.compare_exchange(self.fd, -1, Ordering::Release, Ordering::Relaxed);
        drop(self.tunnel.take());
    }
}

/// The helper's work on its connection to Nightjar: takes the device with `open`, says on the
/// connection how that went, then serves the device there until Nightjar closes its end. Its
/// exit code.
fn hold(stream: UnixStream, stop: &AtomicBool, open: impl FnOnce() -> Result<Arc<dyn UsbDevice>, rusb::Error>) -> i32 {
    let mut guard = HoldGuard { fd: stream.as_raw_fd(), stop, tunnel: None };
    let device = match open() {
        Ok(device) => device,
        Err(e) => {
            let kind = match e {
                rusb::Error::NoDevice | rusb::Error::NotFound => "unplugged",
                rusb::Error::Busy => "busy",
                _ => "other",
            };
            let _ = (&stream).write_all(format!("{REFUSED} {kind} {e}\n").as_bytes());
            eprintln!("{SAYS} the device could not be taken: {e}");
            return EXIT_REFUSED;
        }
    };
    let writer = match (&stream).write_all(format!("{HELD}\n").as_bytes()).and_then(|()| stream.try_clone()) {
        Ok(writer) => writer,
        Err(e) => {
            device.close();
            eprintln!("{SAYS} Nightjar went away: {e}");
            return EXIT_BROKE;
        }
    };
    let tunnel = Arc::new(UnixTunnel { reader: stream, writer: Mutex::new(writer) });
    // Keep a reference until `guard` drops so fd 0 stays open until `stop` and `HOLDING` are cleared.
    guard.tunnel = Some(Arc::clone(&tunnel));
    // Closes the device when it returns: libusb lets go of every interface, and macOS's
    // driver has the device again.
    match serve(tunnel, device) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{SAYS} {e}");
            EXIT_BROKE
        }
    }
}

/// Watches, on a thread of the helper, whether its device is still `plugged` in, and runs
/// `gone` once it was seen and then missed `misses` looks in a row, `every` apart. Stops early
/// once `stop` is set. The PC hears nothing of an unplugged device but transfers that fail, and
/// would keep one that is no longer there.
fn watch(
    plugged: impl Fn() -> bool + Send + 'static,
    every: Duration,
    misses: u32,
    stop: Arc<AtomicBool>,
    gone: impl FnOnce() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let spawned = std::thread::Builder::new().name("usb-helper-watch".into()).spawn(move || {
        let (mut seen, mut missed) = (false, 0);
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(every);
            if stop.load(Ordering::Acquire) { return; }
            if plugged() {
                (seen, missed) = (true, 0);
            } else if seen {
                missed += 1;
                if missed >= misses {
                    if !stop.load(Ordering::Acquire) { gone(); }
                    return;
                }
            }
        }
    });
    spawned.inspect_err(|e| eprintln!("{SAYS} no thread to watch for the device being unplugged: {e}")).ok()
}

/// Starts `program` as the helper that holds the device, with `stream`, the device's
/// connection, as its stdin and `log` as its stderr. Nobody waits for it: it ends when Nightjar
/// closes the device's connection.
fn hand_on(program: &Path, log: &UnixStream, stream: &UnixStream, busid: &str, (vid, pid): (u16, u16)) -> std::io::Result<()> {
    let mut command = Command::new(program);
    command.arg(FLAG).arg(INHERITED).arg(busid).arg(format!("{vid:04x}:{pid:04x}"));
    command.stdin(OwnedFd::from(stream.try_clone()?)).stdout(Stdio::null()).stderr(OwnedFd::from(log.try_clone()?)).process_group(0);
    command.spawn().map(drop)
}

/// Nightjar started as the helper, `nightjar --usb-hold <socket> <busid> <vid:pid>`, which
/// [`open`] runs as root: its exit code, or None when `args` (without the program's name) are
/// not the helper's, and Nightjar starts as it does. Nothing else of the app runs in a helper.
/// The one `osascript` runs connects to `<socket>` and starts the one that holds the device
/// ([`hand_on`]), whose `<socket>` is `-`.
pub fn helper(args: impl IntoIterator<Item = OsString>) -> Option<i32> {
    let mut args = args.into_iter();
    if args.next()? != FLAG { return None; }
    let named = (|| {
        let socket = PathBuf::from(args.next()?);
        let busid = args.next()?.into_string().ok().filter(|busid| wire::valid_busid(busid))?;
        let ids = args.next()?.into_string().ok()?;
        let (vid, pid) = ids.split_once(':')?;
        Some((socket, busid, u16::from_str_radix(vid, 16).ok()?, u16::from_str_radix(pid, 16).ok()?))
    })();
    let Some((socket, busid, vid, pid)) = named else {
        eprintln!("{SAYS} it is started by Nightjar, with a socket, a busid and vendor:product");
        return Some(EXIT_USAGE);
    };
    let stream = if socket.as_os_str() == INHERITED {
        // SAFETY: the helper that started this one made the device's connection its stdin,
        // which nothing else here uses.
        unsafe { UnixStream::from_raw_fd(libc::STDIN_FILENO) }
    } else {
        // What it says first, then the device's connection: Nightjar takes them in that order.
        let (log, stream) = match UnixStream::connect(&socket).and_then(|log| Ok((log, UnixStream::connect(&socket)?))) {
            Ok(connected) => connected,
            Err(e) => {
                eprintln!("{SAYS} Nightjar's socket {} could not be reached: {e}", socket.display());
                return Some(EXIT_NO_SOCKET);
            }
        };
        match std::env::current_exe().and_then(|program| hand_on(&program, &log, &stream, &busid, (vid, pid))) {
            // The one that holds the device has both connections: `osascript` need not wait.
            Ok(()) => return Some(0),
            Err(e) => {
                // SAFETY: both are open descriptors of this process, and nothing else writes
                // to stderr yet. When it fails, what the helper says stays with `osascript`.
                unsafe { libc::dup2(log.as_raw_fd(), libc::STDERR_FILENO) };
                eprintln!("{SAYS} no other helper could be started to hold the device ({e}); this one holds it, and `osascript` waits");
                stream
            }
        }
    };
    HOLDING.store(stream.as_raw_fd(), Ordering::Release);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: `let_go` only loads an atomic and calls shutdown, both async-signal-safe.
        unsafe { libc::signal(signal, let_go as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let stop_watch = Arc::new(AtomicBool::new(false));
    let watch_flag = Arc::clone(&stop_watch);
    let code = hold(stream, &stop_watch, || {
        let (device, plugged) = crate::usb::open_through_libusb(&busid, vid, pid)?;
        // Unplugged: says so, where Nightjar reads it, then ends as a signal would have it.
        let gone_flag = Arc::clone(&watch_flag);
        watch(plugged, WATCH, WATCH_MISSES, watch_flag, move || {
            if !gone_flag.load(Ordering::Acquire) {
                eprintln!("{SAYS} {UNPLUGGED}");
                let_go(0);
            }
        });
        Ok(device)
    });
    HOLDING.store(-1, Ordering::Release);
    Some(code)
}

#[cfg(test)]
mod tests;
