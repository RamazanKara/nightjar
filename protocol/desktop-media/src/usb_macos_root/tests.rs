use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::thread::JoinHandle;
use std::time::Instant;

use nightjar_core::usb::fake::{self, FakeDevice};
use nightjar_core::usb::{serve, Blocking, TcpTunnel};
use nightjar_desktop_usb::helper::{serve_on, watch, Layout, Says, EXIT_BROKE, EXIT_REFUSED, EXIT_USAGE, VERSION, WATCH_MISSES};

use super::*;

const IDS: (u16, u16) = (fake::VENDOR, fake::PRODUCT);
/// A joystick macOS keeps for its HID driver, and a gamepad.
const JOYSTICK: (u16, u16) = (0x044f, 0xb10a);
const GAMEPAD: (u16, u16) = (0x046d, 0xc21d);
const CANCELLED: &str = "0:112: execution error: User canceled. (-128)";

fn prompt_failed() -> String {
    let said = tr("Forwarding this device needs your password, and the prompt was cancelled or failed.").to_owned();
    assert_eq!(said, cancelled());
    said
}

/// A prompt that ran nothing: it says `said` and ends with `code`, as `osascript` does.
fn ends(code: i32, said: &str) -> std::io::Result<Child> {
    Command::new("/bin/sh").arg("-c").arg(format!("echo {} >&2; exit {code}", quoted(said)))
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()
}

/// A directory of a check's own, which goes away with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(of: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nightjar-usb-test-{}-{of}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    /// Where one of the helper's files is under it.
    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path.trim_start_matches('/'))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// What a fake helper's opening of a device gives: the device, and whether it is plugged in.
type Opened = rusb::Result<(Arc<dyn UsbDevice>, fn() -> bool)>;

/// A fake helper's device stays plugged in.
fn there() -> bool {
    true
}

/// The helper launchd starts for a connection, as a thread: Nightjar's end of the connection,
/// and the thread, which ends with the helper's exit code. It reads the request, asks
/// `approved` about the user who connected and holds what `open` gives it.
fn helper_with<P: Fn() -> bool + Send + 'static>(
    approved: impl FnOnce(u32, (u16, u16)) -> bool + Send + 'static,
    open: impl FnOnce(&Request) -> rusb::Result<(Arc<dyn UsbDevice>, P)> + Send + 'static,
) -> (UnixStream, JoinHandle<i32>) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let helper = std::thread::spawn(move || {
        let (line, log) = helper::receive_line(&theirs, Duration::from_secs(20)).unwrap();
        // As the helper does: its server waits for as long as the PC sends nothing.
        let _ = theirs.set_read_timeout(None);
        serve_on(theirs, &line, Arc::new(Says::new(log)), approved, open)
    });
    (ours, helper)
}

/// A helper that has `device` approved for whoever asks, and holds it.
fn helper_holding(device: &FakeDevice) -> (UnixStream, JoinHandle<i32>) {
    let held = device.clone();
    helper_with(|_, _| true, move |_| Ok((Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>, there)))
}

