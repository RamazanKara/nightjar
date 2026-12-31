//! The helper's work for one connection: it reads Nightjar's request, takes the device when an
//! administrator approved it for the user who asks, and serves it on the connection until
//! Nightjar closes its end. It watches for the device being unplugged meanwhile ([`watch`]),
//! says so and ends, which ends the attachment: the PC would keep a device that is no longer
//! there.

use std::fmt::Display;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nightjar_core::usb::{serve as serve_usbip, UsbDevice};
use rusb::UsbContext;

use super::{ids_text, peer_uid, receive_line, Answer, Layout, Request, UnixTunnel, EXIT_BROKE, EXIT_REFUSED, EXIT_USAGE, SAYS, UNPLUGGED, VERSION};

/// A hub, which is never taken: every device behind it would go with it.
const CLASS_HUB: u8 = 9;
/// How long a program that connected may take to send its request, all of it: Nightjar sends
/// it as it connects, and whoever else connects does not keep a root process for long.
const REQUEST_WAIT: Duration = Duration::from_secs(3);
/// How often the helper looks whether its device is still plugged in, and how many looks in a
/// row must miss it: one alone may come while the device is only being reset.
const WATCH: Duration = Duration::from_millis(200);
pub const WATCH_MISSES: u32 = 2;
/// Bounded wait per libusb hotplug event-loop iteration so `HotplugWatcher::drop`
/// never stalls teardown if `interrupt_handle_events` races with loop entry.
const HOTPLUG_EVENT_POLL: Duration = Duration::from_millis(200);

/// Where what the helper says goes: the connection Nightjar sent with its request, which
/// Nightjar writes to its log line by line. Nowhere when none came.
pub struct Says(Mutex<Option<std::fs::File>>);

impl Says {
    pub fn new(to: Option<OwnedFd>) -> Self {
        Self(Mutex::new(to.map(std::fs::File::from)))
    }

    /// Says `words`. Nightjar may be gone already, which nothing can be done about.
    pub fn say(&self, words: impl Display) {
        if let Some(to) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = writeln!(to, "{SAYS} {words}");
        }
    }

    /// Passes on a `line` the code that serves the device printed, as it is.
    fn pass(&self, line: &[u8]) {
        if let Some(to) = self.0.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            let _ = to.write_all(line).and_then(|()| if line.ends_with(b"\n") { Ok(()) } else { to.write_all(b"\n") });
        }
    }
}

/// Makes `printed` (the helper's stderr) one end of a pipe whose other end a thread of the
/// helper reads into `says`, line by line, until `printed` is closed or made something else:
/// what the code that serves the device prints goes where the helper's own words go. `printed`
/// is not made Nightjar's connection itself, because printing to that fails once Nightjar is
/// gone, and `eprintln!` panics when it does: in the middle of giving the device back.
pub fn print_through(says: Arc<Says>, printed: RawFd) -> std::io::Result<std::thread::JoinHandle<()>> {
    let mut ends = [0; 2];
    // SAFETY: pipe fills `ends` with two new descriptors, which nothing else owns yet, and
    // fcntl only marks them as not for the programs this one starts.
    let (read, write) = unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 { return Err(std::io::Error::last_os_error()); }
        for end in ends { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC); }
        (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]))
    };
    let reading = std::thread::Builder::new().name("usb-helper-says".into()).spawn(move || {
        let (mut lines, mut line) = (BufReader::new(std::fs::File::from(read)), Vec::new());
        while lines.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
            says.pass(&line);
            line.clear();
        }
    })?;
    // SAFETY: both are open descriptors of this process. The pipe's own writing end closes
    // when this returns, so the thread ends once `printed` is no longer the pipe.
    if unsafe { libc::dup2(write.as_raw_fd(), printed) } < 0 { return Err(std::io::Error::last_os_error()); }
    Ok(reading)
}

/// The helper's connection to Nightjar, for [`let_go`]: one helper holds one device.
static HOLDING: AtomicI32 = AtomicI32::new(-1);

/// A signal that would end the helper closes its connection instead, so that it stops serving
/// and gives the device back to macOS's driver before it ends. The removal of the helper sends
/// one ([`Layout::remove`](super::Layout::remove)), and launchd when the Mac shuts down.
extern "C" fn let_go(_: libc::c_int) {
    close_connection(&HOLDING);
}

