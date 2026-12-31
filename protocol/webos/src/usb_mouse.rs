//! A USB mouse at the TV, read from the kernel while a stream captures it.
//!
//! On webOS 24 and later the TV shows its own pointer again with every movement it sees, and
//! SDL's captured mode moves that pointer back to the centre each time, so asking the TV to hide
//! it lasts until the next movement (nightjar#499). While [`UsbMouse`] lives, the mouse belongs to
//! Nightjar alone (`EVIOCGRAB`) and the TV sees no movement. What it sends goes into SDL's queue
//! as the mouse events the app handles anyway.
//!
//! Left to the TV: the Magic Remote, Bluetooth mice, and anything that also has keys, whose keys
//! would be gone with it. A mouse the TV won't hand over keeps working through SDL.

use std::collections::HashSet;
use std::ffi::{CString, c_int, c_ulong};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::app::{Event, send_event};
use crate::logf;
use crate::sdl::{self, Event as SdlEvent};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const REL_X: u16 = 0;
const REL_Y: u16 = 1;
const REL_HWHEEL: u16 = 6;
const REL_WHEEL: u16 = 8;
/// Buttons start here; below are a keyboard's keys and a remote's volume and media keys.
const BTN_MISC: usize = 0x100;
const BTN_LEFT: u16 = 0x110;
const BTN_TASK: u16 = 0x117;
const KEY_BYTES: usize = 0x300 / 8;

/// A new mouse is looked for this often.
const SCAN: Duration = Duration::from_secs(2);
/// The same while one has a button down: the TV must see the release of a press it saw.
const SCAN_HELD: Duration = Duration::from_millis(100);
/// Movement goes on at most this often, as the controllers' mouse does; a 1000 Hz mouse would
/// otherwise wake the main thread for each report.
const MOTION: Duration = Duration::from_millis(4);

/// `_IOC(_IOC_READ, 'E', nr, len)`.
const fn read_request(nr: c_ulong, len: usize) -> c_ulong {
    (2 << 30) | ((len as c_ulong) << 16) | (0x45 << 8) | nr
}
const EVIOCGID: c_ulong = 0x02;
const EVIOCGNAME: c_ulong = 0x06;
const EVIOCGPHYS: c_ulong = 0x07;
const EVIOCGKEY: c_ulong = 0x18;
const EVIOCGBIT: c_ulong = 0x20;
/// `_IOW('E', 0x90, int)`.
const EVIOCGRAB: c_ulong = 0x4004_4590;

/// `input_id.bustype` of a USB device.
const BUS_USB: u16 = 3;
/// The vendor webOS gives its Magic Remote ([`sdl::SMART_REMOTE`]).
const REMOTE_VENDOR: u16 = 0x9998;