/// The device at `busid` as Nightjar has it from the helper at the other end of `ours`.
fn taken(busid: &str, class: u8, ours: UnixStream) -> Arc<Root> {
    open_with(busid, IDS, class, me(), || Ok(ours)).unwrap_or_else(|why| panic!("{why:?}"))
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
    let (ours, helper) = helper_holding(&device);
    let root = taken("1-4", 0xff, ours);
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
    assert_eq!(helper.join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
}

#[test]
fn closing_the_device_ends_the_helper() {
    let device = FakeDevice::new("1-4");
    let (ours, helper) = helper_holding(&device);
    let root = taken("1-4", 3, ours);
    assert!(root.release(true));
    assert_eq!(helper.join().unwrap(), 0);
    assert_eq!(device.closes(), 1);
    assert!(!root.release(true), "given back once");
    // macOS brings the device up again now: the automatic attach waits before it looks.
    assert!(coming_back());
}

#[test]
fn a_device_the_helper_has_counts_as_held_until_it_is_given_back() {
    let has = |busid: &str| held().iter().any(|at| at == busid);
    let device = FakeDevice::new("1-9");
    let (ours, helper) = helper_holding(&device);
    assert!(!has("1-9"));
    // macOS hands no other program a device the helper has, so libusb, in Nightjar, lists none
    // of it from here on: the list of devices takes it from macOS's registry instead.
    let root = taken("1-9", 3, ours);
    assert!(has("1-9"));
    assert!(root.release(true));
    assert!(!has("1-9"));
    assert_eq!(helper.join().unwrap(), 0);
    // One the helper did not take is not held, and neither is one whose helper ended by itself.
    let (ours, helper) = helper_with(|_, _| true, move |_| -> Opened { Err(rusb::Error::Busy) });
    assert!(open_with("1-9", IDS, 3, me(), || Ok(ours)).is_err());
    assert_eq!(helper.join().unwrap(), EXIT_REFUSED);
    assert!(!has("1-9"));
}

#[test]
fn a_helper_asked_again_for_a_device_keeps_it_when_the_one_before_ends() {
    // The first asking's helper ends after the second has the device: the device stays held.
    let first = hold_begins("1-8");
    let second = hold_begins("1-8");
    hold_ends(first);
    assert!(held().iter().any(|at| at == "1-8"));
    hold_ends(second);
    assert!(!held().iter().any(|at| at == "1-8"));
}

#[test]
fn a_device_unplugged_while_the_helper_has_it_ends_its_attachment() {
    let (device, plugged, looked) = (FakeDevice::new("7-7"), Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
    let (held, there, seen) = (device.clone(), plugged.clone(), looked.clone());
    // The helper watches its device, says when it is unplugged and closes its connection.
    let (ours, helper) = helper_with(|_, _| true, move |_| {
        let plugged = move || {
            let there = there.load(Ordering::SeqCst);
            seen.fetch_or(there, Ordering::SeqCst);
            there
        };
        Ok((Arc::new(Blocking::new(held)) as Arc<dyn UsbDevice>, plugged))
    });
    let root = taken("7-7", 3, ours);
    let (mut driver, serving) = Driver::serving(root.clone());
    driver.import("7-7");
    // Unplugged, once the helper has seen it plugged in.
    let by = Instant::now() + Duration::from_secs(10);
    while !looked.load(Ordering::SeqCst) {
        assert!(Instant::now() < by, "the helper never looked for its device");
        std::thread::sleep(Duration::from_millis(5));
    }
    plugged.store(false, Ordering::SeqCst);
    // Nobody detached it: the helper ended, and the PC's tunnel closes with it.
    serving.join().unwrap().unwrap();
    assert_eq!(helper.join().unwrap(), 0);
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
    assert!(!super::held().iter().any(|busid| busid == "7-7"), "no helper has it any more");
}

#[test]
fn the_helper_takes_two_missed_looks_at_a_device_it_has_seen_for_unplugged() {
    use std::sync::mpsc;
    // One miss alone is a device being reset; the look after the second says unplugged.
    let (looks, (said, hears)) = (Mutex::new([true, false, true, false, false].into_iter()), mpsc::channel());
    let looked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = looked.clone();
    let watching = watch(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        looks.lock().unwrap().next().unwrap_or(false)
    }, Duration::from_millis(1), WATCH_MISSES, Arc::new(AtomicBool::new(false)), move || said.send(()).unwrap());
    assert_eq!(hears.recv_timeout(Duration::from_secs(10)), Ok(()));
    assert_eq!(looked.load(Ordering::SeqCst), 5);
    watching.unwrap().join().unwrap();
    // A device the helper's list never showed is not one it can miss; setting stop exits cleanly.
    let (said, hears) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let watching = watch(|| false, Duration::from_millis(20), WATCH_MISSES, Arc::clone(&stop), move || said.send(()).unwrap());
    assert_eq!(hears.recv_timeout(Duration::from_millis(100)), Err(mpsc::RecvTimeoutError::Timeout));
    stop.store(true, Ordering::Release);
    watching.unwrap().join().unwrap();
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
fn the_prompt_explains_automatic_attach_and_account_wide_model_access() {
    let why = trf("Nightjar wants to forward {} to the PC. macOS is using it, and only an administrator can take a device from macOS. macOS gets it back when you detach it or the stream ends.", &[&"Thrustmaster T.16000M"]);
    let once = tr("Approval installs Nightjar’s USB helper if needed. Any app running under your account can then access devices of this model without another prompt.");
    let by_hand = prompt("Thrustmaster T.16000M", true);
    assert_eq!(by_hand, format!("{why} {once}"));
    let automatic = prompt("Thrustmaster T.16000M", false);
    assert_eq!(automatic, format!("{by_hand} {}", tr("Nightjar asks because this device comes along by itself. Cancel to leave it with macOS.")));
}

#[test]
fn a_request_is_this_versions_and_for_one_device() {
    let request = Request { busid: "1-1.3.2".to_owned(), ids: JOYSTICK };
    assert_eq!(request.line(), format!("{VERSION} hold 1-1.3.2 044f:b10a\n"));
    assert_eq!(Request::parse(&request.line()), Some(request));
    let odd = [
        String::new(),
        format!("{} hold 1-4 044f:b10a", VERSION + 1),
        "hold 1-4 044f:b10a".to_owned(),
        format!("{VERSION} take 1-4 044f:b10a"),
        // No busid, and no vendor and product.
        format!("{VERSION} hold -1 044f:b10a"),
        format!("{VERSION} hold ../../etc 044f:b10a"),
        format!("{VERSION} hold 1-4"),
        format!("{VERSION} hold 1-4 044f"),
        format!("{VERSION} hold 1-4 44f:b10a"),
        format!("{VERSION} hold 1-4 044f:joystick"),
        // Nothing else is asked for with it.
        format!("{VERSION} hold 1-4 044f:b10a /bin/sh"),
    ];
    for line in odd { assert_eq!(Request::parse(&line), None, "{line:?}"); }
}

#[test]
fn an_answer_another_version_wrote_is_a_mismatch() {
    let answers = [Answer::Held, Answer::Refused("busy Resource busy".to_owned()), Answer::Unapproved, Answer::Mismatch];
    for answer in answers { assert_eq!(Answer::parse(&answer.line()), answer); }
    assert_eq!(Answer::Refused("other one\nline".to_owned()).line(), format!("{VERSION} refused other one line\n"));
    for odd in [String::new(), "held".to_owned(), format!("{} held", VERSION + 1), format!("{VERSION} holding"), format!("{VERSION} held it")] {
        assert_eq!(Answer::parse(&odd), Answer::Mismatch, "{odd:?}");
    }
}

#[test]
fn what_the_helper_says_comes_on_the_connection_sent_with_the_request() {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (mut log, sent) = UnixStream::pair().unwrap();
    log.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    helper::send_with_fd(&ours, b"a request\nand what follows it", sent.as_raw_fd()).unwrap();
    drop(sent);
    let (line, came) = helper::receive_line(&theirs, Duration::from_secs(20)).unwrap();
    assert_eq!(line, "a request");
    // Only the helper holds that connection now: what it says ends when it lets go of it.
    let says = Says::new(Some(came.expect("the connection came with the request")));
    says.say("holding it");
    says.say(format_args!("{} devices", 1));
    drop(says);
    let mut said = String::new();
    log.read_to_string(&mut said).unwrap();
    assert_eq!(said, format!("{SAYS} holding it\n{SAYS} 1 devices\n"));
    // Nothing of what follows the line was taken with it, and a line that never ends is none.
    drop(ours);
    assert_eq!(helper::receive_line(&theirs, Duration::from_secs(20)).map(|(line, _)| line).map_err(|e| e.kind()), Err(std::io::ErrorKind::UnexpectedEof));
    // A helper nobody sent a connection says what it says to nobody.
    Says::new(None).say("nothing");
}

/// Sends one byte on `stream` with `count` descriptors attached, as nothing of Nightjar's does.
fn send_with_descriptors(stream: &UnixStream, count: usize) {
    let (descriptors, mut byte, mut control) = (vec![stream.as_raw_fd(); count], *b"1", vec![0u64; 64]);
    let bytes = (count * size_of::<i32>()) as u32;
    // SAFETY: the message's one header and its `count` descriptors are within `control`, which
    // has room for them, and sendmsg reads what the message points to while all of it lives.
    unsafe {
        assert!(libc::CMSG_SPACE(bytes) as usize <= size_of_val(control.as_slice()));
        let mut data = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: byte.len() };
        let mut message: libc::msghdr = std::mem::zeroed();
        (message.msg_iov, message.msg_iovlen) = (&mut data, 1);
        (message.msg_control, message.msg_controllen) = (control.as_mut_ptr().cast(), libc::CMSG_SPACE(bytes));
        let header = libc::CMSG_FIRSTHDR(&message);
        ((*header).cmsg_level, (*header).cmsg_type, (*header).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(bytes));
        std::ptr::copy_nonoverlapping(descriptors.as_ptr().cast::<u8>(), libc::CMSG_DATA(header), bytes as usize);
        assert_eq!(libc::sendmsg(stream.as_raw_fd(), &message, 0), 1);
    }
}

#[test]
fn a_request_with_more_than_its_one_connection_is_none() {
    // Two fit where the helper has room for what comes with a request; six and a hundred do
    // not, and macOS then still says how many were sent: none is read from past that room.
    for count in [2, 6, 100] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        send_with_descriptors(&ours, count);
        (&ours).write_all(b" hold 1-4 044f:b10a\n").unwrap();
        let read = helper::receive_line(&theirs, Duration::from_secs(20)).map(|(line, _)| line).map_err(|e| e.kind());
        assert_eq!(read, Err(std::io::ErrorKind::InvalidData), "{count} descriptors");
    }
    // One is what a request carries, and none is a helper that says nothing.
    for count in [0, 1] {
        let (ours, theirs) = UnixStream::pair().unwrap();
        send_with_descriptors(&ours, count);
        (&ours).write_all(b" hold 1-4 044f:b10a\n").unwrap();
        let (line, came) = helper::receive_line(&theirs, Duration::from_secs(20)).unwrap();
        assert_eq!((line.as_str(), came.is_some()), ("1 hold 1-4 044f:b10a", count == 1));
    }
}

