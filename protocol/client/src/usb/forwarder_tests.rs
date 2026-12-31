use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rubylight_protocol::usbip as wire;

use super::*;
use crate::usb::fake::{self, FakeDevice};
use crate::usb::server::tests::{pipe, Driver};
use crate::usb::Blocking;

const TOKEN: [u8; TOKEN_BYTES] = [7; TOKEN_BYTES];

/// A forwarder whose messages, tunnels and changes the test sees.
struct Rig {
    forwarder: Forwarder,
    sent: Arc<Mutex<Vec<UsbMessage>>>,
    drivers: Receiver<Driver>,
    changes: Receiver<()>,
}

fn rig(refuse: Option<SendError>, open_fails: bool) -> Rig {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let (to_test, drivers): (Sender<Driver>, _) = mpsc::channel();
    let (changed, changes) = mpsc::channel();
    let to_test = Mutex::new(to_test);
    let changed = Mutex::new(changed);
    let log = sent.clone();
    let forwarder = Forwarder::new(
        move |message| {
            if let Some(e) = refuse {
                return Err(e);
            }
            match message {
                ClientMessage::Usb(message) => log.lock().unwrap().push(message),
                other => panic!("sent {other:?}"),
            }
            Ok(())
        },
        move |token| {
            assert_eq!(*token, TOKEN);
            if open_fails {
                return Err("403 usb_disabled".into());
            }
            let (tunnel, driver) = pipe();
            to_test.lock().unwrap().send(driver).unwrap();
            Ok(tunnel as Arc<dyn Tunnel>)
        },
        move || {
            let _ = changed.lock().unwrap().send(());
        },
    );
    Rig {
        forwarder,
        sent,
        drivers,
        changes,
    }
}

impl Rig {
    fn sent(&self) -> Vec<UsbMessage> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    /// What was sent up to `last`. A tunnel's thread tells the host after the list shows the
    /// attachment's end and the device is closed, so a test that saw those must still wait.
    fn sent_through(&self, last: &UsbMessage) -> Vec<UsbMessage> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut sent = Vec::new();
        loop {
            sent.append(&mut self.sent());
            if sent.contains(last) || Instant::now() >= deadline {
                return sent;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn phase(&self, request_id: u32) -> Phase {
        self.forwarder
            .list()
            .into_iter()
            .find(|a| a.request_id == request_id)
            .unwrap()
            .phase
    }

    /// Waits until `request_id` is in `want`.
    fn wait_for(&self, request_id: u32, want: impl Fn(&Phase) -> bool) -> Phase {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let phase = self.phase(request_id);
            if want(&phase) {
                return phase;
            }
            assert!(Instant::now() < deadline, "still {phase:?}");
            let _ = self.changes.recv_timeout(Duration::from_millis(100));
        }
    }

    /// Attaches `device` up to the host's driver importing it.
    fn attach(&self, device: &FakeDevice) -> (u32, Driver) {
        let busid = device.describe_busid();
        let id = self
            .forwarder
            .attach(Arc::new(Blocking::new(device.clone())), "Fake")
            .unwrap();
        self.forwarder.on_message(UsbMessage::TunnelReady {
            request_id: id,
            token: TOKEN,
        });
        let mut driver = self.drivers.recv_timeout(Duration::from_secs(10)).unwrap();
        driver.import(&busid).unwrap();
        self.forwarder.on_message(UsbMessage::Status {
            request_id: id,
            state: UsbState::Attached,
            reason: UsbReason::None,
        });
        assert_eq!(self.phase(id), Phase::Attached);
        (id, driver)
    }
}

impl FakeDevice {
    fn describe_busid(&self) -> String {
        crate::usb::BlockingDevice::describe(self).busid
    }
}

fn wait_closed(device: &FakeDevice) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while device.closes() == 0 {
        assert!(Instant::now() < deadline, "the device stays open");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_locked_pc_keeps_the_request_until_somebody_signs_in() {
    let rig = rig(None, false);
    let device = FakeDevice::new("1-4");
    let id = rig
        .forwarder
        .attach(Arc::new(Blocking::new(device.clone())), "Fake")
        .unwrap();
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Waiting,
        reason: UsbReason::Locked,
    });
    let waiting = Phase::Waiting {
        reason: UsbReason::Locked,
    };
    assert_eq!(rig.phase(id), waiting);
    assert!(rig.forwarder.list()[0].is_active(), "it still counts");
    assert_eq!(device.closes(), 0, "the device stays ready");
    // Signed in: the host answers the same request.
    rig.forwarder.on_message(UsbMessage::TunnelReady {
        request_id: id,
        token: TOKEN,
    });
    let mut driver = rig.drivers.recv_timeout(Duration::from_secs(10)).unwrap();
    driver.import(&device.describe_busid()).unwrap();
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Attached,
        reason: UsbReason::None,
    });
    assert_eq!(rig.phase(id), Phase::Attached);
    // Late, out of order: an attached device waits for nothing.
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Waiting,
        reason: UsbReason::Locked,
    });
    assert_eq!(rig.phase(id), Phase::Attached);
}

