//! Tests and shared driver harness for the USB/IP server.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rubylight_protocol::usbip::{self as wire, Base, Header, IsoPacket};

use super::*;
use crate::usb::fake::{self, FakeDevice};
use crate::usb::{Blocking, TcpTunnel};

#[path = "server_tests/backpressure_tests.rs"]
mod backpressure;
#[path = "server_tests/relay_tests.rs"]
mod relay;

/// The host's driver end of a tunnel.
pub(crate) struct Driver {
    stream: TcpStream,
    seqnum: u32,
}

/// A connected tunnel and the driver end of it.
pub(crate) fn pipe() -> (Arc<TcpTunnel>, Driver) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (driver, _) = listener.accept().unwrap();
    driver
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    (
        Arc::new(TcpTunnel::new(client).unwrap()),
        Driver {
            stream: driver,
            seqnum: 0,
        },
    )
}

pub(crate) fn setup(request_type: u8, request: u8, value: u16, length: u16) -> [u8; 8] {
    let (value, length) = (value.to_le_bytes(), length.to_le_bytes());
    [
        request_type,
        request,
        value[0],
        value[1],
        0,
        0,
        length[0],
        length[1],
    ]
}

impl Driver {
    /// Imports `busid`: the device, or the reply's status.
    pub(crate) fn import(&mut self, busid: &str) -> Result<wire::Device, u32> {
        self.stream
            .write_all(&wire::import_request(busid).unwrap())
            .unwrap();
        let mut head = [0; wire::OP_HEADER_BYTES];
        self.stream.read_exact(&mut head).unwrap();
        let head = wire::OpHeader::decode(&head);
        assert_eq!(head.code, wire::OP_REP_IMPORT);
        if head.status != 0 {
            return Err(head.status);
        }
        let mut device = [0; wire::DEVICE_BYTES];
        self.stream.read_exact(&mut device).unwrap();
        Ok(wire::Device::decode(&device).unwrap())
    }