#[test]
fn a_request_has_its_time_as_a_whole_however_slowly_it_comes() {
    // A byte every 50 ms for two seconds, each well within the time a whole request has.
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    let slow = std::thread::spawn(move || {
        for _ in 0..40 {
            if ours.write_all(b"1").is_err() { return; }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let started = Instant::now();
    let read = helper::receive_line(&theirs, Duration::from_millis(300)).map(|(line, _)| line).map_err(|e| e.kind());
    assert!(matches!(read, Err(std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)), "{read:?}");
    assert!(started.elapsed() < Duration::from_millis(1500), "{:?}", started.elapsed());
    drop(theirs);
    slow.join().unwrap();
    // A line longer than any request is none either.
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    ours.write_all(&[b'1'; 1024]).unwrap();
    assert_eq!(helper::receive_line(&theirs, Duration::from_secs(20)).map(|(line, _)| line).map_err(|e| e.kind()), Err(std::io::ErrorKind::InvalidData));
}

#[test]
fn what_serving_the_device_prints_reaches_nightjar_and_goes_on_without_it() {
    let (log, sent) = UnixStream::pair().unwrap();
    log.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let says = Arc::new(Says::new(Some(sent.into())));
    // What stands for the helper's stderr here, which the test's own is not to be.
    let mut printed = std::fs::File::open("/dev/null").unwrap();
    let printing = helper::print_through(Arc::clone(&says), printed.as_raw_fd()).unwrap();
    printed.write_all(b"nightjar: USB 1-4: claimed interface 0\n").unwrap();
    let (mut log, mut line) = (BufReader::new(log), String::new());
    log.read_line(&mut line).unwrap();
    assert_eq!(line, "nightjar: USB 1-4: claimed interface 0\n");
    // Nightjar quit: the helper gives the device back, and what that prints goes nowhere
    // without failing, however much it is. `eprintln!` panics when printing fails.
    drop(log);
    for _ in 0..4096 { printed.write_all(b"nightjar: USB 1-4: released an interface, and says so at some length\n").unwrap(); }
    says.say("still here");
    // Its stderr closed, the thread that read it ends.
    drop(printed);
    printing.join().unwrap();
}

#[test]
fn a_device_no_administrator_approved_is_not_taken() {
    let asked = Arc::new(Mutex::new(None));
    let noted = asked.clone();
    let (ours, helper) = helper_with(
        move |uid, ids| {
            *noted.lock().unwrap() = Some((uid, ids));
            false
        },
        |_| -> Opened { panic!("opened a device nobody approved") },
    );
    let refused = open_with("1-4", IDS, 3, me(), || Ok(ours));
    assert_eq!(refused.err(), Some(Refused::Needs(Needs::Approval)));
    assert_eq!(helper.join().unwrap(), EXIT_REFUSED);
    // The approval is looked up for the user who connected, and for the device asked for.
    assert_eq!(*asked.lock().unwrap(), Some((me(), IDS)));
}

#[test]
fn no_helper_or_one_of_another_version_needs_this_nightjars_installed() {
    // Nothing listens: none is installed.
    let none = open_with("1-4", IDS, 3, me(), || Err(std::io::ErrorKind::NotFound.into()));
    assert_eq!(none.err(), Some(Refused::Needs(Needs::Helper)));
    // launchd took the connection and what it started ended without a word.
    let (ours, theirs) = UnixStream::pair().unwrap();
    drop(theirs);
    assert_eq!(open_with("1-4", IDS, 3, me(), || Ok(ours)).err(), Some(Refused::Needs(Needs::Helper)));
    // A helper of a version to come answers in its own words.
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let newer = std::thread::spawn(move || {
        let (line, _) = helper::receive_line(&theirs, Duration::from_secs(20)).unwrap();
        theirs.write_all(format!("{} held\n", VERSION + 1).as_bytes()).unwrap();
        line
    });
    assert_eq!(open_with("1-4", IDS, 3, me(), || Ok(ours)).err(), Some(Refused::Needs(Needs::Helper)));
    assert_eq!(newer.join().unwrap(), format!("{VERSION} hold 1-4 {}", helper::ids_text(IDS)));
    // And this version's helper, asked as another version asks, touches no device.
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let line = format!("{} hold 1-4 {}", VERSION + 1, helper::ids_text(IDS));
    let code = serve_on(theirs, &line, Arc::new(Says::new(None)), |_, _| true, |_| -> Opened { panic!("opened a device for another version") });
    assert_eq!(code, EXIT_USAGE);
    let mut answer = String::new();
    ours.read_to_string(&mut answer).unwrap();
    assert_eq!(Answer::parse(&answer), Answer::Mismatch);
}

#[test]
fn only_a_helper_that_runs_as_the_system_is_asked() {
    // Whoever listens on the helper's socket is not root (here: not the user the helper is to
    // run as): nothing is sent to it.
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let turned_away = open_with("1-4", IDS, 3, me() + 1, || Ok(ours));
    assert_eq!(turned_away.err(), Some(Refused::Failed(trf("The device could not be opened: {}", &[&"the helper's socket is not the system's"]))));
    assert_eq!(theirs.read(&mut [0; 8]).unwrap(), 0);
}

#[test]
fn a_helper_that_cannot_take_the_device_says_why() {
    let cases = [
        (rusb::Error::NoDevice, tr("The device was unplugged.").to_owned()),
        (rusb::Error::Busy, tr("Another driver or program holds the device.").to_owned()),
        (rusb::Error::Access, trf("The device could not be taken from macOS: {}.", &[&rusb::Error::Access])),
        // A hub, which the helper never takes.
        (rusb::Error::NotSupported, trf("The device could not be taken from macOS: {}.", &[&rusb::Error::NotSupported])),
    ];
    for (error, expected) in cases {
        let (ours, helper) = helper_with(|_, _| true, move |_| -> Opened { Err(error) });
        assert_eq!(open_with("1-4", IDS, 3, me(), || Ok(ours)).err(), Some(Refused::Failed(expected)));
        assert_eq!(helper.join().unwrap(), EXIT_REFUSED);
    }
}

#[test]
fn a_helper_that_holds_another_device_is_not_served() {
    // Different busid: helper's USB/IP server refuses OP_REP_IMPORT with nonzero status.
    let (ours, helper) = helper_holding(&FakeDevice::new("1-5"));
    let refused = open_with("1-4", IDS, 3, me(), || Ok(ours));
    assert_eq!(refused.err(), Some(Refused::Failed(trf("The device could not be opened: {}", &[&"USB/IP import refused (status 1)"]))));
    assert_eq!(helper.join().unwrap(), EXIT_BROKE);

    // Same busid but mismatched vendor/product ids: helper's device is rejected after import.
    let (ours, helper) = helper_holding(&FakeDevice::new("1-4"));
    let other_ids = open_with("1-4", (fake::VENDOR ^ 1, fake::PRODUCT), 3, me(), || Ok(ours));
    assert_eq!(other_ids.err(), Some(Refused::Failed(trf("The device could not be opened: {}", &[&"the helper holds another device"]))));
    assert_eq!(helper.join().unwrap(), 0);
}

#[test]
fn an_approved_device_is_taken_without_a_prompt() {
    let asked = crate::usb::password_failures();
    let device = FakeDevice::new("1-4");
    let (ours, helper) = helper_holding(&device);
    let ours = std::cell::Cell::new(Some(ours));
    let root = open_asking(|| open_with("1-4", IDS, 3, me(), || Ok(ours.take().unwrap())), |_| panic!("asked for a password"));
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(crate::usb::password_failures(), asked, "nothing was asked, so nothing counts");
    assert!(root.release(true));
    assert_eq!(helper.join().unwrap(), 0);
}

#[test]
fn a_prompt_allows_the_device_and_counts_so_that_a_later_failure_leaves_it_alone() {
    // No helper yet: the password installs it, and it then has the device. What fails after
    // this (the PC refusing the request) must not have the automatic attach ask again.
    let asked = crate::usb::password_failures();
    let device = FakeDevice::new("1-4");
    let (ours, helper) = helper_holding(&device);
    let (installed, needed) = (std::cell::Cell::new(Some(ours)), std::cell::Cell::new(None));
    let take = || open_with("1-4", IDS, 3, me(), || if needed.get().is_some() { Ok(installed.take().unwrap()) } else { Err(std::io::ErrorKind::NotFound.into()) });
    let root = open_asking(take, |needs| {
        needed.set(Some(needs));
        Ok(())
    });
    let root = root.unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(needed.get(), Some(Needs::Helper));
    assert_eq!(crate::usb::password_failures(), asked + 1);
    assert!(root.release(true));
    assert_eq!(helper.join().unwrap(), 0);
}

#[test]
fn a_helper_switched_off_in_login_items_is_left_off_and_nothing_is_asked() {
    // No helper answers. Switched off, that is what failed, and the user reads where to allow
    // it; else an administrator installs it.
    assert_eq!(standing(Refused::Needs(Needs::Helper), || true), Refused::Failed(not_started()));
    assert_eq!(standing(Refused::Needs(Needs::Helper), || false), Refused::Needs(Needs::Helper));
    // A helper that answers is not switched off, whatever it answers: nothing is looked up.
    let unasked = || -> bool { panic!("looked up") };
    assert_eq!(standing(Refused::Needs(Needs::Approval), unasked), Refused::Needs(Needs::Approval));
    assert_eq!(standing(Refused::Failed("busy".to_owned()), unasked), Refused::Failed("busy".to_owned()));
    // Nothing is asked: the prompt would count, and no password is involved.
    let asked = crate::usb::password_failures();
    let take = || Err(standing(Refused::Needs(Needs::Helper), || true));
    let refused = open_asking(take, |_| panic!("asked for a password")).map(|_| ()).unwrap_err();
    assert_eq!((refused, crate::usb::password_failures()), (not_started(), asked));
    // macOS is asked about a job it has never had, which is no item anybody switched off.
    let nobodys = Path::new("/Library/LaunchDaemons/io.github.ramazankara.nightjar.no-such-helper.plist");
    assert!(background_item_status(nobodys).is_some_and(|status| status != REQUIRES_APPROVAL));
}

#[test]
fn two_attaches_at_once_ask_for_the_password_once() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    // Neither finds a helper. The first one's prompt installs it; the second waited for that
    // prompt, finds the helper there and asks for nothing. "taken" stands for the device.
    let (installed, prompts) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    let attach = |found_none: Option<mpsc::Sender<()>>, up: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>| {
        let (installed, prompts) = (installed.clone(), prompts.clone());
        std::thread::spawn(move || {
            let take = || {
                if installed.load(Ordering::SeqCst) { return Err(Refused::Failed("taken".to_owned())); }
                if let Some(found_none) = &found_none { found_none.send(()).unwrap(); }
                Err(Refused::Needs(Needs::Helper))
            };
            let held = open_asking(take, |_| {
                prompts.fetch_add(1, Ordering::SeqCst);
                // The prompt is up until the other attach has found no helper either, and for
                // the moment that one takes to come and wait.
                if let Some((is_up, other_found_none)) = &up {
                    is_up.send(()).unwrap();
                    other_found_none.recv_timeout(Duration::from_secs(10)).unwrap();
                    std::thread::sleep(Duration::from_millis(500));
                }
                installed.store(true, Ordering::SeqCst);
                Ok(())
            });
            held.map(|_| ()).unwrap_err()
        })
    };
    let ((is_up, hears_up), (found_none, hears_none)) = (mpsc::channel(), mpsc::channel());
    let first = attach(None, Some((is_up, hears_none)));
    hears_up.recv_timeout(Duration::from_secs(10)).unwrap();
    let second = attach(Some(found_none), None);
    assert_eq!((first.join().unwrap(), second.join().unwrap()), ("taken".to_owned(), "taken".to_owned()));
    assert_eq!(prompts.load(Ordering::SeqCst), 1);
}

#[test]
fn a_prompt_that_was_cancelled_or_changed_nothing_says_so() {
    let unapproved = || {
        let (ours, helper) = helper_with(|_, _| false, |_| -> Opened { Err(rusb::Error::Other) });
        let refused = open_with("1-4", IDS, 3, me(), || Ok(ours));
        assert_eq!(helper.join().unwrap(), EXIT_REFUSED);
        refused
    };
    let failures = crate::usb::password_failures();
    let cancelled = open_asking(unapproved, |needs| {
        assert_eq!(needs, Needs::Approval);
        Err(prompt_failed())
    });
    assert_eq!(cancelled.err(), Some(prompt_failed()));
    assert_eq!(crate::usb::password_failures(), failures + 1, "the automatic attach leaves it alone");
    // The password went through and the helper still does not take the device.
    let stuck = open_asking(unapproved, |_| Ok(()));
    assert_eq!(stuck.err(), Some(tr("The USB helper is installed, but macOS doesn’t start it. Allow it under Login Items in System Settings > General, then try again.").to_owned()));
}

#[test]
fn a_cancelled_prompt_is_a_password_that_did_not_go_through() {
    assert_eq!(answered(ends(1, CANCELLED), &|| true), Err(prompt_failed()));
    // A wrong password, three times.
    let wrong = answered(ends(1, "0:112: execution error: The administrator user name or password was incorrect. (-60005)"), &|| true);
    assert_eq!(wrong, Err(prompt_failed()));
    assert_eq!(answered(ends(0, ""), &|| true), Ok(()));
}

#[test]
fn a_prompt_that_is_up_goes_away_when_the_stream_ends() {
    // Nobody answers this prompt, and the stream ends a few looks later.
    let looks = std::cell::Cell::new(0);
    let wanted = || {
        looks.set(looks.get() + 1);
        looks.get() < 4
    };
    let up = Command::new("/bin/sleep").arg("600").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let prompt = up.id() as libc::pid_t;
    assert_eq!(answered(Ok(up), &wanted), Err(tr("The stream ended.").to_owned()));
    // The prompt was ended, not left up for a password nothing waits for.
    let gone = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the process is there.
    while unsafe { libc::kill(prompt, 0) } == 0 {
        assert!(Instant::now() < gone, "the prompt is still up");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_helper_that_failed_behind_the_prompt_says_why() {
    // The helper's own last words, as `osascript` passes them on with its exit code.
    let said = format!("0:112: execution error: {SAYS} /Library/PrivilegedHelperTools/x could not be written: Read-only file system (os error 30) (1)");
    assert_eq!(answered(ends(1, &said), &|| true), Err(trf("The USB helper could not be started: {}", &[&"/Library/PrivilegedHelperTools/x could not be written: Read-only file system (os error 30) (1)"])));
    // Installed, and launchd would not take it: macOS was told not to run it.
    let refused = format!("0:112: execution error: {SAYS} {}: Bootstrap failed: 5: Input/output error (1)", helper::NOT_LOADED);
    assert_eq!(answered(ends(1, &refused), &|| true), Err(not_started()));
    // What the shell says of a helper it could not run reads as the helper's own words would.
    let gone = answered(ends(1, "7:104: execution error: sh: /private/tmp/n/nightjar-usb-helper: No such file or directory (127)"), &|| true);
    assert_eq!(gone, Err(trf("The USB helper could not be started: {}", &[&"No such file or directory (127)"])));
    // Anything else `osascript` says is shown as it said it.
    let odd = answered(ends(1, "7:104: execution error: sh: line 0: exec: cannot execute: Operation not permitted (126)"), &|| true);
    assert_eq!(odd, Err(trf("The USB helper could not be started: {}", &[&"sh: line 0: exec: cannot execute: Operation not permitted (126)"])));
    let missing = answered(Err(std::io::ErrorKind::NotFound.into()), &|| true);
    assert_eq!(missing, Err(trf("The USB helper could not be started: {}", &[&std::io::Error::from(std::io::ErrorKind::NotFound)])));
}

#[test]
fn the_command_line_is_one_word_per_argument_to_sh() {
    assert_eq!(
        command_line(Path::new("/private/var/folders/Jo's/T/nightjar-usb-1/nightjar-usb-helper"), "install 501 044f:b10a").unwrap(),
        r"exec '/private/var/folders/Jo'\''s/T/nightjar-usb-1/nightjar-usb-helper' install 501 044f:b10a",
    );
    let text = "Jo's \"Nightjar\" $HOME `id` \\ ;";
    let printed = Command::new("/bin/sh").arg("-c").arg(format!("printf %s {}", quoted(text))).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&printed.stdout), text);
}

#[test]
fn the_helper_the_prompt_runs_is_a_copy_only_the_user_can_reach() {
    let scratch = Scratch::new("staged");
    let bundled = scratch.0.join(helper::NAME);
    std::fs::write(&bundled, b"#!/bin/sh\nexit 7\n").unwrap();
    let staged = Staged::new(&bundled).unwrap();
    let (dir, program) = (staged.0.clone(), staged.program());
    assert_eq!((mode(&dir), mode(&program)), (0o700, 0o700));
    assert_eq!(program.file_name().unwrap(), helper::NAME);
    assert_eq!(std::fs::read(&program).unwrap(), b"#!/bin/sh\nexit 7\n");
    // It runs as the command line names it.
    let ran = Command::new("/bin/sh").arg("-c").arg(command_line(&program, "install 501 044f:b10a").unwrap()).status().unwrap();
    assert_eq!(ran.code(), Some(7));
    drop(staged);
    assert!(!dir.exists());
    // A Nightjar without its helper beside it says so, and asks for no password.
    assert!(Staged::new(&scratch.0.join("gone")).is_err());
}

#[test]
fn staged_cleanup_defers_on_early_abort_and_reaps_dead_orphans() {
    let scratch = Scratch::new("staged_defer");
    let bundled = scratch.0.join(helper::NAME);
    std::fs::write(&bundled, b"#!/bin/sh\nexit 0\n").unwrap();
    let mut staged = Staged::new(&bundled).unwrap();
    let dir = staged.0.clone();

    let looks = std::cell::Cell::new(0);
    let wanted = || {
        looks.set(looks.get() + 1);
        looks.get() < 3
    };
    let up = Command::new("/bin/sleep").arg("600").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    assert_eq!(answered_inner(Ok(up), &wanted, Some(&mut staged)), Err(tr("The stream ended.").to_owned()));
    drop(staged);
    assert!(dir.exists(), "deferred staged directory must remain briefly after early cancel");

    reap_abandoned(Duration::ZERO);
    assert!(!dir.exists(), "abandoned staged directory must be reaped once grace elapses");

    // Orphan reaper only removes `nightjar-usb-<dead_pid>-<nanos>-<seq>`, never live PIDs or tests.
    let orphan_root = scratch.0.join("temp_root");
    std::fs::DirBuilder::new().mode(0o700).create(&orphan_root).unwrap();
    let dead_dir = orphan_root.join("nightjar-usb-999999999-1-2");
    let live_dir = orphan_root.join(format!("nightjar-usb-{}-1-3", std::process::id()));
    let non_matching = orphan_root.join("nightjar-usb-test-123");
    for d in [&dead_dir, &live_dir, &non_matching] {
        std::fs::DirBuilder::new().mode(0o700).create(d).unwrap();
    }
    reap_orphan_staged_dirs(&orphan_root, Duration::ZERO);
    assert!(!dead_dir.exists(), "dead-pid staged orphan must be reaped");
    assert!(live_dir.exists(), "live-pid staged directory must not be reaped");
    assert!(non_matching.exists(), "unrelated temp directory must not be reaped");
}

#[test]
fn installing_writes_the_helper_what_tells_launchd_of_it_and_the_first_approval() {
    let scratch = Scratch::new("install");
    let layout = Layout::under(&scratch.0);
    assert!(!layout.installed());
    let program = scratch.0.join("bundled");
    std::fs::write(&program, b"#!/bin/sh\n").unwrap();
    layout.install(&program, 501, JOYSTICK).unwrap();
    assert!(layout.installed());
    assert!(layout.trusted_helper());
    let (helper, plist, approved) = (scratch.at(helper::INSTALLED), scratch.at(helper::PLIST), scratch.at(helper::APPROVED));
    assert_eq!((std::fs::read(&helper).unwrap(), mode(&helper)), (b"#!/bin/sh\n".to_vec(), 0o755));
    assert_eq!((std::fs::read_to_string(&plist).unwrap(), mode(&plist)), (layout.plist(), 0o644));
    assert_eq!(mode(&approved), 0o644);
    // Nothing is left of how they were written.
    for file in [&helper, &plist, &approved] {
        let beside: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(beside, [file.file_name().unwrap()]);
    }
    // The device is approved for that user, and for nobody and nothing else.
    assert!(layout.allows(501, JOYSTICK));
    assert!(!layout.allows(502, JOYSTICK));
    assert!(!layout.allows(501, GAMEPAD));
    // A later prompt approves another; one that is approved already is listed once.
    layout.approve(501, GAMEPAD).unwrap();
    layout.approve(501, JOYSTICK).unwrap();
    assert_eq!(layout.approved(), [(501, JOYSTICK), (501, GAMEPAD)]);
    assert_eq!(std::fs::read_to_string(&approved).unwrap().lines().filter(|line| !line.starts_with('#')).collect::<Vec<_>>(), ["501 044f:b10a", "501 046d:c21d"]);
    // A newer Nightjar's helper takes the old one's place and keeps what was approved. It is
    // another file, which leaves a helper that runs the old one to it, and launchd has the
    // property list already: that is not written again, and launchd not told again, which
    // would end a helper that holds a device.
    let file = |path: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(path).unwrap());
    let (helper_was, plist_was) = (file(&helper), file(&plist));
    std::fs::write(&program, b"#!/bin/sh\n# newer\n").unwrap();
    layout.install(&program, 501, JOYSTICK).unwrap();
    assert_eq!(std::fs::read(&helper).unwrap(), b"#!/bin/sh\n# newer\n");
    assert_eq!(layout.approved(), [(501, JOYSTICK), (501, GAMEPAD)]);
    assert_ne!(file(&helper), helper_was);
    assert_eq!(file(&plist), plist_was);
    // A property list that says something else is written anew.
    std::fs::write(&plist, "<plist/>").unwrap();
    layout.install(&program, 501, JOYSTICK).unwrap();
    assert_eq!(std::fs::read_to_string(&plist).unwrap(), layout.plist());

    layout.remove().unwrap();
    assert!(!layout.installed());
    assert!(layout.approved().is_empty());
    assert!(!approved.parent().unwrap().exists(), "the approvals' directory goes with them");
    layout.remove().unwrap();
}

#[test]
fn approvals_anyone_else_could_have_written_do_not_count() {
    let scratch = Scratch::new("approvals");
    let layout = Layout::under(&scratch.0);
    let list = scratch.at(helper::APPROVED);
    let directory = list.parent().unwrap();
    layout.approve(501, JOYSTICK).unwrap();
    assert!(layout.allows(501, JOYSTICK));
    // Lines that are no approval are none.
    std::fs::write(&list, "# 501 046d:c21d\n501 044f:b10a\n\n501 46d:c21d\nroot 046d:c21d\n501 046d:c21d more\n").unwrap();
    assert_eq!(layout.approved(), [(501, JOYSTICK)]);
    // Others can write the list.
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o646)).unwrap();
    assert!(layout.approved().is_empty());
    // The next approval behind the prompt starts it over.
    layout.approve(501, GAMEPAD).unwrap();
    assert_eq!((layout.approved(), mode(&list)), (vec![(501, GAMEPAD)], 0o644));
    // Others can replace the list: its directory is theirs to write.
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o775)).unwrap();
    assert!(layout.approved().is_empty());
    assert!(layout.approve(501, JOYSTICK).is_err());
    assert_eq!(mode(directory), 0o775);
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(layout.approved(), [(501, GAMEPAD)]);
    // A link in the list's place is followed nowhere.
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::rename(&list, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &list).unwrap();
    assert!(layout.approved().is_empty());
    layout.approve(501, JOYSTICK).unwrap();
    assert_eq!(layout.approved(), [(501, JOYSTICK)]);
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap().lines().last(), Some("501 046d:c21d"), "what the link named is left as it was");
    // A hard link is also replaced rather than appended to.
    std::fs::remove_file(&list).unwrap();
    std::fs::hard_link(&elsewhere, &list).unwrap();
    assert!(layout.approved().is_empty());
    layout.approve(501, JOYSTICK).unwrap();
    assert_eq!(layout.approved(), [(501, JOYSTICK)]);
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap().lines().last(), Some("501 046d:c21d"));
}

