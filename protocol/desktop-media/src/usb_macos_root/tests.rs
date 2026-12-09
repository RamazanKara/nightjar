use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use nightjar_core::usb::fake::{self, FakeDevice};
use nightjar_core::usb::{Blocking, TcpTunnel};

use super::*;

const IDS: (u16, u16) = (fake::VENDOR, fake::PRODUCT);
const CANCELLED: &str = "0:112: execution error: User canceled. (-128)";

/// The user the tests run as, who stands in for root.
fn me() -> u32 {
    // SAFETY: geteuid has no preconditions and always succeeds.
    unsafe { libc::geteuid() }
}

fn prompt_failed() -> String {
    tr("Forwarding this device needs your password, and the prompt was cancelled or failed.").to_owned()
}

/// A prompt that ran nothing: it says `said` and ends with `code`, as `osascript` does.
fn ends(code: i32, said: &str) -> std::io::Result<Child> {
    Command::new("/bin/sh").arg("-c").arg(format!("echo {} >&2; exit {code}", quoted(said)))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
}

/// A prompt whose password was given, and whose helper holds the device itself: it lives until
/// Nightjar waits for it to end (which closes the stdin `cat` reads) or kills it.
fn granted() -> std::io::Result<Child> {
    Command::new("/bin/cat").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
}

/// The helper that holds the device, as a thread: it is connected to `socket`, for what it
/// says and for the device, when this returns, and holds what `open` gives it.
fn helper_with(socket: &Path, open: impl FnOnce() -> Result<Arc<dyn UsbDevice>, rusb::Error> + Send + 'static) -> std::thread::JoinHandle<i32> {
    let mut log = UnixStream::connect(socket).unwrap();
    let stream = UnixStream::connect(socket).unwrap();
    std::thread::spawn(move || {
        log.write_all(b"holding it\n").unwrap();
        let stop = AtomicBool::new(false);
        hold(stream, &stop, open)
    })
}

/// The PC's USB/IP driver, as far as the checks below need it.
struct Driver {
    stream: TcpStream,
    devid: u32,
    seqnum: u32,
    /// The submits not answered yet, and whether each reads.
    reads: HashMap<u32, bool>,
}

impl Driver {
    /// The driver's end of a tunnel `device` is served on, as the forwarder serves it.
    fn serving(device: Arc<dyn UsbDevice>) -> (Self, std::thread::JoinHandle<Result<(), nightjar_core::usb::ServeError>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let tunnel = Arc::new(TcpTunnel::new(ours).unwrap());
        (Self { stream, devid: 0, seqnum: 0, reads: HashMap::new() }, std::thread::spawn(move || serve(tunnel, device)))
    }

    fn import(&mut self, busid: &str) -> wire::Device {
        self.stream.write_all(&wire::import_request(busid).unwrap()).unwrap();
        let mut head = [0; wire::OP_HEADER_BYTES];
        self.stream.read_exact(&mut head).unwrap();
        let head = wire::OpHeader::decode(&head);
        assert_eq!((head.code, head.status), (wire::OP_REP_IMPORT, 0));
        let mut device = [0; wire::DEVICE_BYTES];
        self.stream.read_exact(&mut device).unwrap();
        let device = wire::Device::decode(&device).unwrap();
        self.devid = (device.busnum << 16) | device.devnum;
        device
    }

    /// Submits a transfer that reads `length` bytes, or one that sends `data`; its seqnum.
    fn submit(&mut self, endpoint: u8, length: u32, setup: [u8; 8], data: Option<&[u8]>) -> u32 {
        self.seqnum += 1;
        self.reads.insert(self.seqnum, data.is_none());
        let direction = if data.is_none() { wire::DIR_IN } else { wire::DIR_OUT };
        let base = wire::Base { seqnum: self.seqnum, devid: self.devid, direction, ep: u32::from(endpoint) };
        let header = wire::Header::Submit { base, flags: 0, length, start_frame: 0, packets: wire::NOT_ISO, interval: 1, setup };
        self.stream.write_all(&header.encode()).unwrap();
        self.stream.write_all(data.unwrap_or_default()).unwrap();
        self.seqnum
    }