#[test]
fn an_attach_asks_once_per_device_and_follows_the_host() {
    let rig = rig(None, false);
    let device = FakeDevice::new("1-4");
    let (id, mut driver) = rig.attach(&device);
    assert_eq!(
        rig.sent(),
        [UsbMessage::AttachRequest {
            request_id: id,
            vid: fake::VENDOR,
            pid: fake::PRODUCT,
            class: 0xff,
            speed: 3,
            busid: "1-4".into(),
            name: "Fake".into(),
        }]
    );
    assert_eq!(
        rig.forwarder
            .attach(Arc::new(Blocking::new(device.clone())), "Again"),
        Err(AttachError::Busy)
    );
    // Served: a transfer goes through.
    let seqnum = driver.submit(
        0,
        wire::DIR_IN,
        18,
        crate::usb::server::tests::setup(0x80, 6, 0x0100, 18),
        &[],
        &[],
    );
    let (_, data, _) = driver.reply(true);
    assert_eq!((seqnum, data.as_slice()), (1, &fake::DEVICE_DESCRIPTOR[..]));

    // The host detaches it at the end of its session: the tunnel closes and the device too.
    rig.forwarder
        .on_message(UsbMessage::Detach { request_id: id });
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Detached,
        reason: UsbReason::SessionEnd,
    });
    assert_eq!(
        rig.phase(id),
        Phase::Ended {
            state: UsbState::Detached,
            reason: UsbReason::SessionEnd,
            error: None
        }
    );
    assert!(driver.closed());
    wait_closed(&device);
    assert!(rig.sent().is_empty(), "the host's detach needs no answer");
    // And it can attach again.
    assert!(rig
        .forwarder
        .attach(Arc::new(Blocking::new(device.clone())), "Fake")
        .is_ok());
}

#[test]
fn the_user_detaching_tells_the_host_and_lets_go() {
    let rig = rig(None, false);
    let device = FakeDevice::new("2-1");
    let (id, mut driver) = rig.attach(&device);
    rig.sent();
    // An interrupt IN waits in the device when the user detaches.
    driver.submit(fake::INTERRUPT as u32, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert!(rig.forwarder.detach(id));
    assert_eq!(rig.sent(), [UsbMessage::Detach { request_id: id }]);
    assert!(driver.closed());
    wait_closed(&device);
    assert!(!rig.forwarder.detach(id), "once");
    assert!(!rig.forwarder.list()[0].is_active());
}

#[test]
fn the_host_closing_the_tunnel_ends_the_attachment() {
    let rig = rig(None, false);
    let device = FakeDevice::new("2-1");
    let (id, driver) = rig.attach(&device);
    rig.sent();
    drop(driver);
    rig.wait_for(id, |phase| !matches!(phase, Phase::Attached));
    wait_closed(&device);
    let detach = UsbMessage::Detach { request_id: id };
    assert_eq!(rig.sent_through(&detach), [detach]);
}

#[test]
fn a_tunnel_that_does_not_open_fails_and_tells_the_host() {
    let rig = rig(None, true);
    let device = FakeDevice::new("1-1");
    let id = rig
        .forwarder
        .attach(Arc::new(Blocking::new(device.clone())), "Fake")
        .unwrap();
    rig.forwarder.on_message(UsbMessage::TunnelReady {
        request_id: id,
        token: TOKEN,
    });
    let phase = rig.wait_for(id, |phase| matches!(phase, Phase::Ended { .. }));
    let Phase::Ended {
        state: UsbState::Failed,
        error: Some(error),
        ..
    } = phase
    else {
        panic!("{phase:?}");
    };
    assert!(error.contains("usb_disabled"), "{error}");
    wait_closed(&device);
    let detach = UsbMessage::Detach { request_id: id };
    assert_eq!(rig.sent_through(&detach).last(), Some(&detach));
}

#[test]
fn diagnostics_distinguish_tunnel_import_pc_status_and_end_without_the_device_name() {
    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    crate::usb::warn_with(|line| LINES.lock().unwrap().push(line.to_owned()));
    let rig = rig(None, false);
    let (id, _driver) = rig.attach(&FakeDevice::new("1-3"));
    rig.forwarder.detach(id);
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Detached,
        reason: UsbReason::None,
    });
    let next = rig
        .forwarder
        .attach(
            Arc::new(Blocking::new(FakeDevice::new("1-6"))),
            "Private device name",
        )
        .unwrap();
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: next,
        state: UsbState::Refused,
        reason: UsbReason::Permission,
    });
    let text = LINES.lock().unwrap().join("\n");
    for stage in [
        "requested",
        "tunnel open",
        "import answered",
        "PC Attached",
        "ended: Detached",
        "PC Refused reason=Permission",
    ] {
        assert!(text.contains(stage), "{text}");
    }
    assert!(!text.contains("Private device name"));
}