#[test]
fn a_linked_approval_directory_is_never_changed_or_removed() {
    let scratch = Scratch::new("linked-directory");
    let layout = Layout::under(&scratch.0);
    let list = scratch.at(helper::APPROVED);
    let directory = list.parent().unwrap();
    layout.approve(501, JOYSTICK).unwrap();
    assert!(layout.installed(), "leftover approvals can still be removed");
    let original = scratch.0.join("original");
    std::fs::rename(directory, &original).unwrap();
    std::os::unix::fs::symlink(&original, directory).unwrap();
    let saved = std::fs::read(&list).unwrap();
    assert!(layout.approved().is_empty());
    assert!(layout.approve(501, GAMEPAD).is_err());
    assert!(layout.remove().is_err());
    assert_eq!(std::fs::read(&list).unwrap(), saved);
}

#[test]
fn an_untrusted_installed_copy_is_not_run_to_remove_itself() {
    let scratch = Scratch::new("untrusted-helper");
    let layout = Layout::under(&scratch.0);
    let helper = scratch.at(helper::INSTALLED);
    let elsewhere = scratch.0.join("elsewhere");
    std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
    std::fs::write(&elsewhere, b"unrelated").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &helper).unwrap();
    assert!(layout.installed());
    assert!(!layout.trusted_helper());
    layout.remove().unwrap();
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"unrelated");
}