/// Closes the connection `held` names, if it still names one.
fn close_connection(held: &AtomicI32) {
    let connection = held.load(Ordering::Acquire);
    // SAFETY: shutdown is async-signal-safe, and on anything but an open socket it only fails.
    if connection >= 0 { unsafe { libc::shutdown(connection, libc::SHUT_RDWR) }; }
}

/// Stops the unplug watcher and forgets the connection, in `held` and for [`let_go`], before
/// its descriptor closes, even on early return or panic unwind.
struct HoldGuard<'a> {
    fd: i32,
    stop: &'a AtomicBool,
    held: &'a AtomicI32,
    tunnel: Option<Arc<UnixTunnel>>,
}

impl Drop for HoldGuard<'_> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.held.store(-1, Ordering::Release);
        let _ = HOLDING.compare_exchange(self.fd, -1, Ordering::Release, Ordering::Relaxed);
        drop(self.tunnel.take());
    }
}

/// Takes the device with `open`, answers on `stream` how that went, then serves the device
/// there until Nightjar closes its end. `held` names the connection for as long as closing it
/// ends the serving. The helper's exit code.
pub fn hold(stream: UnixStream, says: &Says, stop: &AtomicBool, held: &AtomicI32, open: impl FnOnce() -> Result<Arc<dyn UsbDevice>, rusb::Error>) -> i32 {
    let mut guard = HoldGuard { fd: stream.as_raw_fd(), stop, held, tunnel: None };
    held.store(guard.fd, Ordering::Release);
    let device = match open() {
        Ok(device) => device,
        Err(e) => {
            let kind = match e {
                rusb::Error::NoDevice | rusb::Error::NotFound => "unplugged",
                rusb::Error::Busy => "busy",
                _ => "other",
            };
            let _ = (&stream).write_all(Answer::Refused(format!("{kind} {e}")).line().as_bytes());
            says.say(format_args!("the device could not be taken: {e}"));
            return EXIT_REFUSED;
        }
    };
    let writer = match (&stream).write_all(Answer::Held.line().as_bytes()).and_then(|()| stream.try_clone()) {
        Ok(writer) => writer,
        Err(e) => {
            device.close();
            says.say(format_args!("Nightjar went away: {e}"));
            return EXIT_BROKE;
        }
    };
    let tunnel = Arc::new(UnixTunnel { reader: stream, writer: Mutex::new(writer) });
    // Keeps the connection open until `guard` drops, after `stop` is set and `held` cleared.
    guard.tunnel = Some(Arc::clone(&tunnel));
    // Closes the device when it returns: libusb lets go of every interface, and macOS's
    // driver has the device again.
    match serve_usbip(tunnel, device) {
        Ok(()) => 0,
        Err(e) => {
            says.say(e);
            EXIT_BROKE
        }
    }
}

/// Watches, on a thread of the helper, whether its device is still `plugged` in, and runs
/// `gone` once it was seen and then missed `misses` looks in a row, `every` apart. Stops early
/// once `stop` is set. The PC hears nothing of an unplugged device but transfers that fail, and
/// would keep one that is no longer there.
pub fn watch(
    plugged: impl Fn() -> bool + Send + 'static,
    every: Duration,
    misses: u32,
    stop: Arc<AtomicBool>,
    gone: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("usb-helper-watch".into()).spawn(move || {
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
    })
}

/// The helper's work on `stream` once it has read `line` from it: answers a request that is
/// none of this version's, or one for a device `approved` does not allow the user at the other
/// end, and ends; else takes the device with `open`, which also gives what tells whether it is
/// still plugged in, and serves it ([`hold`]) until Nightjar closes its end or the device is
/// unplugged. The helper's exit code.
pub fn serve_on<P: Fn() -> bool + Send + 'static>(
    stream: UnixStream,
    line: &str,
    says: Arc<Says>,
    approved: impl FnOnce(u32, (u16, u16)) -> bool,
    open: impl FnOnce(&Request) -> rusb::Result<(Arc<dyn UsbDevice>, P)>,
) -> i32 {
    let answer = |answer: Answer| {
        let _ = (&stream).write_all(answer.line().as_bytes());
    };
    let Some(request) = Request::parse(line) else {
        answer(Answer::Mismatch);
        says.say(format_args!("it is version {VERSION}, and was asked as another version asks"));
        return EXIT_USAGE;
    };
    // Whoever connected is the user the approval is looked up for.
    if !peer_uid(&stream).is_some_and(|uid| approved(uid, request.ids)) {
        answer(Answer::Unapproved);
        says.say(format_args!("no administrator approved {} for the user who asks", ids_text(request.ids)));
        return EXIT_REFUSED;
    }
    let (stop, held) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicI32::new(-1)));
    let (watch_stop, watched, unplugged) = (Arc::clone(&stop), Arc::clone(&held), Arc::clone(&says));
    hold(stream, &says, &stop, &held, || {
        let (device, plugged) = open(&request)?;
        // Unplugged: says so, where Nightjar reads it, then closes the connection, which ends
        // the serving as Nightjar's closing it would.
        let watching = watch(plugged, WATCH, WATCH_MISSES, watch_stop, move || {
            unplugged.say(UNPLUGGED);
            close_connection(&watched);
        });
        if let Err(e) = watching { says.say(format_args!("no thread to watch for the device being unplugged: {e}")); }
        Ok(device)
    })
}