#[test]
fn refusals_end_the_attachment_with_the_hosts_reason() {
    let rig = rig(None, false);
    let device = FakeDevice::new("1-1");
    let id = rig
        .forwarder
        .attach(Arc::new(Blocking::new(device.clone())), "Fake")
        .unwrap();
    rig.forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Refused,
        reason: UsbReason::Permission,
    });
    assert_eq!(
        rig.phase(id),
        Phase::Ended {
            state: UsbState::Refused,
            reason: UsbReason::Permission,
            error: None
        }
    );
    assert_eq!(device.closes(), 1);
    // A late token for it opens nothing.
    rig.forwarder.on_message(UsbMessage::TunnelReady {
        request_id: id,
        token: TOKEN,
    });
    assert!(rig
        .drivers
        .recv_timeout(Duration::from_millis(200))
        .is_err());
}

#[test]
fn a_host_that_does_not_forward_usb_leaves_nothing_behind() {
    let rig = rig(Some(SendError::Unsupported), false);
    let device = FakeDevice::new("1-1");
    assert_eq!(
        rig.forwarder
            .attach(Arc::new(Blocking::new(device)), "Fake"),
        Err(AttachError::Send(SendError::Unsupported))
    );
    assert!(rig.forwarder.list().is_empty());
}

#[test]
fn the_session_ending_detaches_everything_and_attaches_nothing_more() {
    let rig = rig(None, false);
    let (first, second) = (FakeDevice::new("1-1"), FakeDevice::new("1-2"));
    let (_, mut first_driver) = rig.attach(&first);
    let (_, mut second_driver) = rig.attach(&second);
    let asking = FakeDevice::new("1-3");
    rig.forwarder
        .attach(Arc::new(Blocking::new(asking.clone())), "Asking")
        .unwrap();
    rig.sent();
    rig.forwarder.end();
    for attachment in rig.forwarder.list() {
        assert_eq!(
            attachment.phase,
            Phase::Ended {
                state: UsbState::Detached,
                reason: UsbReason::SessionEnd,
                error: None
            }
        );
    }
    assert!(first_driver.closed() && second_driver.closed());
    for device in [&first, &second, &asking] {
        wait_closed(device);
    }
    assert!(
        rig.sent().is_empty(),
        "the stream is gone; the host detaches its side"
    );
    assert_eq!(
        rig.forwarder
            .attach(Arc::new(Blocking::new(FakeDevice::new("1-5"))), "Late"),
        Err(AttachError::Ended)
    );
}

#[test]
fn dropping_the_forwarder_detaches_too() {
    let rig = rig(None, false);
    let device = FakeDevice::new("1-1");
    let (_, mut driver) = rig.attach(&device);
    drop(rig.forwarder);
    assert!(driver.closed());
    wait_closed(&device);
}