    /// The next reply: the submit it answers, its status and what it read; None when none came
    /// before the stream's read timeout.
    fn reply(&mut self) -> Option<(u32, i32, Vec<u8>)> {
        let mut head = [0; wire::HEADER_BYTES];
        self.stream.read_exact(&mut head).ok()?;
        let Some(wire::Header::RetSubmit { base, status, length, .. }) = wire::Header::decode(&head) else { panic!("not a reply: {head:02x?}") };
        let reads = self.reads.remove(&base.seqnum).unwrap_or_else(|| panic!("a reply to {}, which was not submitted", base.seqnum));
        let mut data = vec![0; if reads { length as usize } else { 0 }];
        self.stream.read_exact(&mut data).unwrap();
        Some((base.seqnum, status, data))
    }

    /// The reply to `seqnum`; the others that come before it are left out.
    fn answer(&mut self, seqnum: u32) -> (i32, Vec<u8>) {
        loop {
            let (answered, status, data) = self.reply().unwrap_or_else(|| panic!("no reply to {seqnum}"));
            if answered == seqnum { return (status, data); }
        }
    }

    /// A control IN transfer's status and data.
    fn ask(&mut self, request_type: u8, request: u8, value: u16, length: u16) -> (i32, Vec<u8>) {
        let (value, wire_length) = (value.to_le_bytes(), length.to_le_bytes());
        let seqnum = self.submit(0, u32::from(length), [request_type, request, value[0], value[1], 0, 0, wire_length[0], wire_length[1]], None);
        self.answer(seqnum)
    }

    /// A control OUT transfer's status.
    fn tell(&mut self, request_type: u8, request: u8, value: u16, data: &[u8]) -> i32 {
        let (value, length) = (value.to_le_bytes(), (data.len() as u16).to_le_bytes());
        let seqnum = self.submit(0, data.len() as u32, [request_type, request, value[0], value[1], 0, 0, length[0], length[1]], Some(data));
        self.answer(seqnum).0
    }
}