/// Hotplug state updated by libusb's Darwin/USB event thread so unplug detection does not poll
/// `context.devices()` every 200 ms.
#[derive(Default)]
struct HotplugState {
    left: AtomicBool,
}

struct DeviceWatchHandler {
    busid: String,
    bus: u8,
    address: u8,
    vid: u16,
    pid: u16,
    state: Arc<HotplugState>,
}

impl rusb::Hotplug<rusb::Context> for DeviceWatchHandler {
    fn device_arrived(&mut self, device: rusb::Device<rusb::Context>) {
        let Ok(desc) = device.device_descriptor() else { return };
        if (desc.vendor_id(), desc.product_id()) != (self.vid, self.pid) {
            return;
        }
        let Ok(ports) = device.port_numbers() else { return };
        if crate::busid(device.bus_number(), &ports) == self.busid {
            self.state.left.store(false, Ordering::Release);
        }
    }

    fn device_left(&mut self, device: rusb::Device<rusb::Context>) {
        let matches_addr = (device.bus_number(), device.address()) == (self.bus, self.address);
        let matches_ports = device.device_descriptor().is_ok_and(|desc| {
            (desc.vendor_id(), desc.product_id()) == (self.vid, self.pid)
        }) && device
            .port_numbers()
            .is_ok_and(|ports| crate::busid(device.bus_number(), &ports) == self.busid);
        if matches_addr || matches_ports {
            self.state.left.store(true, Ordering::Release);
        }
    }
}

struct HotplugWatcher {
    context: rusb::Context,
    stop: Arc<AtomicBool>,
    state: Arc<HotplugState>,
    _registration: rusb::Registration<rusb::Context>,
    thread: Option<std::thread::JoinHandle<()>>,
    busid: String,
    vid: u16,
    pid: u16,
}

impl HotplugWatcher {
    fn is_plugged(&self) -> bool {
        if !self.state.left.load(Ordering::Acquire) {
            return true;
        }
        // Confirm once after a left event in case the device only re-enumerated across a reset.
        let still_there = self.context.devices().map_or(true, |devices| {
            crate::plugged_in(&devices, &self.busid, self.vid, self.pid).is_some()
        });
        if still_there {
            self.state.left.store(false, Ordering::Release);
        }
        still_there
    }
}

impl Drop for HotplugWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.context.interrupt_handle_events();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The opened USB device and a predicate reporting whether it is still plugged in.
type OpenedLibusbDevice = (Arc<dyn UsbDevice>, Box<dyn Fn() -> bool + Send>);