#[test]
fn attach_errors_and_blocking_drop_always_close_the_device() {
    // Send failure closes the device.
    let refuse_rig = rig(Some(SendError::Unsupported), false);
    let dev_send = FakeDevice::new("1-1");
    assert_eq!(
        refuse_rig
            .forwarder
            .attach(Arc::new(Blocking::new(dev_send.clone())), "Fake"),
        Err(AttachError::Send(SendError::Unsupported))
    );
    assert_eq!(dev_send.closes(), 1);

    // Invalid busid closes the device.
    let ok_rig = rig(None, false);
    let dev_invalid = FakeDevice::new("not a valid busid!");
    assert_eq!(
        ok_rig
            .forwarder
            .attach(Arc::new(Blocking::new(dev_invalid.clone())), "Bad"),
        Err(AttachError::Invalid)
    );
    assert_eq!(dev_invalid.closes(), 1);

    // Duplicate (Busy) closes the rejected device.
    let active = FakeDevice::new("1-2");
    let (_id, _driver) = ok_rig.attach(&active);
    let dup = FakeDevice::new("1-2");
    assert_eq!(
        ok_rig
            .forwarder
            .attach(Arc::new(Blocking::new(dup.clone())), "Dup"),
        Err(AttachError::Busy)
    );
    assert_eq!(dup.closes(), 1);

    // Ended forwarder closes the rejected device.
    ok_rig.forwarder.end();
    let late = FakeDevice::new("1-3");
    assert_eq!(
        ok_rig
            .forwarder
            .attach(Arc::new(Blocking::new(late.clone())), "Late"),
        Err(AttachError::Ended)
    );
    assert_eq!(late.closes(), 1);

    // Dropping Blocking without explicit close() closes the inner device exactly once.
    let dropped = FakeDevice::new("1-9");
    let blocking = Blocking::new(dropped.clone());
    drop(blocking);
    assert_eq!(dropped.closes(), 1);
}

#[test]
fn detach_waits_for_serving_device_close_before_returning() {
    let rig = rig(None, false);
    let dev = FakeDevice::new("2-1");
    let (id, _driver) = rig.attach(&dev);
    assert!(rig.forwarder.detach(id));
    assert_eq!(
        dev.closes(),
        1,
        "detach must wait for the serving thread to finish closing the device"
    );
}

#[test]
fn on_message_detach_runs_blocking_cleanup_off_caller_and_end_waits_for_it() {
    struct SlowTunnel {
        inner: Arc<dyn Tunnel>,
        release: Mutex<mpsc::Receiver<()>>,
        closed: Arc<std::sync::atomic::AtomicBool>,
    }
    impl Tunnel for SlowTunnel {
        fn read(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(bytes)
        }
        fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
            self.inner.write_all(bytes)
        }
        fn close(&self) {
            let _ = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
            self.closed.store(true, std::sync::atomic::Ordering::Release);
            self.inner.close();
        }
    }

    let (to_test, drivers): (Sender<Driver>, _) = mpsc::channel();
    let to_test = Mutex::new(to_test);
    let tunnel_closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tunnel_closed_open = Arc::clone(&tunnel_closed);
    let (release, released) = mpsc::channel();
    let released = Mutex::new(Some(released));
    let forwarder = Forwarder::new(
        |_| Ok(()),
        move |_| {
            let (tunnel, driver) = pipe();
            to_test.lock().unwrap().send(driver).unwrap();
            Ok(Arc::new(SlowTunnel {
                inner: tunnel,
                release: Mutex::new(released.lock().unwrap().take().unwrap()),
                closed: Arc::clone(&tunnel_closed_open),
            }) as Arc<dyn Tunnel>)
        },
        || {},
    );
    let device = FakeDevice::new("2-3");
    let id = forwarder
        .attach(Arc::new(Blocking::new(device.clone())), "Slow")
        .unwrap();
    forwarder.on_message(UsbMessage::TunnelReady {
        request_id: id,
        token: TOKEN,
    });
    let mut driver = drivers.recv_timeout(Duration::from_secs(10)).unwrap();
    driver.import(&device.describe_busid()).unwrap();
    forwarder.on_message(UsbMessage::Status {
        request_id: id,
        state: UsbState::Attached,
        reason: UsbReason::None,
    });

    // Host-initiated detach must return while the tunnel is still closing.
    forwarder.on_message(UsbMessage::Detach { request_id: id });
    assert!(
        !tunnel_closed.load(std::sync::atomic::Ordering::Acquire),
        "on_message waited for the tunnel to close"
    );
    assert!(matches!(
        forwarder.list()[0].phase,
        Phase::Ended {
            state: UsbState::Detached,
            ..
        }
    ));

    // Teardown (`end`) must wait until the background cleanup completes safely: the close
    // ends only a moment into it.
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        let _ = release.send(());
    });
    forwarder.end();
    assert!(
        tunnel_closed.load(std::sync::atomic::Ordering::Acquire),
        "end() returned before background cleanup closed the tunnel"
    );
    wait_closed(&device);
    releaser.join().unwrap();
}
