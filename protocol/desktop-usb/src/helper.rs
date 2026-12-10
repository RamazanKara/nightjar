//! Nightjar's USB helper on macOS: the program that takes a USB device from one of macOS's own
//! drivers (a joystick, a gamepad, a disk). libusb takes such a device only as root or with an
//! Apple entitlement Nightjar's build can't carry, so the helper runs as root. It is installed
//! once, behind macOS's administrator prompt ([`install`]), and from then on launchd starts it
//! whenever Nightjar connects to its socket ([`SOCKET`]): no password is asked for again.
//!
//! What stands in for the password is a list an administrator approved, device by device
//! ([`Layout::approve`]): the helper takes a device only for a user whose id is on that list with
//! the device's vendor and product. Without a signing identity the helper can't tell Nightjar
//! from another program of the same user, so the user is who it trusts: any program that runs as
//! that user can have an approved device taken from macOS, and no other device. The helper takes
//! one request and nothing else from whoever connects ([`Request`]), and neither a path nor a
//! command is part of it.
//!
//! launchd starts one helper for each connection, as inetd would, with the connection as its
//! stdin. Nightjar sends its request with one end of a second connection attached to it
//! ([`send_with_fd`]), which what the helper says and prints is written to ([`Says`],
//! [`print_through`]): it goes to Nightjar's log, and so Nightjar hears when the device was
//! unplugged ([`UNPLUGGED`]). The helper answers
//! on the first connection ([`Answer`]) and then serves the device there as a USB/IP server
//! ([`nightjar_core::usb::serve`]), which Nightjar relays the PC's tunnel to. It holds the
//! device until Nightjar closes its end (the attachment ended, or Nightjar quit or crashed), then
//! lets go of it, which gives it back to macOS's driver.
//!
//! The installed helper is a copy root owns, outside Nightjar's bundle, which the user can
//! write to. It is replaced only behind the prompt again, when Nightjar ships another version
//! of it ([`VERSION`]).

use std::io::{Read, Write};
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use nightjar_core::usb::{wire, Tunnel};

mod hold;
mod install;

pub use hold::{hold, print_through, serve_on, watch, Says, WATCH_MISSES};
pub use install::Layout;

/// What the installed helper and the Nightjar that asks it must both be. Raise it with any
/// change to what the helper does or how it is asked: Nightjar then installs its own helper over
/// the one that is there, behind the administrator prompt.
pub const VERSION: u32 = 1;
/// The helper's file name, in Nightjar's bundle beside Nightjar.
pub const NAME: &str = "nightjar-usb-helper";
/// The helper's name to launchd.
pub const LABEL: &str = "io.github.ramazankara.nightjar.usb-helper";
/// The socket launchd listens on for the helper.
pub const SOCKET: &str = "/var/run/io.github.ramazankara.nightjar.usb-helper.socket";
/// The installed helper.
pub const INSTALLED: &str = "/Library/PrivilegedHelperTools/io.github.ramazankara.nightjar.usb-helper";
/// What tells launchd of the helper.
pub const PLIST: &str = "/Library/LaunchDaemons/io.github.ramazankara.nightjar.usb-helper.plist";
/// The devices the helper takes, by user.
pub const APPROVED: &str = "/Library/Application Support/Nightjar/usb-approved";
/// What starts each line the helper says for Nightjar's log, and its last words to the
/// administrator prompt when an installation fails.
pub const SAYS: &str = "nightjar-usb-helper:";
/// What the helper says, after [`SAYS`], when its device was unplugged, before it ends.
pub const UNPLUGGED: &str = "the device was unplugged";
/// What the helper's last words start with, after [`SAYS`], when it is installed and launchd
/// would not take it: macOS was told not to run it.
pub const NOT_LOADED: &str = "launchd did not take the helper";
/// The longest request or answer, with its newline: a busid and two ids, or libusb's words.
const LINE: usize = 256;
/// The helper's exit codes: its command line is not one, the device could not be taken or was
/// not approved, serving it broke.
pub const EXIT_USAGE: i32 = 64;
pub const EXIT_REFUSED: i32 = 1;
pub const EXIT_BROKE: i32 = 2;

/// `vendor:product` as four hexadecimal digits each, as the request and the approved list
/// write a device.
pub fn ids_text((vid, pid): (u16, u16)) -> String {
    format!("{vid:04x}:{pid:04x}")
}

/// What [`ids_text`] wrote.
pub fn parse_ids(text: &str) -> Option<(u16, u16)> {
    let (vid, pid) = text.split_once(':')?;
    let hex = |digits: &str| (digits.len() == 4).then(|| u16::from_str_radix(digits, 16).ok()).flatten();
    Some((hex(vid)?, hex(pid)?))
}

/// What Nightjar asks of the helper: to take the device at `busid`, which is `ids`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub busid: String,
    pub ids: (u16, u16),
}