/// The device at `request`'s busid through libusb, which as root takes it from macOS's driver,
/// and whether it is still plugged in, backed by libusb hotplug callbacks when available.
fn open_through_libusb(request: &Request) -> rusb::Result<OpenedLibusbDevice> {
    let (busid, (vid, pid)) = (request.busid.clone(), request.ids);
    let context = rusb::Context::new()?;
    let device = crate::plugged_in(&context.devices()?, &busid, vid, pid).ok_or(rusb::Error::NoDevice)?;
    if device.device_descriptor()?.class_code() == CLASS_HUB { return Err(rusb::Error::NotSupported); }
    let (bus, address) = (device.bus_number(), device.address());
    let opened = crate::libusb::open_device(&device, &busid, vid, pid, None)?;

    // Dedicated libusb context for hotplug events so `usb-helper-hotplug` never shares
    // `handle_events` with `usb-libusb-events` (`libusb.rs` single-event-thread invariant).
    if rusb::has_hotplug()
        && let Ok(hotplug_ctx) = rusb::Context::new()
    {
        let state = Arc::new(HotplugState::default());
        let handler = DeviceWatchHandler {
            busid: busid.clone(),
            bus,
            address,
            vid,
            pid,
            state: Arc::clone(&state),
        };
        if let Ok(registration) = rusb::HotplugBuilder::new()
            .vendor_id(vid)
            .product_id(pid)
            .register(&hotplug_ctx, Box::new(handler))
        {
            let stop = Arc::new(AtomicBool::new(false));
            let event_ctx = hotplug_ctx.clone();
            let event_stop = Arc::clone(&stop);
            if let Ok(thread) = std::thread::Builder::new()
                .name("usb-helper-hotplug".into())
                .spawn(move || {
                    while !event_stop.load(Ordering::Acquire) {
                        if event_ctx.handle_events(Some(HOTPLUG_EVENT_POLL)).is_err()
                            && !event_stop.load(Ordering::Acquire)
                        {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                })
            {
                let watcher = HotplugWatcher {
                    context: hotplug_ctx,
                    stop,
                    state,
                    _registration: registration,
                    thread: Some(thread),
                    busid,
                    vid,
                    pid,
                };
                return Ok((opened, Box::new(move || watcher.is_plugged())));
            }
        }
    }

    // Fallback when libusb lacks hotplug support: a list that can't be read says nothing.
    Ok((opened, Box::new(move || context.devices().map_or(true, |devices| crate::plugged_in(&devices, &busid, vid, pid).is_some()))))
}

/// The connection launchd accepted, which it made this process's stdin, stdout and stderr, as
/// a descriptor of its own; the three are /dev/null from here on, so that nothing a library
/// prints reaches the connection.
fn take_stdin() -> std::io::Result<UnixStream> {
    // SAFETY: the call only makes a descriptor of this process: a copy of stdin above the
    // standard three, which nothing else owns yet.
    let stream = unsafe {
        let connection = libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 3);
        if connection < 0 { return Err(std::io::Error::last_os_error()); }
        UnixStream::from_raw_fd(connection)
    };
    nothing_at(&[libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO])?;
    Ok(stream)
}

/// Makes each of `descriptors` /dev/null, whatever it was.
fn nothing_at(descriptors: &[RawFd]) -> std::io::Result<()> {
    // SAFETY: the calls only make and replace descriptors of this process, and the one opened
    // here is closed here unless it became one of `descriptors` itself.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR);
        if null < 0 { return Err(std::io::Error::last_os_error()); }
        for descriptor in descriptors { libc::dup2(null, *descriptor); }
        if !descriptors.contains(&null) { libc::close(null); }
    }
    Ok(())
}

/// What launchd starts for a connection to the helper's socket: the helper's exit code.
pub(super) fn serve(layout: &Layout) -> i32 {
    // Run by hand, its stdin is no connection: it says so where it was run.
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both pointers are to locals, and getpeereid only fails on what is no connected
    // socket.
    if unsafe { libc::getpeereid(libc::STDIN_FILENO, &mut uid, &mut gid) } != 0 {
        eprintln!("{SAYS} launchd starts it, with Nightjar's connection as its stdin");
        return EXIT_USAGE;
    }
    let Ok(stream) = take_stdin() else { return EXIT_BROKE };
    HOLDING.store(stream.as_raw_fd(), Ordering::Release);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: `let_go` only loads an atomic and calls shutdown, both async-signal-safe.
        unsafe { libc::signal(signal, let_go as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let Ok((line, log)) = receive_line(&stream, REQUEST_WAIT) else { return EXIT_BROKE };
    // The USB/IP server waits on this connection for as long as the PC sends nothing.
    let _ = stream.set_read_timeout(None);
    // What the libusb code prints goes where the helper's own words go, to Nightjar's log.
    let says = Arc::new(Says::new(log));
    let printing = print_through(Arc::clone(&says), libc::STDERR_FILENO);
    if let Err(e) = &printing { says.say(format_args!("what serving the device prints is lost: {e}")); }
    let code = serve_on(stream, &line, says, |uid, ids| layout.allows(uid, ids), open_through_libusb);
    HOLDING.store(-1, Ordering::Release);
    // The last of what was printed reaches Nightjar before the helper ends.
    if let (Ok(printing), Ok(())) = (printing, nothing_at(&[libc::STDERR_FILENO])) { let _ = printing.join(); }
    code
}