#[test]
fn launchd_is_told_to_start_the_installed_helper_for_each_connection_to_its_socket() {
    let plist = Layout::system().plist();
    let scratch = Scratch::new("plist");
    let file = scratch.0.join("helper.plist");
    std::fs::write(&file, &plist).unwrap();
    let read = |key: &str| {
        let printed = Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(&file).output().unwrap();
        assert!(printed.status.success(), "{key}: {}", String::from_utf8_lossy(&printed.stderr));
        String::from_utf8_lossy(&printed.stdout).trim().to_owned()
    };
    assert_eq!(read("Label"), helper::LABEL);
    assert_eq!((read("ProgramArguments.0"), read("ProgramArguments.1")), (helper::INSTALLED.to_owned(), "serve".to_owned()));
    assert_eq!(read("Sockets.Listeners.SockPathName"), helper::SOCKET);
    // Any user may connect; the helper looks up who did.
    assert_eq!(read("Sockets.Listeners.SockPathMode"), 0o666.to_string());
    assert_eq!(read("inetdCompatibility.Wait"), "false");
    // Nothing starts it but a connection.
    for absent in ["RunAtLoad", "KeepAlive", "Program"] {
        assert!(!Command::new("/usr/bin/plutil").args(["-extract", absent, "raw", "-o", "-"]).arg(&file).output().unwrap().status.success(), "{absent}");
    }
    // The file is the label's, where launchd looks for it.
    assert_eq!(Path::new(helper::PLIST).file_name().unwrap().to_str(), Some(format!("{}.plist", helper::LABEL).as_str()));
    assert!(helper::SOCKET.len() < 104, "a Unix socket's path");
}