#[test]
fn the_helper_serves_the_device_to_the_pc_through_nightjar() {
    let device = FakeDevice::new("1-4");
    let (held, mut helper, mut socket) = (device.clone(), None, PathBuf::new());
    let root = open_with("1-4", IDS, 0xff, me(), &|| true, |at| {
        socket = at.to_owned();
        helper = Some(helper_with(at, move || Ok(Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>)));
        granted()
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    assert!(!socket.parent().unwrap().exists(), "nothing listens once the helper connected");
    // The device is the helper's, as it opened it; its class is what Nightjar read.
    assert_eq!((root.describe().path.as_str(), root.class()), ("/fake/1-4", 0xff));

    let (mut driver, serving) = Driver::serving(root.clone());
    let described = driver.import("1-4");
    assert_eq!((described.vendor, described.product, described.busid.as_str()), (fake::VENDOR, fake::PRODUCT, "1-4"));
    assert_eq!(driver.ask(0x80, 6, 0x0100, 18), (0, fake::DEVICE_DESCRIPTOR.to_vec()));
    device.push_report(vec![1, 2, 3]);
    let read = driver.submit(fake::INTERRUPT, 8, [0; 8], None);
    assert_eq!(driver.answer(read), (0, vec![1, 2, 3]));
    assert!(root.relay().unwrap().is_err(), "the helper serves the device once");

    // The PC detaches: Nightjar closes its end, and the helper lets go of the device.
    drop(driver);
    serving.join().unwrap().unwrap();
    assert_eq!(helper.unwrap().join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
}

#[test]
fn closing_the_device_ends_the_helper() {
    let device = FakeDevice::new("1-4");
    let (held, mut helper) = (device.clone(), None);
    let root = open_with("1-4", IDS, 3, me(), &|| true, |at| {
        helper = Some(helper_with(at, move || Ok(Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>)));
        granted()
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    assert!(root.release(true));
    assert_eq!(helper.unwrap().join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
    assert!(!root.release(true), "given back once");
    // macOS brings the device up again now: the automatic attach waits before it looks.
    assert!(coming_back());
}

#[test]
fn a_device_unplugged_while_the_helper_has_it_ends_its_attachment() {
    let (device, plugged, looked) = (FakeDevice::new("7-7"), Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
    let (held, there, seen, mut helper) = (device.clone(), plugged.clone(), looked.clone(), None);
    let root = open_with("7-7", IDS, 3, me(), &|| true, |at| {
        // As `helper` puts it together: it watches its device, says when it is unplugged and
        // closes its connection.
        let (mut log, stream) = (UnixStream::connect(at)?, UnixStream::connect(at)?);
        let closing = stream.try_clone()?;
        helper = Some(std::thread::spawn(move || {
            let stop = Arc::new(AtomicBool::new(false));
            let watch_stop = Arc::clone(&stop);
            hold(stream, &stop, move || {
                let plugged = move || {
                    let there = there.load(Ordering::SeqCst);
                    seen.fetch_or(there, Ordering::SeqCst);
                    there
                };
                watch(plugged, Duration::from_millis(5), WATCH_MISSES, watch_stop, move || {
                    log.write_all(format!("{SAYS} {UNPLUGGED}\n").as_bytes()).unwrap();
                    let _ = closing.shutdown(std::net::Shutdown::Both);
                });
                Ok(Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>)
            })
        }));
        granted()
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    let (mut driver, serving) = Driver::serving(root.clone());
    driver.import("7-7");
    // Unplugged, once the helper has seen it plugged in.
    while !looked.load(Ordering::SeqCst) { std::thread::sleep(Duration::from_millis(1)); }
    plugged.store(false, Ordering::SeqCst);
    // Nobody detached it: the helper ended, and the PC's tunnel closes with it.
    serving.join().unwrap().unwrap();
    assert_eq!(helper.unwrap().join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
    // The automatic attach hears of it, so that the device is one to attach when it is plugged
    // in again, and does not wait for a device that is not coming back.
    let (mut heard, by) = (Vec::new(), Instant::now() + Duration::from_secs(10));
    while !heard.iter().any(|busid| busid == "7-7") {
        assert!(Instant::now() < by, "nothing said that it was unplugged");
        std::thread::sleep(Duration::from_millis(5));
        heard.extend(take_unplugged());
    }
    assert!(!BACK_BY.lock().unwrap().iter().any(|(busid, _)| busid == "7-7"));
    assert!(!root.release(true), "closed with its attachment");
    assert!(!BACK_BY.lock().unwrap().iter().any(|(busid, _)| busid == "7-7"));
}

#[test]
fn the_helper_takes_two_missed_looks_at_a_device_it_has_seen_for_unplugged() {
    use std::sync::mpsc;
    // One miss alone is a device being reset; the look after the second says unplugged.
    let (looks, (said, hears)) = (Mutex::new([true, false, true, false, false].into_iter()), mpsc::channel());
    let looked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = looked.clone();
    let handle = watch(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        looks.lock().unwrap().next().unwrap_or(false)
    }, Duration::from_millis(1), WATCH_MISSES, Arc::new(AtomicBool::new(false)), move || said.send(()).unwrap());
    assert_eq!(hears.recv_timeout(Duration::from_secs(10)), Ok(()));
    assert_eq!(looked.load(Ordering::SeqCst), 5);
    if let Some(handle) = handle { handle.join().unwrap(); }
    // A device the helper's list never showed is not one it can miss; setting stop exits cleanly.
    let (said, hears) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let handle = watch(|| false, Duration::from_millis(20), WATCH_MISSES, Arc::clone(&stop), move || said.send(()).unwrap());
    assert_eq!(hears.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout));
    stop.store(true, Ordering::Release);
    if let Some(handle) = handle { handle.join().unwrap(); }
}

#[test]
fn the_stream_says_why_macos_asks_for_as_long_as_it_asks() {
    let first = AskingGuard::new("why".to_owned());
    assert_eq!(asking().as_deref(), Some("why"));
    assert_eq!(asking(), None, "said a moment ago");
    // Before the stream's notice goes away it is said again, so the notice stays.
    ASKING.lock().unwrap().last_mut().unwrap().2 = Instant::now().checked_sub(SAY_AGAIN);
    assert_eq!(asking().as_deref(), Some("why"));
    // A concurrent open pushes its own notice without clobbering the first on drop or unwind.
    let second = AskingGuard::new("second".to_owned());
    assert_eq!(asking().as_deref(), Some("second"));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _panicked = AskingGuard::new("panicked".to_owned());
        assert_eq!(asking().as_deref(), Some("panicked"));
        panic!("simulated failure");
    }));
    drop(first);
    // `second` is still active even though `first` dropped and `_panicked` unwound.
    ASKING.lock().unwrap().last_mut().unwrap().2 = Instant::now().checked_sub(SAY_AGAIN);
    assert_eq!(asking().as_deref(), Some("second"));
    drop(second);
    assert_eq!(asking(), None);
}

#[test]
fn the_prompt_says_why_nightjar_asks_and_when_it_asks_by_itself() {
    let by_hand = prompt("Thrustmaster T.16000M", true);
    assert_eq!(by_hand, trf("Nightjar wants to forward {} to the PC. macOS is using it, and only an administrator can take a device from macOS. macOS gets it back when you detach it or the stream ends.", &[&"Thrustmaster T.16000M"]));
    let automatic = prompt("Thrustmaster T.16000M", false);
    assert_eq!(automatic, format!("{by_hand} {}", tr("Nightjar is asking by itself because Automatic is ticked for this device. Cancel to leave it with macOS.")));
}

#[test]
fn the_prompt_ends_once_its_helper_started_the_one_that_holds_the_device() {
    // As `osascript` does: the helper it ran is gone, with the connections made.
    let device = FakeDevice::new("1-4");
    let (held, mut helper) = (device.clone(), None);
    let root = open_with("1-4", IDS, 3, me(), &|| true, |at| {
        helper = Some(helper_with(at, move || Ok(Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>)));
        let mut ended = ends(0, "")?;
        ended.wait()?;
        Ok(ended)
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    let (mut driver, serving) = Driver::serving(root.clone());
    driver.import("1-4");
    assert_eq!(driver.ask(0x80, 6, 0x0100, 18), (0, fake::DEVICE_DESCRIPTOR.to_vec()));
    drop(driver);
    serving.join().unwrap().unwrap();
    assert_eq!(helper.unwrap().join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
}

#[test]
fn the_helper_hands_its_connections_to_the_one_that_holds_the_device() {
    // In place of Nightjar: it says what it was started with and what its stdin gave it.
    let private = Private::new().unwrap();
    let program = private.0.join("held");
    std::fs::write(&program, "#!/bin/sh\nread -r said\necho \"$*: $said\" >&2\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (mut nightjar, stream) = UnixStream::pair().unwrap();
    let (heard, log) = UnixStream::pair().unwrap();
    heard.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    nightjar.write_all(b"the device's connection\n").unwrap();
    hand_on(&program, &log, &stream, "1-1.3.2", (0x044f, 0xb10a)).unwrap();
    // Only the one that was started holds them now: what it says ends when it does.
    drop((log, stream));
    let mut said = String::new();
    BufReader::new(heard).read_to_string(&mut said).unwrap();
    assert_eq!(said, "--usb-hold - 1-1.3.2 044f:b10a: the device's connection\n");
}

#[test]
fn a_cancelled_prompt_is_a_password_that_did_not_go_through() {
    let failures = crate::usb::password_failures();
    let cancelled = open_with("1-4", IDS, 3, me(), &|| true, |_| ends(1, CANCELLED));
    assert_eq!(cancelled.err(), Some(prompt_failed()));
    assert_eq!(crate::usb::password_failures(), failures + 1);
    // A wrong password, three times.
    let wrong = open_with("1-4", IDS, 3, me(), &|| true, |_| ends(1, "0:112: execution error: The administrator user name or password was incorrect. (-60005)"));
    assert_eq!(wrong.err(), Some(prompt_failed()));
    assert_eq!(crate::usb::password_failures(), failures + 2);
}

#[test]
fn a_prompt_that_is_up_goes_away_when_the_stream_ends() {
    // Nobody answers this prompt, and the stream ends a few looks later.
    let (looks, mut prompt) = (std::cell::Cell::new(0), None);
    let wanted = || {
        looks.set(looks.get() + 1);
        looks.get() < 4
    };
    let ended = open_with("1-4", IDS, 3, me(), &wanted, |_| {
        let up = Command::new("/bin/sleep").arg("600").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        prompt = Some(up.id());
        Ok(up)
    });
    assert_eq!(ended.err(), Some(tr("The stream ended.").to_owned()));
    // The prompt was ended, not left up for a password nothing waits for.
    let prompt = prompt.unwrap() as libc::pid_t;
    let gone = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the process is there.
    while unsafe { libc::kill(prompt, 0) } == 0 {
        assert!(Instant::now() < gone, "the prompt is still up");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_prompt_counts_so_that_a_later_failure_leaves_the_device_alone() {
    // The password was given and the helper has the device: what fails after this (the PC
    // refusing the request) must not have the automatic attach ask again.
    let asked = crate::usb::password_failures();
    let device = FakeDevice::new("1-4");
    let (held, mut helper) = (device.clone(), None);
    let root = open_with("1-4", IDS, 3, me(), &|| true, |at| {
        helper = Some(helper_with(at, move || Ok(Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>)));
        granted()
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(crate::usb::password_failures(), asked + 1);
    assert!(root.release(true));
    assert_eq!(helper.unwrap().join().unwrap(), 0);
}

#[test]
fn a_helper_macos_keeps_from_its_libraries_says_to_move_nightjar() {
    // As a Nightjar in the Downloads folder answered: root may run it, not read what it loads.
    let blocked = "7:104: execution error: dyld[46717]: Library not loaded: @rpath/libavcodec.63.dylib  Referenced from: <8C4EE6FE> /Users/jo/Downloads/Nightjar.app/Contents/MacOS/nightjar  Reason: tried: '/Users/jo/Downloads/Nightjar.app/Contents/Frameworks/libavcodec.63.dylib' (file system sandbox blocked open()) (1006)";
    let moved = open_with("1-4", IDS, 3, me(), &|| true, |_| ends(1, blocked));
    assert_eq!(moved.err(), Some(tr("macOS doesn’t let the USB helper read Nightjar where it is now. Move Nightjar to the Applications folder, then try again.").to_owned()));
    // Anything else `osascript` says is shown as it said it.
    let odd = open_with("1-4", IDS, 3, me(), &|| true, |_| ends(1, "7:104: execution error: sh: /Applications/Nightjar.app/Contents/MacOS/nightjar: No such file or directory (127)"));
    assert_eq!(odd.err(), Some(trf("The USB helper could not be started: {}", &[&"sh: /Applications/Nightjar.app/Contents/MacOS/nightjar: No such file or directory (127)"])));
}

#[test]
fn a_helper_that_never_reached_nightjar_says_why() {
    let said = format!("0:112: execution error: {SAYS} Nightjar's socket /gone/usb could not be reached: No such file or directory (69)");
    let failed = open_with("1-4", IDS, 3, me(), &|| true, |_| ends(1, &said));
    assert_eq!(failed.err(), Some(trf("The device could not be opened: {}", &[&"Nightjar's socket /gone/usb could not be reached: No such file or directory (69)"])));
    let missing = open_with("1-4", IDS, 3, me(), &|| true, |_| Err(std::io::ErrorKind::NotFound.into()));
    assert_eq!(missing.err(), Some(trf("The USB helper could not be started: {}", &[&std::io::Error::from(std::io::ErrorKind::NotFound)])));
}

#[test]
fn a_helper_that_cannot_take_the_device_says_why() {
    let cases = [
        (rusb::Error::NoDevice, tr("The device was unplugged.").to_owned()),
        (rusb::Error::Busy, tr("Another driver or program holds the device.").to_owned()),
        (rusb::Error::Access, trf("The device could not be taken from macOS: {}.", &[&rusb::Error::Access])),
    ];
    for (error, expected) in cases {
        let failures = crate::usb::password_failures();
        let mut helper = None;
        let refused = open_with("1-4", IDS, 3, me(), &|| true, |at| {
            helper = Some(helper_with(at, move || Err(error)));
            granted()
        });
        assert_eq!(refused.err(), Some(expected));
        assert_eq!(helper.unwrap().join().unwrap(), EXIT_REFUSED);
        assert_eq!(crate::usb::password_failures(), failures + 1, "the automatic attach leaves it alone");
    }
}

#[test]
fn a_helper_that_holds_another_device_is_not_served() {
    // Different busid: helper's USB/IP server refuses OP_REP_IMPORT with nonzero status.
    let mut helper = None;
    let refused = open_with("1-4", IDS, 3, me(), &|| true, |at| {
        helper = Some(helper_with(at, || Ok(Arc::new(Blocking::new(FakeDevice::new("1-5"))) as Arc<dyn UsbDevice>)));
        granted()
    });
    assert_eq!(refused.err(), Some(trf("The device could not be opened: {}", &[&"USB/IP import refused (status 1)"])));
    assert_eq!(helper.unwrap().join().unwrap(), EXIT_BROKE);

    // Same busid but mismatched vendor/product ids: helper's device is rejected after import.
    let mut helper = None;
    let other_ids = open_with("1-4", (fake::VENDOR ^ 1, fake::PRODUCT), 3, me(), &|| true, |at| {
        helper = Some(helper_with(at, || Ok(Arc::new(Blocking::new(FakeDevice::new("1-4"))) as Arc<dyn UsbDevice>)));
        granted()
    });
    assert_eq!(other_ids.err(), Some(trf("The device could not be opened: {}", &[&"the helper holds another device"])));
    assert_eq!(helper.unwrap().join().unwrap(), 0);
}

#[test]
fn only_the_helpers_user_connects() {
    // A program of another user (here: not the one the helper is to run as) finds the socket
    // while the prompt is up; the prompt is then cancelled.
    let mut stranger = None;
    let turned_away = open_with("1-4", IDS, 3, me() + 1, &|| true, |at| {
        let connected = UnixStream::connect(at)?;
        connected.set_read_timeout(Some(Duration::from_secs(10)))?;
        stranger = Some(connected);
        ends(1, CANCELLED)
    });
    assert_eq!(turned_away.err(), Some(prompt_failed()));
    // Nightjar closed the connection it took: the stranger reads its end.
    assert_eq!(stranger.unwrap().read(&mut [0; 8]).unwrap(), 0);
}

#[test]
fn only_the_helpers_command_line_starts_a_helper() {
    let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(helper(args(&[])), None);
    assert_eq!(helper(args(&["--version"])), None);
    assert_eq!(helper(args(&["stream", FLAG])), None);
    assert_eq!(helper(args(&[FLAG])), Some(EXIT_USAGE));
    assert_eq!(helper(args(&[FLAG, "/gone/usb", "1-4"])), Some(EXIT_USAGE));
    // No busid, and no vendor and product.
    assert_eq!(helper(args(&[FLAG, "/gone/usb", "-1", "044f:b10a"])), Some(EXIT_USAGE));
    assert_eq!(helper(args(&[FLAG, "/gone/usb", "1-4", "044f"])), Some(EXIT_USAGE));
    assert_eq!(helper(args(&[FLAG, "/gone/usb", "1-4", "044f:joystick"])), Some(EXIT_USAGE));
    // A Nightjar that went away meanwhile: the helper touches no device.
    assert_eq!(helper(args(&[FLAG, "/gone/usb", "1-4", "044f:b10a"])), Some(EXIT_NO_SOCKET));
}

#[test]
fn the_command_line_is_one_word_per_argument_to_sh() {
    assert_eq!(
        command_line("/Applications/Jo's Nightjar.app/Contents/MacOS/nightjar", "/tmp/n/usb", "1-1.3.2", (0x044f, 0xb10a)),
        r"exec '/Applications/Jo'\''s Nightjar.app/Contents/MacOS/nightjar' --usb-hold '/tmp/n/usb' '1-1.3.2' 044f:b10a",
    );
    let text = "Jo's \"Nightjar\" $HOME `id` \\ ;";
    let printed = Command::new("/bin/sh").arg("-c").arg(format!("printf %s {}", quoted(text))).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&printed.stdout), text);
}

#[test]
fn the_sockets_directory_is_the_users_alone_and_goes_away() {
    let private = Private::new().unwrap();
    let dir = private.0.clone();
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(dir.join(SOCKET).as_os_str().len() < SUN_PATH);
    std::fs::write(dir.join(SOCKET), b"").unwrap();
    drop(private);
    assert!(!dir.exists());
}

/// What a session on the Mac checks before forwarding a device macOS keeps for a driver. Plug
/// the device in, build Nightjar outside the Downloads folder (macOS keeps root out of it), and
/// run this with `--run-ignored only --no-capture`, with `NIGHTJAR_USB_PROBE=<vid:pid>` naming
/// the device and `NIGHTJAR_USB_HELPER=<path to the built nightjar>`. macOS asks for an
/// administrator's password; the device is then enumerated as Windows and its HID driver do
/// and its first interrupt IN endpoint read for `NIGHTJAR_USB_PROBE_SECONDS` (5 by default),
/// so move or press something on it. Then the port is reset, as the PC's driver does to
/// recover a device, and the device read again. At the end macOS's driver must have the
/// device again.
#[test]
#[ignore = "needs a USB device macOS keeps, plugged in, and an administrator's password"]
fn a_device_macos_keeps_attaches_behind_the_password_prompt() {
    let probe = std::env::var("NIGHTJAR_USB_PROBE").expect("NIGHTJAR_USB_PROBE names the device as vid:pid");
    assert!(std::env::var_os("NIGHTJAR_USB_HELPER").is_some(), "NIGHTJAR_USB_HELPER is the built nightjar");
    let seconds = std::env::var("NIGHTJAR_USB_PROBE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
    let local = crate::usb::list().unwrap().into_iter().find(|local| crate::usb::auto_key(local.vid, local.pid) == probe.to_ascii_lowercase());
    let local = local.unwrap_or_else(|| panic!("{probe} is not plugged in"));
    let refused = crate::usb::open_through_libusb(&local.busid, local.vid, local.pid).err();
    println!("{} {probe} {}: libusb without root: {refused:?}", local.busid, local.name);
    assert_eq!(refused, Some(rusb::Error::Access), "macOS does not keep this device from libusb: it needs no password");

    let opened = crate::usb::open(&local, true, &|| true).unwrap_or_else(|why| panic!("{why}"));
    let (mut driver, serving) = Driver::serving(opened);
    let described = driver.import(&local.busid);
    println!("  imported from {}: {:04x}:{:04x} release {:04x}, speed {}, {} interface(s)", described.path, described.vendor, described.product, described.bcd_device, described.speed, described.interfaces);
    println!("  device descriptor: {:02x?}", driver.ask(0x80, 6, 0x0100, 18));
    println!("  device qualifier: status {}", driver.ask(0x80, 6, 0x0600, 10).0);
    let (status, configuration) = driver.ask(0x80, 6, 0x0200, 1024);
    println!("  configuration: status {status}, {configuration:02x?}");
    for index in [0, 1, 2, 3, 0xee] {
        let (status, text) = driver.ask(0x80, 6, 0x0300 | index, 255);
        let units: Vec<u16> = text.get(2..).unwrap_or_default().as_chunks::<2>().0.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        println!("  string {index:#x}: status {status}, {:?}", String::from_utf16_lossy(&units));
    }
    // The first interrupt IN endpoint with its packet size, and the HID report descriptor's
    // length: the descriptors in the configuration, one after another.
    let (mut at, mut endpoint, mut report_length) = (0, None, None);
    while let Some(&[length, kind]) = configuration.get(at..at + 2).and_then(|head| head.as_array::<2>()) {
        if length < 2 { break; }
        let body = configuration.get(at + 2..at + usize::from(length)).unwrap_or_default();
        if let (5, Some(&[address, attributes, low, high])) = (kind, body.first_chunk::<4>())
            && endpoint.is_none() && address & 0x80 != 0 && attributes & 3 == 3
        {
            endpoint = Some((address & 0x0f, u32::from(u16::from_le_bytes([low, high]) & 0x7ff)));
        }
        if let (0x21, Some(&[_, _, _, _, 0x22, low, high])) = (kind, body.first_chunk::<7>()) {
            report_length = Some(u16::from_le_bytes([low, high]));
        }
        at += usize::from(length);
    }
    // As Windows goes on: the configuration, then its HID driver's requests to the interface.
    println!("  SET_CONFIGURATION(1): status {}", driver.tell(0x00, 9, 1, &[]));
    println!("  GET_STATUS: {:02x?}", driver.ask(0x80, 0, 0, 2));
    if let Some(length) = report_length {
        println!("  SET_IDLE: status {}", driver.tell(0x21, 0x0a, 0, &[]));
        let (status, report) = driver.ask(0x81, 6, 0x2200, length + 64);
        println!("  report descriptor: status {status}, {} of {length} bytes", report.len());
        println!("  GET_REPORT(Input): {:02x?}", driver.ask(0xa1, 1, 0x0100, 64));
    }
    let read = |driver: &mut Driver, seconds: u64, what: &str| {
        let Some((endpoint, packet)) = endpoint else { return println!("  no interrupt IN endpoint to read") };
        driver.stream.set_read_timeout(Some(Duration::from_millis(250))).unwrap();
        let (started, mut reports, mut waiting) = (Instant::now(), 0u32, false);
        while started.elapsed() < Duration::from_secs(seconds) {
            if !waiting { driver.submit(endpoint, packet, [0; 8], None); }
            waiting = true;
            let Some((_, status, report)) = driver.reply() else { continue };
            waiting = false;
            assert_eq!(status, 0, "{} stopped answering", local.name);
            reports += 1;
            if reports <= 6 { println!("  report after {:?}: {report:02x?}", started.elapsed()); }
        }
        println!("  {what}: {reports} reports of up to {packet} bytes from endpoint {endpoint} in {seconds} s (a device left alone may send none)");
        driver.stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    };
    read(&mut driver, seconds, "attached");
    // What the PC's driver sends to recover a device: the port's reset.
    println!("  port reset: status {}", driver.tell(0x23, 3, 4, &[]));
    println!("  device descriptor after it: {:02x?}", driver.ask(0x80, 6, 0x0100, 18));
    read(&mut driver, seconds.min(5), "after the reset");
    drop(driver);
    println!("  detached: {:?}", serving.join().unwrap());

    // The helper lets go, and macOS's driver takes the device back: libusb is refused again.
    let started = Instant::now();
    let back = loop {
        let now = crate::usb::open_through_libusb(&local.busid, local.vid, local.pid).err();
        if now == Some(rusb::Error::Access) || started.elapsed() > Duration::from_secs(15) { break now; }
        std::thread::sleep(Duration::from_millis(250));
    };
    println!("  {:?} after the detach, libusb without root: {back:?}", started.elapsed());
    assert_eq!(back, Some(rusb::Error::Access), "macOS's driver did not take the device back");
}