impl Request {
    /// The request as its one line, which starts with the version that asks.
    pub fn line(&self) -> String {
        format!("{VERSION} hold {} {}\n", self.busid, ids_text(self.ids))
    }

    /// The request `line` is, if it is one of this version's.
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = line.trim_end_matches('\n').split(' ');
        if words.next()?.parse() != Ok(VERSION) || words.next()? != "hold" { return None; }
        let busid = words.next().filter(|busid| wire::valid_busid(busid))?.to_owned();
        let ids = parse_ids(words.next()?)?;
        words.next().is_none().then_some(Self { busid, ids })
    }
}

/// The helper's answer to a request, as one line that starts with the helper's version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It has the device; its USB/IP server follows on the connection.
    Held,
    /// It could not take the device: a kind (`unplugged`, `busy` or `other`) and libusb's words.
    Refused(String),
    /// No administrator approved this device for the user who asks.
    Unapproved,
    /// The helper is not the version that asks, or was not asked as this version asks: Nightjar
    /// installs its own.
    Mismatch,
}

impl Answer {
    pub fn line(&self) -> String {
        match self {
            Self::Held => format!("{VERSION} held\n"),
            Self::Refused(why) => format!("{VERSION} refused {}\n", why.replace('\n', " ")),
            Self::Unapproved => format!("{VERSION} unapproved\n"),
            Self::Mismatch => format!("{VERSION} mismatch\n"),
        }
    }

    /// The answer `line` is. Anything another version wrote is [`Answer::Mismatch`].
    pub fn parse(line: &str) -> Self {
        let line = line.trim_end_matches('\n');
        let Some((version, said)) = line.split_once(' ') else { return Self::Mismatch };
        if version.parse() != Ok(VERSION) { return Self::Mismatch; }
        match said.split_once(' ').unwrap_or((said, "")) {
            ("held", "") => Self::Held,
            ("refused", why) => Self::Refused(why.to_owned()),
            ("unapproved", "") => Self::Unapproved,
            _ => Self::Mismatch,
        }
    }
}

/// The connection between Nightjar and its helper, as the USB/IP server and the relay use one.
pub struct UnixTunnel {
    reader: UnixStream,
    writer: Mutex<UnixStream>,
}

impl UnixTunnel {
    pub fn new(stream: UnixStream) -> std::io::Result<Self> {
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

/// The user id of the program at the other end of `stream`.
pub fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: `stream` is an open socket, and both pointers are to locals getpeereid fills.
    (unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
}

/// Room for the one descriptor a message carries, aligned as its header must be.
type Control = [u64; 4];

/// A message header over `bytes` and `control`, for sendmsg and recvmsg.
fn message(bytes: &mut libc::iovec, control: &mut Control, room: usize) -> libc::msghdr {
    // SAFETY: a msghdr of zeros is one with no name, no data and no control.
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = bytes;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = room as libc::socklen_t;
    message
}

/// Sends `bytes` on `stream` with the open descriptor `fd` attached: the program at the other
/// end gets a descriptor of its own for what `fd` is open on ([`receive_line`]).
pub fn send_with_fd(stream: &UnixStream, bytes: &[u8], fd: RawFd) -> std::io::Result<()> {
    let mut data = libc::iovec { iov_base: bytes.as_ptr().cast_mut().cast(), iov_len: bytes.len() };
    let mut control: Control = [0; 4];
    // SAFETY: CMSG_SPACE and CMSG_LEN only compute sizes.
    let (room, length) = unsafe { (libc::CMSG_SPACE(size_of::<RawFd>() as u32), libc::CMSG_LEN(size_of::<RawFd>() as u32)) };
    assert!(room as usize <= size_of::<Control>());
    let message = message(&mut data, &mut control, room as usize);
    // SAFETY: `message` has room for one control header, which CMSG_FIRSTHDR points to inside
    // `control`, and its data holds one descriptor.
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = length;
        libc::CMSG_DATA(header).cast::<RawFd>().write_unaligned(fd);
    }
    loop {
        // SAFETY: `message` points to `data` and `control`, which live until this returns, and
        // sendmsg writes to neither.
        let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &message, 0) };
        if sent < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted { continue; }
            return Err(e);
        }
        // A line this short goes in one piece, or the socket is no use.
        return if sent as usize == bytes.len() { Ok(()) } else { Err(std::io::ErrorKind::WriteZero.into()) };
    }
}

