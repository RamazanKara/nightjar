//! A USB mouse at the TV, read from the kernel while a stream captures it.
//!
//! On webOS 24 and later the TV shows its own pointer again with every movement it sees, and
//! SDL's captured mode moves that pointer back to the centre each time, so asking the TV to hide
//! it lasts until the next movement (nightjar#499). While [`UsbMouse`] lives, the mouse belongs to
//! Nightjar alone (`EVIOCGRAB`) and the TV sees no movement. What it sends goes into SDL's queue
//! as the mouse events the app handles anyway.
//!
//! Left to the TV: the Magic Remote and Bluetooth mice. Many mice and receivers list keys they
//! never send, so keys alone don't count; but a device that does send one (a keyboard with a
//! touchpad) goes back to the TV for the rest of the stream. A mouse the TV won't hand over keeps
//! working through SDL.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_int, c_ulong};
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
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
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
/// Buttons start here; below are a keyboard's keys and volume and media keys, and more keys follow
/// from `KEY_OK` up to the direction buttons.
const BTN_MISC: u16 = 0x100;
const KEY_OK: u16 = 0x160;
const BTN_DPAD_UP: u16 = 0x220;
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
pub(crate) const EVIOCGRAB: c_ulong = 0x4004_4590;

/// `input_id.bustype` of a USB device.
const BUS_USB: u16 = 3;
/// The vendor webOS gives its Magic Remote ([`sdl::SMART_REMOTE`]).
const REMOTE_VENDOR: u16 = 0x9998;

/// Devices that sent a key in this stream, by name and place: they stay with the TV.
pub type Keyboards = Arc<Mutex<HashSet<String>>>;