/// Holds the USB mice for a captured stream; dropping it gives them back to the TV.
pub struct UsbMouse {
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl UsbMouse {
    /// Reports each mouse taken as [`Event::MouseTaken`]. `None` where SDL takes no events from
    /// outside or no thread starts: the mouse then stays with SDL.
    pub fn take(tx: Sender<Event>) -> Option<Self> {
        if !sdl::has_waker() {
            return None;
        }
        let (stop, stopped) = UnixStream::pair().ok()?;
        let thread = std::thread::Builder::new()
            .name("usb-mouse".into())
            .spawn(move || run(&stopped, &tx))
            .ok()?;
        Some(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for UsbMouse {
    fn drop(&mut self) {
        // The thread's end of the pair hangs up, which ends its wait.
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a device says of itself.
struct Device {
    bus: u16,
    vendor: u16,
    name: String,
    phys: String,
    keys: [u8; KEY_BYTES],
    rel: [u8; 2],
}

fn has(bits: &[u8], bit: usize) -> bool {
    bits.get(bit / 8).is_some_and(|b| b & (1 << (bit % 8)) != 0)
}

impl Device {
    fn is_mouse(&self) -> bool {
        has(&self.rel, REL_X.into())
            && has(&self.rel, REL_Y.into())
            && has(&self.keys, BTN_LEFT.into())
    }

    /// Why a mouse stays with the TV.
    fn left_alone(&self) -> Option<&'static str> {
        if self.vendor == REMOTE_VENDOR || self.name.starts_with("LGE") {
            Some("the TV's own remote")
        } else if self.bus != BUS_USB || !self.phys.starts_with("usb-") {
            Some("not on USB")
        } else if self.keys[..BTN_MISC / 8].iter().any(|b| *b != 0) {
            Some("it has keys too")
        } else {
            None
        }
    }
}

/// Fills `buf` with what the device answers to `nr`; false when it does not.
fn ask(file: &File, nr: c_ulong, buf: &mut [u8]) -> bool {
    // SAFETY: the request carries the buffer's length, and the kernel writes no more than that.
    unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            read_request(nr, buf.len()) as _,
            buf.as_mut_ptr(),
        ) >= 0
    }
}

fn text(file: &File, nr: c_ulong) -> String {
    let mut buf = [0u8; 128];
    if !ask(file, nr, &mut buf) {
        return String::new();
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn describe(file: &File) -> Device {
    let mut keys = [0; KEY_BYTES];
    let mut rel = [0; 2];
    let mut id = [0; 8];
    ask(file, EVIOCGID, &mut id);
    ask(file, EVIOCGBIT + c_ulong::from(EV_KEY), &mut keys);
    ask(file, EVIOCGBIT + c_ulong::from(EV_REL), &mut rel);
    Device {
        bus: u16::from_ne_bytes([id[0], id[1]]),
        vendor: u16::from_ne_bytes([id[2], id[3]]),
        name: text(file, EVIOCGNAME),
        phys: text(file, EVIOCGPHYS),
        keys,
        rel,
    }
}

fn button_down(file: &File) -> bool {
    let mut down = [0; KEY_BYTES];
    ask(file, EVIOCGKEY, &mut down) && (BTN_LEFT..=BTN_TASK).any(|b| has(&down, b.into()))
}

fn open(node: &str) -> std::io::Result<File> {
    let path = CString::new(format!("/dev/input/{node}"))?;
    let flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: a valid C string; the descriptor is owned by the returned file alone.
    unsafe {
        let fd = libc::open(path.as_ptr(), flags);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(fd))
    }
}

struct Taken {
    node: String,
    name: String,
    file: File,
    reports: Reports,
}

/// Movement and wheel turns of one mouse until its report is complete.
#[derive(Default)]
struct Reports {
    motion: (i32, i32),
    wheel: (i32, i32),
}

impl Reports {
    /// Takes one kernel event; what goes to SDL at once lands in `out`. Movement waits in `motion`,
    /// and goes out before a button so that a click hits where the hand was.
    fn feed(&mut self, kind: u16, code: u16, value: i32, out: &mut Vec<SdlEvent>) {
        match (kind, code) {
            (EV_REL, REL_X) => self.motion.0 = self.motion.0.saturating_add(value),
            (EV_REL, REL_Y) => self.motion.1 = self.motion.1.saturating_add(value),
            (EV_REL, REL_HWHEEL) => self.wheel.0 = self.wheel.0.saturating_add(value),
            (EV_REL, REL_WHEEL) => self.wheel.1 = self.wheel.1.saturating_add(value),
            (EV_KEY, BTN_LEFT..=BTN_TASK) => {
                // SDL's numbers: left 1, middle 2, right 3, then the side buttons.
                let button = match code - BTN_LEFT {
                    0 => 1,
                    1 => 3,
                    2 => 2,
                    side => side as u8 + 1,
                };
                out.extend(self.moved());
                out.push(SdlEvent::of_taken_button(button, value != 0));
            }
            (EV_SYN, _) if self.wheel != (0, 0) => {
                let (x, y) = std::mem::take(&mut self.wheel);
                out.push(SdlEvent::of_taken_wheel(x, y));
            }
            _ => {}
        }
    }

    fn moved(&mut self) -> Option<SdlEvent> {
        let (x, y) = std::mem::take(&mut self.motion);
        ((x, y) != (0, 0)).then(|| SdlEvent::of_taken_motion(x, y))
    }
}

/// Reads all that is waiting; false once the mouse is gone.
fn read(file: &File, mut each: impl FnMut(u16, u16, i32)) -> bool {
    const SIZE: usize = size_of::<libc::input_event>();
    let mut buf = [0u8; SIZE * 32];
    loop {
        match (&mut &*file).read(&mut buf) {
            Ok(0) => return false,
            Ok(n) => {
                for raw in buf[..n].as_chunks::<SIZE>().0 {
                    // SAFETY: a whole `input_event` as the kernel wrote it; every bit pattern is
                    // valid for its integers.
                    let e = unsafe { raw.as_ptr().cast::<libc::input_event>().read_unaligned() };
                    each(e.type_, e.code, e.value);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return e.kind() == ErrorKind::WouldBlock,
        }
    }
}

/// The event devices this stream has looked at, and those it could not open (said once each).
#[derive(Default)]
struct Seen {
    known: HashSet<String>,
    closed: HashSet<String>,
}

enum Look {
    Taken(File, String),
    /// A button is down, so the TV must first see it let go.
    Held,
    LeftAlone,
}

/// Takes the device if it is a plain USB mouse. An error only where it can't be opened.
fn look(node: &str) -> std::io::Result<Look> {
    let file = open(node)?;
    let device = describe(&file);
    if !device.is_mouse() {
        return Ok(Look::LeftAlone);
    }
    let name = &device.name;
    if let Some(why) = device.left_alone() {
        logf!("USB mouse: \"{name}\" stays with the TV: {why}");
        return Ok(Look::LeftAlone);
    }
    if button_down(&file) {
        return Ok(Look::Held);
    }
    // SAFETY: EVIOCGRAB takes a plain int; closing the file gives the device back.
    if unsafe { libc::ioctl(file.as_raw_fd(), EVIOCGRAB as _, 1 as c_int) } < 0 {
        let e = std::io::Error::last_os_error();
        logf!("USB mouse: the TV keeps \"{name}\": {e}");
        return Ok(Look::LeftAlone);
    }
    // What came before belongs to the TV, which has had it.
    if !read(&file, |_, _, _| {}) {
        return Ok(Look::LeftAlone);
    }
    logf!("USB mouse: \"{name}\" is read directly");
    Ok(Look::Taken(file, device.name))
}

/// Takes every new USB mouse; true when one has to wait for its button to be let go.
fn scan(seen: &mut Seen, mice: &mut Vec<Taken>, tx: &Sender<Event>) -> bool {
    let nodes: HashSet<String> = match std::fs::read_dir("/dev/input") {
        Ok(dir) => dir
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("event"))
            .collect(),
        Err(e) => {
            if seen.closed.insert(String::new()) {
                logf!("USB mouse: /dev/input can't be read: {e}");
            }
            return false;
        }
    };
    seen.known.retain(|n| nodes.contains(n));
    seen.closed.retain(|n| n.is_empty() || nodes.contains(n));
    let mut held = false;
    for node in nodes {
        if seen.known.contains(&node) {
            continue;
        }
        match look(&node) {
            Ok(Look::Taken(file, name)) => {
                seen.known.insert(node.clone());
                mice.push(Taken {
                    node,
                    name,
                    file,
                    reports: Reports::default(),
                });
                send_event(tx, Event::MouseTaken);
            }
            Ok(Look::Held) => held = true,
            Ok(Look::LeftAlone) => {
                seen.known.insert(node);
            }
            // Asked again at the next scan: a new device gets its permissions a little later.
            Err(e) => {
                if seen.closed.insert(node.clone()) {
                    logf!("USB mouse: {node} can't be opened: {e}");
                }
            }
        }
    }
    held
}

fn run(stopped: &UnixStream, tx: &Sender<Event>) {
    let mut seen = Seen::default();
    let mut mice: Vec<Taken> = Vec::new();
    let mut next_scan = Instant::now();
    let mut next_motion = Instant::now();
    let mut out = Vec::new();
    loop {
        let now = Instant::now();
        if now >= next_scan {
            let held = scan(&mut seen, &mut mice, tx);
            next_scan = Instant::now() + if held { SCAN_HELD } else { SCAN };
        }
        let moving = mice.iter().any(|m| m.reports.motion != (0, 0));
        let until = if moving {
            next_motion.min(next_scan)
        } else {
            next_scan
        };
        let wait = until.saturating_duration_since(Instant::now());
        let mut fds: Vec<libc::pollfd> = std::iter::once(stopped.as_raw_fd())
            .chain(mice.iter().map(|m| m.file.as_raw_fd()))
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // Rounded up, so that a wait below a millisecond does not spin.
        let ms = wait.as_micros().div_ceil(1000) as c_int;
        // SAFETY: `fds` is a valid array of its own length, and its descriptors are open.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if fds[0].revents != 0 {
            return;
        }
        let mut ready = fds[1..].iter().map(|f| f.revents != 0);
        mice.retain_mut(|mouse| {
            if !ready.next().unwrap_or(false) {
                return true;
            }
            let reports = &mut mouse.reports;
            let here = read(&mouse.file, |kind, code, value| {
                reports.feed(kind, code, value, &mut out);
            });
            if !here {
                logf!("USB mouse: \"{}\" is gone", mouse.name);
                seen.known.remove(&mouse.node);
            }
            here
        });
        let now = Instant::now();
        if now >= next_motion {
            let before = out.len();
            out.extend(mice.iter_mut().filter_map(|m| m.reports.moved()));
            if out.len() > before {
                next_motion = now + MOTION;
            }
        }
        for event in out.drain(..) {
            sdl::push(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, phys: &str, keys: &[usize]) -> Device {
        let mut bits = [0; KEY_BYTES];
        for key in keys {
            bits[key / 8] |= 1 << (key % 8);
        }
        Device {
            bus: BUS_USB,
            vendor: 0x1234,
            name: name.into(),
            phys: phys.into(),
            keys: bits,
            rel: [0b0000_0011, 1],
        }
    }

    #[test]
    fn only_a_plain_usb_mouse_is_taken_from_the_tv() {
        let left = usize::from(BTN_LEFT);
        let mouse = device(
            "Wireless Receiver Mouse",
            "usb-xhci-1/input1",
            &[left, left + 1],
        );
        assert!(mouse.is_mouse());
        assert_eq!(mouse.left_alone(), None);
        // A keyboard with a touchpad would lose its keys, a receiver its volume keys.
        for key in [30, 115] {
            let combo = device("Keyboard", "usb-xhci-1/input1", &[left, key]);
            assert!(combo.is_mouse());
            assert!(combo.left_alone().is_some());
        }
        assert!(device("Mouse", "a0:b1", &[left]).left_alone().is_some());
        let mut remote = device("Remote", "usb-1", &[left]);
        remote.vendor = REMOTE_VENDOR;
        assert!(remote.left_alone().is_some());
        let mut bluetooth = device("Mouse", "usb-1", &[left]);
        bluetooth.bus = 5;
        assert!(bluetooth.left_alone().is_some());
        assert!(device("LGE M-RCU", "usb-1", &[left]).left_alone().is_some());
        // No buttons, no mouse; a controller's touchpad reports places, not movement.
        assert!(!device("Sensor", "usb-1", &[]).is_mouse());
        let mut pad = device("Touchpad", "usb-1", &[left]);
        pad.rel = [0; 2];
        assert!(!pad.is_mouse());
    }

    #[test]
    fn reports_become_sdl_events_in_order() {
        let mut reports = Reports::default();
        let mut out = Vec::new();
        for (kind, code, value) in [
            (EV_REL, REL_X, 3),
            (EV_REL, REL_Y, -2),
            (EV_SYN, 0, 0),
            (EV_REL, REL_X, 4),
            (EV_SYN, 0, 0),
        ] {
            reports.feed(kind, code, value, &mut out);
        }
        assert!(out.is_empty(), "movement waits to be sent together");
        reports.feed(EV_KEY, BTN_LEFT + 1, 1, &mut out);
        reports.feed(EV_SYN, 0, 0, &mut out);
        reports.feed(EV_REL, REL_WHEEL, -1, &mut out);
        reports.feed(EV_SYN, 0, 0, &mut out);
        assert_eq!(
            out.iter().map(SdlEvent::kind).collect::<Vec<_>>(),
            [sdl::MOUSEMOTION, sdl::MOUSEBUTTONDOWN, sdl::MOUSEWHEEL]
        );
        assert_eq!(out[0].motion(), (0, 0, 7, -2));
        assert_eq!(out[1].mouse_button().0, 3);
        assert_eq!(out[2].wheel(), (0, -1));
        assert!(out.iter().all(SdlEvent::is_from_taken_mouse));
        assert!(reports.moved().is_none());

        // The side buttons, as SDL numbers them, and a release.
        out.clear();
        for code in [BTN_LEFT, BTN_LEFT + 2, BTN_LEFT + 3, BTN_LEFT + 4] {
            reports.feed(EV_KEY, code, 0, &mut out);
        }
        let buttons: Vec<_> = out.iter().map(|e| e.mouse_button().0).collect();
        assert_eq!(buttons, [1, 2, 4, 5]);
        assert!(out.iter().all(|e| e.kind() == sdl::MOUSEBUTTONUP));
    }

    #[test]
    fn requests_are_the_kernels() {
        assert_eq!(read_request(EVIOCGKEY, 96), 0x8060_4518);
        assert_eq!(read_request(EVIOCGBIT + 2, 2), 0x8002_4522);
    }
}