#[test]
fn the_helper_installs_and_approves_only_as_root_and_only_what_it_is_told() {
    let args = |args: &[&str]| args.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
    for odd in [&[][..], &["hold"], &["install"], &["install", "501"], &["install", "jo", "044f:b10a"], &["install", "501", "044f"], &["approve", "501", "044f:b10a", "more"], &["remove", "all"], &["serve", "1-4"]] {
        assert_eq!(helper::main(args(odd)), EXIT_USAGE, "{odd:?}");
    }
    // Run by hand, its stdin is no connection from launchd.
    if me() != 0 {
        // As any user: nothing of the system's is written.
        assert_eq!(helper::main(args(&["approve", "501", "044f:b10a"])), EXIT_REFUSED);
        assert_eq!(helper::main(args(&["install", "501", "044f:b10a"])), EXIT_REFUSED);
        assert_eq!(helper::main(args(&["remove"])), EXIT_REFUSED);
    }
}

/// libusb's answer to opening `local` as the user, without the helper: what it refuses with.
fn refused_without_root(local: &crate::usb::Local) -> Option<rusb::Error> {
    use rusb::UsbContext;
    let devices = rusb::Context::new().and_then(|context| context.devices()).unwrap();
    let device = nightjar_desktop_usb::plugged_in(&devices, &local.busid, local.vid, local.pid)?;
    nightjar_desktop_usb::libusb::open_device(&device, &local.busid, local.vid, local.pid, None).err()
}