    /// Submits a transfer and returns its seqnum.
    pub(crate) fn submit(
        &mut self,
        ep: u32,
        direction: u32,
        length: u32,
        setup: [u8; 8],
        data: &[u8],
        iso: &[IsoPacket],
    ) -> u32 {
        self.seqnum += 1;
        self.submit_with_seqnum(self.seqnum, ep, direction, length, setup, data, iso);
        self.seqnum
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn submit_with_seqnum(
        &mut self,
        seqnum: u32, ep: u32, direction: u32, length: u32, setup: [u8; 8], data: &[u8], iso: &[IsoPacket],
    ) {
        let header = Header::Submit {
            base: Base {
                seqnum,
                devid: 0x0001_0002,
                direction,
                ep,
            },
            flags: 0,
            length,
            start_frame: 0,
            packets: if iso.is_empty() {
                wire::NOT_ISO
            } else {
                iso.len() as u32
            },
            interval: 1,
            setup,
        };
        let mut message = header.encode().to_vec();
        message.extend_from_slice(data);
        for packet in iso {
            message.extend_from_slice(&packet.encode());
        }
        self.stream.write_all(&message).unwrap();
    }

    pub(crate) fn unlink(&mut self, target: u32) -> u32 {
        self.seqnum += 1;
        let header = Header::Unlink {
            base: Base {
                seqnum: self.seqnum,
                devid: 0x0001_0002,
                direction: 0,
                ep: 0,
            },
            unlink: target,
        };
        self.stream.write_all(&header.encode()).unwrap();
        self.seqnum
    }

    /// The next reply, its IN data and its packet descriptors. `inbound` says whether the
    /// transfer it answers is IN, as the driver knows from the seqnum.
    pub(crate) fn reply(&mut self, inbound: bool) -> (Header, Vec<u8>, Vec<IsoPacket>) {
        let mut head = [0; wire::HEADER_BYTES];
        self.stream.read_exact(&mut head).unwrap();
        let header = Header::decode(&head).unwrap();
        let (data, packets) = match header {
            Header::RetSubmit {
                length, packets, ..
            } => (if inbound { length } else { 0 }, wire::iso_packets(packets)),
            _ => (0, 0),
        };
        let mut body = vec![0; data as usize + packets as usize * wire::ISO_PACKET_BYTES];
        self.stream.read_exact(&mut body).unwrap();
        let iso = wire::iso_descriptors(&body, packets).unwrap().collect();
        body.truncate(data as usize);
        (header, body, iso)
    }

    /// Whether the client closed the tunnel.
    pub(crate) fn closed(&mut self) -> bool {
        let mut byte = [0];
        matches!(self.stream.read(&mut byte), Ok(0) | Err(_))
    }
}

fn status_of(header: &Header) -> (u32, i32) {
    match *header {
        Header::RetSubmit { base, status, .. } | Header::RetUnlink { base, status } => {
            (base.seqnum, status)
        }
        other => panic!("not a reply: {other:?}"),
    }
}

fn serving(device: FakeDevice) -> (Driver, std::thread::JoinHandle<Result<(), ServeError>>) {
    let (tunnel, driver) = pipe();
    let served = std::thread::spawn(move || serve(tunnel, Arc::new(Blocking::new(device))));
    (driver, served)
}

#[test]
fn a_served_device_imports_and_carries_control_bulk_and_interrupt_transfers() {
    let device = FakeDevice::new("1-2");
    let (mut driver, served) = serving(device.clone());
    let described = driver.import("1-2").unwrap();
    assert_eq!(
        (
            described.busid.as_str(),
            described.vendor,
            described.product,
            described.speed
        ),
        ("1-2", fake::VENDOR, fake::PRODUCT, 3)
    );

    let get = driver.submit(0, wire::DIR_IN, 64, setup(0x80, 6, 0x0100, 64), &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (get, 0));
    assert_eq!(data, fake::DEVICE_DESCRIPTOR);
    let set = driver.submit(0, wire::DIR_OUT, 0, setup(0x00, 9, 1, 0), &[], &[]);
    assert_eq!(status_of(&driver.reply(false).0), (set, 0));
    assert_eq!(device.configuration(), 1);
    // A request it does not know stalls.
    let odd = driver.submit(0, wire::DIR_IN, 8, setup(0xc0, 0x77, 0, 8), &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (odd, wire::EPIPE));

    // An interrupt IN waits for a report while bulk goes on beside it.
    let report = driver.submit(fake::INTERRUPT as u32, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let block: Vec<u8> = (0..100_000u32).map(|at| at as u8).collect();
    let out = driver.submit(
        fake::BULK as u32,
        wire::DIR_OUT,
        block.len() as u32,
        [0; 8],
        &block,
        &[],
    );
    let (header, data, _) = driver.reply(false);
    assert_eq!(status_of(&header), (out, 0));
    assert!(data.is_empty());
    assert!(matches!(
        header,
        Header::RetSubmit {
            length: 100_000,
            ..
        }
    ));
    let back = driver.submit(fake::BULK as u32, wire::DIR_IN, 200_000, [0; 8], &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (back, 0));
    assert!(data == block, "the loopback reads back what went out");
    device.push_report(vec![1, 2, 3]);
    let (header, data, _) = driver.reply(true);
    assert_eq!((status_of(&header), data), ((report, 0), vec![1, 2, 3]));

    drop(driver);
    assert!(
        served.join().unwrap().is_ok(),
        "the host closing is a clean end"
    );
    assert_eq!(device.closes(), 1, "and lets go of the device");
}

#[test]
fn an_unlinked_transfer_is_answered_once_and_never_completes() {
    let device = FakeDevice::new("1-2");
    let (mut driver, served) = serving(device.clone());
    driver.import("1-2").unwrap();
    let waiting = driver.submit(fake::INTERRUPT as u32, wire::DIR_IN, 8, [0; 8], &[], &[]);
    // It runs, waiting for a report, when the unlink comes.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while device.seen().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the transfer never ran"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let unlink = driver.unlink(waiting);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    // The report it would have read goes to the next one, and nothing answers the first.
    device.push_report(vec![9]);
    let next = driver.submit(fake::INTERRUPT as u32, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!((status_of(&header), data), ((next, 0), vec![9]));
    // An unlink after the answer cancels nothing.
    let late = driver.unlink(next);
    assert_eq!(status_of(&driver.reply(false).0), (late, 0));
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn isochronous_in_comes_packed_with_its_descriptors_and_failures_keep_them() {
    let device = FakeDevice::new("1-2");
    let (mut driver, served) = serving(device.clone());
    driver.import("1-2").unwrap();
    let asked: Vec<IsoPacket> = (0..3)
        .map(|at| IsoPacket {
            offset: at * 64,
            length: 64,
            actual_length: 0,
            status: 0,
        })
        .collect();
    let iso = driver.submit(
        fake::ISOCHRONOUS as u32,
        wire::DIR_IN,
        192,
        [0; 8],
        &[],
        &asked,
    );
    let (header, data, packets) = driver.reply(true);
    assert_eq!(status_of(&header), (iso, 0));
    assert!(matches!(
        header,
        Header::RetSubmit {
            length: 12,
            packets: 3,
            ..
        }
    ));
    assert_eq!(data, [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2]);
    assert!(packets
        .iter()
        .zip(&asked)
        .all(|(got, asked)| got.offset == asked.offset && got.actual_length == 4));

    device.unplug();
    let gone = driver.submit(
        fake::ISOCHRONOUS as u32,
        wire::DIR_IN,
        192,
        [0; 8],
        &[],
        &asked,
    );
    let (header, data, packets) = driver.reply(true);
    assert_eq!(status_of(&header), (gone, wire::ENODEV));
    assert!(data.is_empty());
    assert_eq!(
        packets.len(),
        3,
        "a failure keeps the packets the driver reads"
    );
    assert!(packets
        .iter()
        .all(|p| p.actual_length == 0 && p.status == wire::ENODEV));
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn another_devices_import_is_refused() {
    let device = FakeDevice::new("1-2");
    let (mut driver, served) = serving(device.clone());
    assert_eq!(driver.import("1-3").err(), Some(1));
    assert!(matches!(
        served.join().unwrap(),
        Err(ServeError::Protocol(_))
    ));
    assert_eq!(device.closes(), 1);
}

/// Answers every transfer with more than it asked for.
struct Greedy;
impl UsbDevice for Greedy {
    fn describe(&self) -> wire::Device {
        wire::Device {
            busid: "1-1".into(),
            ..wire::Device::default()
        }
    }
    fn submit(&self, transfer: Transfer, done: Completion) {
        done.complete(Reply::read(vec![0; transfer.length as usize + 1]));
    }
    fn unlink(&self, _: u32) {}
    fn close(&self) {}
}

#[test]
fn a_reply_that_does_not_fit_its_transfer_closes_the_tunnel() {
    let (tunnel, mut driver) = pipe();
    let served = std::thread::spawn(move || serve(tunnel, Arc::new(Greedy)));
    driver.import("1-1").unwrap();
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert!(
        driver.closed(),
        "nothing that does not fit reaches the driver"
    );
    assert!(matches!(served.join().unwrap(), Err(ServeError::Device(_))));
}

#[test]
fn a_dropped_completion_fails_its_transfer() {
    struct Forgetful;
    impl UsbDevice for Forgetful {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn submit(&self, _: Transfer, done: Completion) {
            drop(done);
        }
        fn unlink(&self, _: u32) {}
        fn close(&self) {}
    }
    let (tunnel, mut driver) = pipe();
    let served = std::thread::spawn(move || serve(tunnel, Arc::new(Forgetful)));
    driver.import("1-1").unwrap();
    let lost = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (lost, wire::ESHUTDOWN));
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn an_unlink_is_answered_only_once_the_device_stopped_the_transfer() {
    /// Keeps every transfer; stopping one takes a while.
    struct Slow {
        kept: Mutex<Vec<Completion>>,
        stopped: AtomicBool,
    }
    impl UsbDevice for Slow {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn submit(&self, _: Transfer, done: Completion) {
            self.kept.lock().unwrap().push(done);
        }
        fn unlink(&self, _: u32) {
            std::thread::sleep(Duration::from_millis(40));
            self.stopped.store(true, Ordering::SeqCst);
        }
        fn close(&self) {
            self.kept.lock().unwrap().clear();
        }
    }
    let device = Arc::new(Slow {
        kept: Mutex::new(Vec::new()),
        stopped: AtomicBool::new(false),
    });
    let (tunnel, mut driver) = pipe();
    let served = {
        let device = device.clone();
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    let waiting = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let unlink = driver.unlink(waiting);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    assert!(
        device.stopped.load(Ordering::SeqCst),
        "the driver hears only once the device let go of it"
    );
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn a_blocking_unlink_waits_for_the_slice_that_still_runs() {
    /// Sees the cancel flag only after a slice that takes a report anyway, as libusb's
    /// synchronous read does.
    struct Late {
        started: AtomicBool,
        took: AtomicBool,
    }
    impl crate::usb::BlockingDevice for Late {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn transfer(&self, _: &Transfer, cancelled: &AtomicBool) -> Reply {
            self.started.store(true, Ordering::SeqCst);
            while !cancelled.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            // The slice that was running when the flag went up ends with data.
            std::thread::sleep(Duration::from_millis(40));
            self.took.store(true, Ordering::SeqCst);
            Reply::read(vec![1])
        }
    }
    let device = Arc::new(Blocking::new(Late {
        started: AtomicBool::new(false),
        took: AtomicBool::new(false),
    }));
    let (tunnel, mut driver) = pipe();
    let served = {
        let device = device.clone();
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    let waiting = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    // Unlinked once it runs, so the cancel flag is what stops it.
    while !device.device().started.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let unlink = driver.unlink(waiting);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    assert!(
        device.device().took.load(Ordering::SeqCst),
        "the unlink is answered only after the transfer took its last data"
    );
    drop(driver);
    served.join().unwrap().unwrap();
}

/// Keeps every transfer until the test completes it.
#[derive(Default)]
struct Keeper {
    kept: Mutex<Vec<Completion>>,
}
impl UsbDevice for Keeper {
    fn describe(&self) -> wire::Device {
        wire::Device {
            busid: "1-1".into(),
            ..wire::Device::default()
        }
    }
    fn submit(&self, _: Transfer, done: Completion) {
        self.kept.lock().unwrap().push(done);
    }
    fn unlink(&self, _: u32) {}
    fn close(&self) {
        self.kept.lock().unwrap().clear();
    }
}

fn keeping() -> (
    Arc<Keeper>,
    Driver,
    std::thread::JoinHandle<Result<(), ServeError>>,
) {
    let device = Arc::new(Keeper::default());
    let (tunnel, mut driver) = pipe();
    let served = {
        let device = device.clone();
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    (device, driver, served)
}

#[test]
fn a_driver_that_queues_too_many_transfers_hears_enomem_until_one_completes() {
    let (device, mut driver, served) = keeping();
    for _ in 0..MAX_IN_FLIGHT {
        driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    }
    let over = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (over, wire::ENOMEM));
    assert_eq!(device.kept.lock().unwrap().len(), MAX_IN_FLIGHT);

    let first = device.kept.lock().unwrap().remove(0);
    let seqnum = first.seqnum();
    first.complete(Reply::read(vec![5]));
    let (header, data, _) = driver.reply(true);
    assert_eq!((status_of(&header), data), ((seqnum, 0), vec![5]));
    // Room for one: it reaches the device, and the one after is refused again.
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let again = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (again, wire::ENOMEM));
    assert_eq!(device.kept.lock().unwrap().len(), MAX_IN_FLIGHT);
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn transfers_that_would_buffer_too_much_together_hear_enomem_until_one_is_unlinked() {
    let (device, mut driver, served) = keeping();
    let whole = (MAX_BUFFERED / u64::from(wire::MAX_TRANSFER)) as usize;
    let mut asked = Vec::new();
    for _ in 0..whole {
        asked.push(driver.submit(1, wire::DIR_IN, wire::MAX_TRANSFER, [0; 8], &[], &[]));
    }
    let over = driver.submit(1, wire::DIR_IN, 1, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (over, wire::ENOMEM));
    assert_eq!(device.kept.lock().unwrap().len(), whole);

    let unlink = driver.unlink(asked[0]);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    // The unlinked one's bytes are free again.
    driver.submit(1, wire::DIR_IN, wire::MAX_TRANSFER, [0; 8], &[], &[]);
    let again = driver.submit(1, wire::DIR_IN, 1, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (again, wire::ENOMEM));
    assert_eq!(device.kept.lock().unwrap().len(), whole + 1);
    drop(driver);
    served.join().unwrap().unwrap();
}

fn submit_with_seqnum(
    driver: &mut Driver,
    seqnum: u32,
    ep: u32,
    direction: u32,
    length: u32,
    iso: &[IsoPacket],
) {
    let header = Header::Submit {
        base: Base {
            seqnum,
            devid: 0x0001_0002,
            direction,
            ep,
        },
        flags: 0,
        length,
        start_frame: 0,
        packets: if iso.is_empty() {
            wire::NOT_ISO
        } else {
            iso.len() as u32
        },
        interval: 1,
        setup: [0; 8],
    };
    let mut message = header.encode().to_vec();
    for packet in iso {
        message.extend_from_slice(&packet.encode());
    }
    driver.stream.write_all(&message).unwrap();
}

#[test]
fn seqnum_reused_after_unlink_is_not_settled_by_stale_completion() {
    let (device, mut driver, served) = keeping();
    let reused = 42u32;
    submit_with_seqnum(&mut driver, reused, 1, wire::DIR_IN, 4, &[]);
    while device.kept.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let stale = device.kept.lock().unwrap().remove(0);
    let unlink = driver.unlink(reused);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );

    // Re-submit with the exact same seqnum while `stale` is still held by the device.
    submit_with_seqnum(&mut driver, reused, 1, wire::DIR_IN, 4, &[]);
    while device.kept.lock().unwrap().is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let fresh = device.kept.lock().unwrap().remove(0);

    // Stale completion must be ignored; fresh completion must settle the reused seqnum.
    stale.complete(Reply::read(vec![1, 2, 3, 4]));
    fresh.complete(Reply::read(vec![9, 8, 7, 6]));
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (reused, 0));
    assert_eq!(data, vec![9, 8, 7, 6]);
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn non_zero_status_keeps_partial_data_and_ep0_iso_is_protocol_error() {
    struct Partial;
    impl UsbDevice for Partial {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn submit(&self, _: Transfer, done: Completion) {
            done.complete(Reply {
                status: -121, // -EREMOTEIO
                data: vec![0xAA, 0xBB],
                ..Reply::default()
            });
        }
        fn unlink(&self, _: u32) {}
        fn close(&self) {}
    }
    let (tunnel, mut driver) = pipe();
    let served = std::thread::spawn(move || serve(tunnel, Arc::new(Partial)));
    driver.import("1-1").unwrap();
    let seq = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (seq, -121));
    assert_eq!(data, vec![0xAA, 0xBB]);
    drop(driver);
    served.join().unwrap().unwrap();

    let (_device, mut driver, served) = keeping();
    let bad = [IsoPacket {
        offset: 0,
        length: 8,
        actual_length: 0,
        status: 0,
    }];
    driver.submit(0, wire::DIR_IN, 8, [0; 8], &[], &bad);
    assert!(matches!(served.join().unwrap(), Err(ServeError::Protocol(_))));
}

#[test]
fn blocking_pipelines_iso_in_flight_in_order_and_cleans_up_on_panic() {
    use std::sync::atomic::AtomicUsize;

    struct IsoPiped {
        active: AtomicUsize,
        peak: AtomicUsize,
        both_in: Arc<(Mutex<usize>, Condvar)>,
    }
    impl crate::usb::BlockingDevice for IsoPiped {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn transfer(&self, transfer: &Transfer, _: &AtomicBool) -> Reply {
            let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            let (lock, cv) = &*self.both_in;
            let mut count = lock.lock().unwrap();
            *count += 1;
            cv.notify_all();
            // Either worker can reach the device first. Hold both transfers until they
            // overlap so a fast second worker cannot leave before the first even starts.
            let (guard, _) = cv
                .wait_timeout_while(count, Duration::from_secs(2), |n| *n < 2)
                .unwrap();
            drop(guard);
            let seq = transfer.seqnum;
            if seq == 1 {
                // Give seq 2 the first reply. Blocking must still deliver seq 1 first.
                std::thread::sleep(Duration::from_millis(40));
            }
            self.active.fetch_sub(1, Ordering::SeqCst);
            Reply {
                data: vec![seq as u8],
                iso: vec![IsoPacket {
                    offset: 0,
                    length: 1,
                    actual_length: 1,
                    status: 0,
                }],
                ..Reply::default()
            }
        }
    }
    let dev = Arc::new(Blocking::new(IsoPiped {
        active: AtomicUsize::new(0),
        peak: AtomicUsize::new(0),
        both_in: Arc::new((Mutex::new(0), Condvar::new())),
    }));
    let (tunnel, mut driver) = pipe();
    let served = {
        let dev = dev.clone();
        std::thread::spawn(move || serve(tunnel, dev))
    };
    driver.import("1-1").unwrap();
    let iso = [IsoPacket {
        offset: 0,
        length: 1,
        actual_length: 0,
        status: 0,
    }];
    submit_with_seqnum(&mut driver, 1, 3, wire::DIR_IN, 1, &iso);
    submit_with_seqnum(&mut driver, 2, 3, wire::DIR_IN, 1, &iso);
    let (h1, d1, _) = driver.reply(true);
    let (h2, d2, _) = driver.reply(true);
    assert_eq!((status_of(&h1), d1), ((1, 0), vec![1]));
    assert_eq!((status_of(&h2), d2), ((2, 0), vec![2]));
    assert!(dev.device().peak.load(Ordering::SeqCst) >= 2);
    drop(driver);
    served.join().unwrap().unwrap();

    // Panic in BlockingDevice::transfer cleans up `running` so unlink returns promptly.
    struct Panicker;
    impl crate::usb::BlockingDevice for Panicker {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn transfer(&self, _: &Transfer, _: &AtomicBool) -> Reply {
            panic!("simulated driver panic");
        }
    }
    let (tunnel, mut driver) = pipe();
    let dev = Arc::new(Blocking::new(Panicker));
    let served = {
        let dev = dev.clone();
        std::thread::spawn(move || serve(tunnel, dev))
    };
    driver.import("1-1").unwrap();
    let p = driver.submit(1, wire::DIR_IN, 4, [0; 8], &[], &[]);
    assert_eq!(status_of(&driver.reply(true).0), (p, wire::ESHUTDOWN));
    // Unlink after panic must return at once instead of hanging.
    dev.unlink(p);
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn a_close_abandoning_a_wedged_lane_defers_device_close_until_it_ends() {
    /// Ignores its cancel flag until the test lets it go, as a wedged driver call does.
    struct Wedged {
        started: AtomicBool,
        release: AtomicBool,
        closes: AtomicUsize,
    }
    impl crate::usb::BlockingDevice for Wedged {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn transfer(&self, _: &Transfer, _: &AtomicBool) -> Reply {
            self.started.store(true, Ordering::SeqCst);
            while !self.release.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Reply::read(vec![1])
        }
        fn close(&self) {
            self.closes.fetch_add(1, Ordering::SeqCst);
        }
    }
    let device = Arc::new(Blocking::new(Wedged {
        started: AtomicBool::new(false),
        release: AtomicBool::new(false),
        closes: AtomicUsize::new(0),
    }));
    let (tunnel, mut driver) = pipe();
    let served = {
        let device = device.clone();
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    while !device.device().started.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    // Serving ends: close gives the wedged lane its bounded grace, then abandons it.
    drop(driver);
    served.join().unwrap().unwrap();
    assert_eq!(
        device.device().closes.load(Ordering::SeqCst),
        0,
        "the device must not be closed under a transfer still inside it"
    );
    device.device().release.store(true, Ordering::SeqCst);
    for _ in 0..1000 {
        if device.device().closes.load(Ordering::SeqCst) == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        device.device().closes.load(Ordering::SeqCst),
        1,
        "the deferred close runs once the lane thread has ended"
    );
}

#[test]
fn an_abandoned_iso_lane_takes_no_new_transfer_until_it_ends() {
    /// The first isochronous transfer ignores its cancel flag until the test lets it go.
    struct WedgedIso {
        entered: AtomicUsize,
        release_first: AtomicBool,
    }
    impl crate::usb::BlockingDevice for WedgedIso {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn transfer(&self, transfer: &Transfer, _: &AtomicBool) -> Reply {
            self.entered.fetch_add(1, Ordering::SeqCst);
            if transfer.seqnum == 1 {
                while !self.release_first.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Reply {
                data: vec![transfer.seqnum as u8],
                iso: vec![IsoPacket {
                    offset: 0,
                    length: 1,
                    actual_length: 1,
                    status: 0,
                }],
                ..Reply::default()
            }
        }
    }
    let device = Arc::new(Blocking::new(WedgedIso {
        entered: AtomicUsize::new(0),
        release_first: AtomicBool::new(false),
    }));
    let (tunnel, mut driver) = pipe();
    let served = {
        let device = device.clone();
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    let iso = [IsoPacket {
        offset: 0,
        length: 1,
        actual_length: 0,
        status: 0,
    }];
    submit_with_seqnum(&mut driver, 1, 3, wire::DIR_IN, 1, &iso);
    while device.device().entered.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    // The unlink is answered after the bounded grace, with the transfer still wedged.
    let unlink = driver.unlink(1);
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    submit_with_seqnum(&mut driver, 2, 3, wire::DIR_IN, 1, &iso);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        device.device().entered.load(Ordering::SeqCst),
        1,
        "no new transfer starts on the endpoint while the abandoned lane is still in the device"
    );
    device.device().release_first.store(true, Ordering::SeqCst);
    let (header, data, _) = driver.reply(true);
    assert_eq!(status_of(&header), (2, 0));
    assert_eq!(data, vec![2]);
    drop(driver);
    served.join().unwrap().unwrap();
}

/// A camera on a stack with blocking calls: its video endpoint works only in alternate setting 1,
/// which it takes its time to enter, and its button reports whenever it is asked.
struct SlowCamera {
    setting: std::sync::atomic::AtomicU8,
    entered: std::sync::mpsc::SyncSender<()>,
    go_on: Mutex<std::sync::mpsc::Receiver<()>>,
}
impl crate::usb::BlockingDevice for SlowCamera {
    fn describe(&self) -> wire::Device {
        wire::Device {
            busid: "1-1".into(),
            ..wire::Device::default()
        }
    }
    fn transfer(&self, transfer: &Transfer, _: &AtomicBool) -> Reply {
        if transfer.is_control() {
            self.entered.send(()).unwrap();
            let _ = self.go_on.lock().unwrap().recv();
            self.setting.store(transfer.setup[2], Ordering::SeqCst);
            return Reply::sent(0);
        }
        if !transfer.is_isochronous() {
            return Reply::read(vec![9]);
        }
        if self.setting.load(Ordering::SeqCst) != 1 {
            return Reply::failed(wire::EPIPE);
        }
        Reply {
            data: vec![5],
            iso: transfer
                .iso
                .iter()
                .map(|packet| IsoPacket {
                    actual_length: 1,
                    ..*packet
                })
                .collect(),
            ..Reply::default()
        }
    }
}

/// Windows' USB/IP driver sends the first video transfers without waiting for the answer to
/// SET_INTERFACE.
#[test]
fn video_waits_for_the_set_interface_before_it_and_a_report_does_not() {
    const VIDEO: u32 = 3;
    const SET_INTERFACE: [u8; 8] = [0x01, 0x0b, 1, 0, 1, 0, 0, 0];
    let (entered, camera_is_setting) = std::sync::mpsc::sync_channel(8);
    let (go_on, wait) = std::sync::mpsc::channel();
    let dev = Arc::new(Blocking::new(SlowCamera {
        setting: std::sync::atomic::AtomicU8::new(0),
        entered,
        go_on: Mutex::new(wait),
    }));
    let (tunnel, mut driver) = pipe();
    let served = {
        let dev = dev.clone();
        std::thread::spawn(move || serve(tunnel, dev))
    };
    driver.import("1-1").unwrap();
    let packet = [IsoPacket {
        offset: 0,
        length: 1,
        actual_length: 0,
        status: 0,
    }];
    let setting = driver.submit(0, wire::DIR_OUT, 0, SET_INTERFACE, &[], &[]);
    let again = driver.submit(0, wire::DIR_OUT, 0, SET_INTERFACE, &[], &[]);
    camera_is_setting.recv().unwrap();
    let video = driver.submit(VIDEO, wire::DIR_IN, 1, [0; 8], &[], &packet);
    let report = driver.submit(2, wire::DIR_IN, 1, [0; 8], &[], &[]);
    let (header, data, _) = driver.reply(true);
    assert_eq!(
        (status_of(&header), data),
        ((report, 0), vec![9]),
        "a report waits for no setting"
    );
    // The second SET_INTERFACE never runs, and the first still holds the video back.
    dev.unlink(again);
    assert_eq!(status_of(&driver.reply(false).0).0, again);
    std::thread::sleep(Duration::from_millis(50));
    go_on.send(()).unwrap();
    assert_eq!(status_of(&driver.reply(false).0), (setting, 0));
    let (header, data, _) = driver.reply(true);
    assert_eq!((status_of(&header), data), ((video, 0), vec![5]));
    drop(driver);
    drop(go_on);
    served.join().unwrap().unwrap();
}