/// Reads from `stream` into `bytes`: how many, and the descriptor that came with them, if one
/// did. More than the one a request carries is no request: what came is closed, and it fails.
fn receive(stream: &UnixStream, bytes: &mut [u8]) -> std::io::Result<(usize, Option<OwnedFd>)> {
    let mut data = libc::iovec { iov_base: bytes.as_mut_ptr().cast(), iov_len: bytes.len() };
    let mut control: Control = [0; 4];
    let mut message = message(&mut data, &mut control, size_of::<Control>());
    let read = loop {
        // SAFETY: `message` points to `data` and `control`, which recvmsg fills within their
        // lengths.
        let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, 0) };
        if read >= 0 { break read as usize; }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted { return Err(e); }
    };
    // How much of `control` recvmsg wrote. A header in it is not believed about its own length:
    // when more descriptors were sent than there is room for, macOS cuts the data short and
    // leaves the header saying what was sent.
    let (start, written) = (message.msg_control as usize, (message.msg_controllen as usize).min(size_of::<Control>()));
    let mut came = Vec::new();
    // SAFETY: the headers recvmsg wrote are walked as it left them in `control`, and nothing
    // is read past what it wrote there; each SCM_RIGHTS one holds descriptors that are open in
    // this process and owned by nothing yet.
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            let length = (*header).cmsg_len as usize;
            // No header is shorter than itself: the next one would be this one again.
            if length < libc::CMSG_LEN(0) as usize { break; }
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let descriptors = libc::CMSG_DATA(header).cast::<RawFd>();
                let within = written.saturating_sub(descriptors as usize - start);
                let count = (length - libc::CMSG_LEN(0) as usize).min(within) / size_of::<RawFd>();
                for index in 0..count {
                    let fd = OwnedFd::from_raw_fd(descriptors.add(index).read_unaligned());
                    // macOS has no MSG_CMSG_CLOEXEC: nothing this process starts inherits it.
                    libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
                    came.push(fd);
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }
    if message.msg_flags & libc::MSG_CTRUNC != 0 || came.len() > 1 { return Err(std::io::ErrorKind::InvalidData.into()); }
    Ok((read, came.pop()))
}

/// Reads one line from `stream`, without its newline, a byte at a time so that nothing after
/// it is taken, and the descriptor that came with it ([`send_with_fd`]), if one did. The whole
/// line has to come `within` that long, however slowly its bytes do; the connection is left
/// with what remained of it as its read timeout.
pub fn receive_line(stream: &UnixStream, within: Duration) -> std::io::Result<(String, Option<OwnedFd>)> {
    let by = Instant::now() + within;
    let (mut line, mut came, mut byte) = (Vec::new(), None, [0]);
    while line.len() < LINE {
        let left = by.saturating_duration_since(Instant::now());
        if left.is_zero() { return Err(std::io::ErrorKind::TimedOut.into()); }
        // macOS refuses a timeout on a connection the other end has closed already; what that
        // end sent before is still there to read, and nothing is waited for.
        let _ = stream.set_read_timeout(Some(left));
        let (read, fd) = receive(stream, &mut byte)?;
        if came.is_none() { came = fd; }
        if read == 0 { return Err(std::io::ErrorKind::UnexpectedEof.into()); }
        if byte[0] == b'\n' { return Ok((String::from_utf8_lossy(&line).into_owned(), came)); }
        line.push(byte[0]);
    }
    Err(std::io::ErrorKind::InvalidData.into())
}

/// `nightjar-usb-helper`'s work, by its arguments (without the program's name): its exit code.
/// `serve` is what launchd starts, with a connection as its stdin; `install`, `approve` and
/// `remove` are what macOS's administrator prompt runs as root.
pub fn main(args: impl IntoIterator<Item = std::ffi::OsString>) -> i32 {
    let args: Vec<String> = args.into_iter().filter_map(|arg| arg.into_string().ok()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let layout = Layout::system();
    // Who an administrator approves a device for, and the device: `<uid> <vendor:product>`.
    let approval = |uid: &str, ids: &str| Some((uid.parse::<u32>().ok()?, parse_ids(ids)?));
    let done = match args.as_slice() {
        ["serve"] => return hold::serve(&layout),
        ["--version"] => {
            println!("{VERSION}");
            return 0;
        }
        ["install", uid, ids] => match (approval(uid, ids), std::env::current_exe()) {
            (Some((uid, ids)), Ok(program)) => as_root().and_then(|()| layout.install(&program, uid, ids)),
            (None, _) => return usage(),
            (_, Err(e)) => Err(format!("it can't tell where it is: {e}")),
        },
        ["approve", uid, ids] => match approval(uid, ids) {
            Some((uid, ids)) => as_root().and_then(|()| layout.approve(uid, ids)),
            None => return usage(),
        },
        ["remove"] => as_root().and_then(|()| layout.remove()),
        _ => return usage(),
    };
    match done {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("{SAYS} {why}");
            EXIT_REFUSED
        }
    }
}

fn usage() -> i32 {
    eprintln!("{SAYS} it is started by launchd for Nightjar (serve), or by Nightjar as root: install <uid> <vendor:product>, approve <uid> <vendor:product>, remove");
    EXIT_USAGE
}

/// Installing, approving and removing write where only root may.
fn as_root() -> Result<(), String> {
    // SAFETY: geteuid has no preconditions and always succeeds.
    if unsafe { libc::geteuid() } == 0 { Ok(()) } else { Err("that takes root".to_owned()) }
}