/// Holds the USB mice for a captured stream; dropping it gives them back to the TV. Its events
/// still in SDL's queue are no longer [`UsbMouse::sent`] by anyone then, so the caller lets the
/// held buttons go.
pub struct UsbMouse {
    id: u16,
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl UsbMouse {
    /// Reports each mouse taken as [`Event::MouseTaken`]. `None` where SDL takes no events from
    /// outside or no thread starts: the mouse then stays with SDL.
    pub fn take(tx: Sender<Event>, keyboards: Keyboards) -> Option<Self> {
        static NEXT: AtomicU16 = AtomicU16::new(0);
        if !sdl::has_waker() {
            return None;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (stop, stopped) = UnixStream::pair().ok()?;
        let thread = std::thread::Builder::new()
            .name("usb-mouse".into())
            .spawn(move || run(id, &stopped, &tx, &keyboards))
            .ok()?;
        Some(Self {
            id,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    /// Whether this one sent the event, not one before it.
    pub fn sent(&self, event: &SdlEvent) -> bool {
        event.taken_mouse() == Some(self.id)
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

pub(crate) fn has(bits: &[u8], bit: usize) -> bool {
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
        } else {
            None
        }
    }
}

/// Fills `buf` with what the device answers to `nr`; false when it does not.
pub(crate) fn ask(file: &impl AsRawFd, nr: c_ulong, buf: &mut [u8]) -> bool {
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

/// The keys and buttons that are down now.
pub(crate) fn keys_down(file: &impl AsRawFd) -> [u8; KEY_BYTES] {
    let mut down = [0; KEY_BYTES];
    ask(file, EVIOCGKEY, &mut down);
    down
}

fn anything_down(file: &File) -> bool {
    keys_down(file) != [0; KEY_BYTES]
}

fn is_key(code: u16) -> bool {
    code < BTN_MISC || (KEY_OK..BTN_DPAD_UP).contains(&code)
}

/// SDL's numbers: left 1, middle 2, right 3, then the side buttons.
fn sdl_button(code: u16) -> u8 {
    match code - BTN_LEFT {
        0 => 1,
        1 => 3,
        2 => 2,
        side => side as u8 + 1,
    }
}

pub(crate) fn open(node: &str) -> std::io::Result<File> {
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
    device: String,
    file: File,
    reports: Reports,
}

/// What one mouse sent and SDL has not got yet, and what it holds down.
#[derive(Default)]
struct Reports {
    id: u16,
    motion: (i32, i32),
    wheel: (i32, i32),
    held: Vec<u16>,
    /// The kernel dropped events: what follows up to the end of the report is not whole.
    dropped: bool,
    /// Buttons may have changed unseen ([`Reports::correct`]).
    unsure: bool,
    /// It sent a key, so the TV needs it.
    keyboard: bool,
}

impl Reports {
    fn new(id: u16) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    /// Takes one kernel event; what goes to SDL at once lands in `out`. Movement waits in `motion`,
    /// and goes out before a button so that a click hits where the hand was.
    fn feed(&mut self, kind: u16, code: u16, value: i32, out: &mut Vec<SdlEvent>) {
        if (kind, code) == (EV_SYN, SYN_DROPPED) {
            self.dropped = true;
            self.unsure = true;
            return;
        }
        if self.dropped {
            self.dropped = (kind, code) != (EV_SYN, SYN_REPORT);
            return;
        }
        match (kind, code) {
            (EV_REL, REL_X) => self.motion.0 = self.motion.0.saturating_add(value),
            (EV_REL, REL_Y) => self.motion.1 = self.motion.1.saturating_add(value),
            (EV_REL, REL_HWHEEL) => self.wheel.0 = self.wheel.0.saturating_add(value),
            (EV_REL, REL_WHEEL) => self.wheel.1 = self.wheel.1.saturating_add(value),
            (EV_KEY, BTN_LEFT..=BTN_TASK) => self.button(code, value != 0, out),
            (EV_KEY, key) if is_key(key) => self.keyboard = true,
            (EV_SYN, _) if self.wheel != (0, 0) => {
                let (x, y) = std::mem::take(&mut self.wheel);
                out.push(SdlEvent::of_taken_wheel(self.id, x, y));
            }
            _ => {}
        }
    }

    fn button(&mut self, code: u16, down: bool, out: &mut Vec<SdlEvent>) {
        if self.held.contains(&code) == down {
            return;
        }
        if down {
            self.held.push(code);
        } else {
            self.held.retain(|c| *c != code);
        }
        out.extend(self.moved());
        out.push(SdlEvent::of_taken_button(self.id, sdl_button(code), down));
    }

    /// Brings the held buttons in line with what is `down`: nothing once the mouse is gone.
    fn correct(&mut self, down: &[u8], out: &mut Vec<SdlEvent>) {
        self.unsure = false;
        for code in BTN_LEFT..=BTN_TASK {
            self.button(code, has(down, code.into()), out);
        }
    }

    fn moved(&mut self) -> Option<SdlEvent> {
        let (x, y) = std::mem::take(&mut self.motion);
        ((x, y) != (0, 0)).then(|| SdlEvent::of_taken_motion(self.id, x, y))
    }
}

/// Hands `out` on in order. What a full queue refuses stays for the next try: a button's release
/// must not get lost.
fn deliver(out: &mut Vec<SdlEvent>, mut push: impl FnMut(SdlEvent) -> bool) {
    let sent = out.iter().take_while(|event| push(**event)).count();
    out.drain(..sent);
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

enum Look {
    Taken(File, String),
    /// A button or key is down, so the TV must first see it let go.
    Held,
    LeftAlone,
}

/// Takes the device if it is a USB mouse. An error only where it can't be opened.
fn look(node: &str, keyboards: &Keyboards) -> std::io::Result<Look> {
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
    let known = format!("{name} {}", device.phys);
    if keyboards
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&known)
    {
        return Ok(Look::LeftAlone);
    }
    if anything_down(&file) {
        return Ok(Look::Held);
    }
    // SAFETY: EVIOCGRAB takes a plain int; closing the file gives the device back.
    if unsafe { libc::ioctl(file.as_raw_fd(), EVIOCGRAB as _, 1 as c_int) } < 0 {
        let e = std::io::Error::last_os_error();
        logf!("USB mouse: the TV keeps \"{name}\": {e}");
        return Ok(Look::LeftAlone);
    }
    // Movement from before belongs to the TV, which has had it. A press or release from around the
    // grab leaves open which half of it the TV saw, so the mouse goes back for another try.
    let mut pressed = false;
    if !read(&file, |kind, _, _| pressed |= kind == EV_KEY) {
        return Ok(Look::LeftAlone);
    }
    if pressed {
        return Ok(Look::Held);
    }
    logf!("USB mouse: \"{name}\" is read directly");
    Ok(Look::Taken(file, known))
}

/// The event devices, each with the time its node last changed: a new device or new permissions.
fn nodes() -> std::io::Result<HashMap<String, (i64, i64)>> {
    Ok(std::fs::read_dir("/dev/input")?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let meta = e.metadata().ok()?;
            Some((name, (meta.ctime(), meta.ctime_nsec())))
        })
        .filter(|(name, _)| name.starts_with("event"))
        .collect())
}

/// Whether the owner let go of its end.
fn told_to_stop(stopped: &UnixStream) -> bool {
    let mut fd = poll_in(stopped.as_raw_fd());
    // SAFETY: one valid pollfd whose descriptor is open.
    unsafe { libc::poll(&mut fd, 1, 0) > 0 }
}

fn poll_in(fd: c_int) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

struct Reader<'a> {
    id: u16,
    stopped: &'a UnixStream,
    tx: &'a Sender<Event>,
    keyboards: &'a Keyboards,
    /// The nodes looked at. One is opened again only after it changed.
    seen: HashMap<String, (i64, i64)>,
    mice: Vec<Taken>,
    unreadable: bool,
}

impl Reader<'_> {
    /// Takes every new USB mouse; true when one has to wait for its button to be let go.
    fn scan(&mut self) -> bool {
        let nodes = match nodes() {
            Ok(nodes) => nodes,
            Err(e) => {
                if !std::mem::replace(&mut self.unreadable, true) {
                    logf!("USB mouse: /dev/input can't be read: {e}");
                }
                return false;
            }
        };
        self.seen.retain(|node, at| nodes.get(node) == Some(at));
        let mut held = false;
        for (node, at) in nodes {
            if self.seen.contains_key(&node) || self.mice.iter().any(|m| m.node == node) {
                continue;
            }
            if told_to_stop(self.stopped) {
                return false;
            }
            match look(&node, self.keyboards) {
                Ok(Look::Taken(file, device)) => {
                    self.mice.push(Taken {
                        node,
                        device,
                        file,
                        reports: Reports::new(self.id),
                    });
                    send_event(self.tx, Event::MouseTaken);
                }
                Ok(Look::Held) => held = true,
                Ok(Look::LeftAlone) => {
                    self.seen.insert(node, at);
                }
                Err(e) => {
                    logf!("USB mouse: {node} can't be opened: {e}");
                    self.seen.insert(node, at);
                }
            }
        }
        held
    }

    /// The owner's descriptor first, then one for each mouse.
    fn watched(&self) -> Vec<libc::pollfd> {
        std::iter::once(self.stopped.as_raw_fd())
            .chain(self.mice.iter().map(|m| m.file.as_raw_fd()))
            .map(poll_in)
            .collect()
    }

    /// Reads the mice that have something; one that is unplugged or turns out to be a keyboard
    /// goes, and what it held is let go.
    fn read(&mut self, watched: &[libc::pollfd], out: &mut Vec<SdlEvent>) {
        let mut ready = watched[1..].iter().map(|f| f.revents != 0);
        let keyboards = self.keyboards;
        self.mice.retain_mut(|mouse| {
            if !ready.next().unwrap_or(false) {
                return true;
            }
            let reports = &mut mouse.reports;
            let here = read(&mouse.file, |kind, code, value| {
                reports.feed(kind, code, value, out);
            });
            if here && !reports.keyboard {
                if reports.unsure {
                    reports.correct(&keys_down(&mouse.file), out);
                }
                return true;
            }
            reports.correct(&[], out);
            if reports.keyboard {
                logf!("USB mouse: \"{}\" sends keys, back to the TV", mouse.device);
                let mut keyboards = keyboards.lock().unwrap_or_else(|p| p.into_inner());
                keyboards.insert(mouse.device.clone());
            } else {
                logf!("USB mouse: \"{}\" is gone", mouse.device);
            }
            false
        });
    }
}

fn run(id: u16, stopped: &UnixStream, tx: &Sender<Event>, keyboards: &Keyboards) {
    let mut reader = Reader {
        id,
        stopped,
        tx,
        keyboards,
        seen: HashMap::new(),
        mice: Vec::new(),
        unreadable: false,
    };
    let mut watched = reader.watched();
    let mut next_scan = Instant::now();
    let mut next_motion = Instant::now();
    let mut out = Vec::new();
    loop {
        if Instant::now() >= next_scan {
            let held = reader.scan();
            next_scan = Instant::now() + if held { SCAN_HELD } else { SCAN };
        }
        if watched.len() != reader.mice.len() + 1 {
            watched = reader.watched();
        }
        let waiting = !out.is_empty() || reader.mice.iter().any(|m| m.reports.motion != (0, 0));
        let until = if waiting {
            next_motion.min(next_scan)
        } else {
            next_scan
        };
        // Rounded up, so that a wait below a millisecond does not spin.
        let wait = until.saturating_duration_since(Instant::now());
        let ms = wait.as_micros().div_ceil(1000) as c_int;
        // SAFETY: `watched` is a valid array of its own length, and its descriptors are open: it
        // is built anew whenever a mouse comes or goes.
        let count = unsafe { libc::poll(watched.as_mut_ptr(), watched.len() as libc::nfds_t, ms) };
        if count > 0 {
            if watched[0].revents != 0 {
                return;
            }
            reader.read(&watched, &mut out);
            if watched.len() != reader.mice.len() + 1 {
                watched = reader.watched();
            }
        }
        let now = Instant::now();
        if now >= next_motion {
            // Behind a full queue, movement goes on adding up here.
            if out.is_empty() {
                out.extend(reader.mice.iter_mut().filter_map(|m| m.reports.moved()));
            }
            if !out.is_empty() {
                next_motion = now + MOTION;
            }
        }
        deliver(&mut out, sdl::push);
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
        // Mice and receivers list keys they never send.
        let keys = device("Gaming Mouse", "usb-xhci-1/input1", &[left, 30, 115]);
        assert!(keys.is_mouse());
        assert_eq!(keys.left_alone(), None);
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
        let mut reports = Reports::new(7);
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
        assert!(out.iter().all(|e| e.taken_mouse() == Some(7)));
        assert!(reports.moved().is_none());

        // The side buttons, as SDL numbers them, and a release.
        for code in [BTN_LEFT, BTN_LEFT + 2, BTN_LEFT + 3, BTN_LEFT + 4] {
            out.clear();
            reports.feed(EV_KEY, code, 1, &mut out);
            reports.feed(EV_KEY, code, 0, &mut out);
            assert_eq!(out[1].mouse_button().0, sdl_button(code));
            assert_eq!(out[1].kind(), sdl::MOUSEBUTTONUP);
        }
        assert_eq!(
            [0, 1, 2, 3, 4].map(|b| sdl_button(BTN_LEFT + b)),
            [1, 3, 2, 4, 5]
        );
    }

    fn ups(out: &[SdlEvent]) -> Vec<u8> {
        out.iter()
            .filter(|e| e.kind() == sdl::MOUSEBUTTONUP)
            .map(|e| e.mouse_button().0)
            .collect()
    }

    #[test]
    fn a_mouse_that_goes_away_lets_its_buttons_go() {
        let mut reports = Reports::new(7);
        let mut out = Vec::new();
        reports.feed(EV_KEY, BTN_LEFT, 1, &mut out);
        reports.feed(EV_KEY, BTN_LEFT + 1, 1, &mut out);
        reports.correct(&[], &mut out);
        reports.correct(&[], &mut out);
        assert_eq!(ups(&out), [1, 3], "each once");
    }

    #[test]
    fn after_dropped_events_the_held_buttons_are_what_is_down() {
        let mut reports = Reports::new(7);
        let mut out = Vec::new();
        reports.feed(EV_KEY, BTN_LEFT, 1, &mut out);
        reports.feed(EV_SYN, SYN_DROPPED, 0, &mut out);
        // The rest of a torn report counts for nothing.
        reports.feed(EV_REL, REL_X, 500, &mut out);
        reports.feed(EV_SYN, SYN_REPORT, 0, &mut out);
        assert!(reports.unsure);
        assert_eq!(reports.motion, (0, 0));
        out.clear();
        let mut down = [0; KEY_BYTES];
        let right = usize::from(BTN_LEFT) + 1;
        down[right / 8] |= 1 << (right % 8);
        reports.correct(&down, &mut out);
        assert_eq!(ups(&out), [1]);
        assert_eq!(out[1].kind(), sdl::MOUSEBUTTONDOWN);
        assert_eq!(out[1].mouse_button().0, 3);
        reports.feed(EV_REL, REL_X, 5, &mut out);
        assert_eq!(reports.motion, (5, 0), "whole reports count again");
    }

    #[test]
    fn a_full_queue_keeps_a_release_for_the_next_try() {
        let mut out = vec![
            SdlEvent::of_taken_motion(7, 1, 1),
            SdlEvent::of_taken_button(7, 1, false),
        ];
        let mut room = 1;
        deliver(&mut out, |_| {
            room -= 1;
            room >= 0
        });
        assert_eq!(ups(&out), [1]);
        deliver(&mut out, |_| true);
        assert!(out.is_empty());
    }

    #[test]
    fn a_device_that_sends_a_key_goes_back_to_the_tv() {
        // A letter, volume up, and OK.
        for key in [30, 115, KEY_OK] {
            let mut reports = Reports::new(7);
            let mut out = Vec::new();
            reports.feed(EV_KEY, BTN_LEFT, 1, &mut out);
            reports.feed(EV_REL, REL_X, 1, &mut out);
            assert!(!reports.keyboard);
            reports.feed(EV_KEY, key, 1, &mut out);
            assert!(reports.keyboard);
        }
    }

    #[test]
    fn events_of_a_mouse_given_back_before_count_no_more() {
        let now = UsbMouse {
            id: 8,
            stop: None,
            thread: None,
        };
        assert!(now.sent(&SdlEvent::of_taken_button(8, 1, true)));
        assert!(!now.sent(&SdlEvent::of_taken_button(7, 1, true)));
        assert!(!now.sent(&SdlEvent::default()));
    }

    #[test]
    fn requests_are_the_kernels() {
        assert_eq!(read_request(EVIOCGKEY, 96), 0x8060_4518);
        assert_eq!(read_request(EVIOCGBIT + 2, 2), 0x8002_4522);
    }
}