/// What a session on the Mac checks before forwarding a device macOS keeps for a driver. Plug
/// the device in, build the helper (`cargo build -p nightjar-desktop-usb`), and run this with
/// `--run-ignored only --no-capture`, with `NIGHTJAR_USB_PROBE=<vid:pid>` naming the device and
/// `NIGHTJAR_USB_HELPER=<path to the built nightjar-usb-helper>`. The first run for a device
/// asks for an administrator's password, which installs the helper on this Mac and approves the
/// device; a later run asks for nothing. The device is then enumerated as Windows and its HID
/// driver do and its first interrupt IN endpoint read for `NIGHTJAR_USB_PROBE_SECONDS` (5 by
/// default), so move or press something on it. Then the port is reset, as the PC's driver does
/// to recover a device, and the device read again. At the end macOS's driver must have the
/// device again. The helper stays installed: Nightjar's stream controls remove it.
#[test]
#[ignore = "needs a USB device macOS keeps, plugged in, and an administrator's password the first time"]
fn a_device_macos_keeps_attaches_through_the_installed_helper() {
    let probe = std::env::var("NIGHTJAR_USB_PROBE").expect("NIGHTJAR_USB_PROBE names the device as vid:pid");
    assert!(std::env::var_os("NIGHTJAR_USB_HELPER").is_some(), "NIGHTJAR_USB_HELPER is the built nightjar-usb-helper");
    let seconds = std::env::var("NIGHTJAR_USB_PROBE_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
    let local = crate::usb::list().unwrap().into_iter().find(|local| crate::usb::auto_key(local.vid, local.pid) == probe.to_ascii_lowercase());
    let local = local.unwrap_or_else(|| panic!("{probe} is not plugged in"));
    let refused = refused_without_root(&local);
    println!("{} {probe} {}: libusb without root: {refused:?}", local.busid, local.name);
    println!("  the helper in Login Items: status {:?}, switched off: {}", background_item_status(Path::new(helper::PLIST)), switched_off());
    assert_eq!(refused, Some(rusb::Error::Access), "macOS does not keep this device from libusb: it needs no password");

    let asked = crate::usb::password_failures();
    let opened = crate::usb::open(&local, true, &|| true).unwrap_or_else(|why| panic!("{why}"));
    println!("  the helper has it; a password was {}", if crate::usb::password_failures() == asked { "not asked for" } else { "asked for" });
    // macOS hands Nightjar no handle to the device now, so libusb leaves it out: the list of
    // devices has it from macOS's registry, for its row and for the automatic attach.
    let libusb_lists = {
        use rusb::UsbContext;
        let here = |device: rusb::Device<rusb::Context>| crate::usb::busid(device.bus_number(), &device.port_numbers().unwrap_or_default()) == local.busid;
        rusb::Context::new().and_then(|context| context.devices()).is_ok_and(|devices| devices.iter().any(here))
    };
    let row = crate::usb::list().unwrap().into_iter().find(|listed| listed.busid == local.busid);
    println!("  while the helper has it: libusb lists it: {libusb_lists}; the list of devices: {:?}", row.as_ref().map(|row| &row.name));
    assert_eq!(row.map(|row| (row.vid, row.pid, row.name)), Some((local.vid, local.pid, local.name.clone())), "an attached device keeps its row");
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
        let now = refused_without_root(&local);
        if now == Some(rusb::Error::Access) || started.elapsed() > Duration::from_secs(15) { break now; }
        std::thread::sleep(Duration::from_millis(250));
    };
    println!("  {:?} after the detach, libusb without root: {back:?}", started.elapsed());
    assert_eq!(back, Some(rusb::Error::Access), "macOS's driver did not take the device back");
}
