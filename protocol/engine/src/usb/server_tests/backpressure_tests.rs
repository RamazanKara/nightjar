//! Writer backpressure and full-queue tests for the USB/IP server.

use super::*;

/// A tunnel whose writes wait while `held`, as a PC that stops reading leaves them.
struct Held {
    inner: Arc<TcpTunnel>,
    held: Mutex<bool>,
    released: std::sync::Condvar,
    waiting: AtomicUsize,
    closed: AtomicBool,
}
impl Tunnel for Held {
    fn read(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(bytes)
    }
    fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
        let mut held = self.held.lock().unwrap();
        if *held {
            self.waiting.fetch_add(1, Ordering::SeqCst);
            while *held && !self.closed.load(Ordering::SeqCst) {
                held = self.released.wait(held).unwrap();
            }
        }
        drop(held);
        if self.closed.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.inner.write_all(bytes)
    }
    fn close(&self) {
        // A closed connection fails a held write, as a shutdown fails a blocked one.
        self.closed.store(true, Ordering::SeqCst);
        self.inner.close();
        let _held = self.held.lock().unwrap();
        self.released.notify_all();
    }
}

impl Held {
    fn new(inner: Arc<TcpTunnel>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            held: Mutex::new(false),
            released: std::sync::Condvar::new(),
            waiting: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
        })
    }

    fn hold(&self) {
        *self.held.lock().unwrap() = true;
    }

    fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.released.notify_all();
    }
}

/// Waits up to 3 s for `done`.
fn within(done: impl Fn() -> bool) -> bool {
    let started = std::time::Instant::now();
    while !done() {
        if started.elapsed() > Duration::from_secs(3) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn an_unlink_answered_while_the_pc_reads_nothing_does_not_stop_the_serve_loop() {
    let device = Arc::new(Keeper::default());
    let (inner, mut driver) = pipe();
    let tunnel = Held::new(inner);
    let served = {
        let (tunnel, device) = (tunnel.clone(), device.clone());
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    let first = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert!(within(|| device.kept.lock().unwrap().len() == 1));
    // Nothing waits to go out; the PC stops reading, then gives up on the transfer.
    tunnel.hold();
    let unlink = driver.unlink(first);
    assert!(
        within(|| tunnel.waiting.load(Ordering::SeqCst) > 0),
        "the unlink was never answered"
    );
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let took = within(|| device.kept.lock().unwrap().len() == 2);
    tunnel.release();
    assert!(took, "the serve loop waited behind its own answer");
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn a_completion_made_inside_submit_while_the_pc_reads_nothing_does_not_stop_the_serve_loop() {
    /// Completes every transfer inside `submit`, on the serve loop's thread.
    #[derive(Default)]
    struct AtOnce {
        submitted: AtomicUsize,
    }
    impl UsbDevice for AtOnce {
        fn describe(&self) -> wire::Device {
            wire::Device {
                busid: "1-1".into(),
                ..wire::Device::default()
            }
        }
        fn submit(&self, _: Transfer, done: Completion) {
            self.submitted.fetch_add(1, Ordering::SeqCst);
            done.complete(Reply::read(vec![3]));
        }
        fn unlink(&self, _: u32) {}
        fn close(&self) {}
    }
    let device = Arc::new(AtOnce::default());
    let (inner, mut driver) = pipe();
    let tunnel = Held::new(inner);
    let served = {
        let (tunnel, device) = (tunnel.clone(), device.clone());
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    tunnel.hold();
    let first = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert!(
        within(|| tunnel.waiting.load(Ordering::SeqCst) > 0),
        "the completion was never written"
    );
    let second = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let took = within(|| device.submitted.load(Ordering::SeqCst) == 2);
    tunnel.release();
    assert!(took, "the serve loop waited behind a completion it made");
    for seqnum in [first, second] {
        let (header, data, _) = driver.reply(true);
        assert_eq!((status_of(&header), data), ((seqnum, 0), vec![3]));
    }
    drop(driver);
    served.join().unwrap().unwrap();
}

#[test]
fn a_completion_whose_write_waits_on_the_pc_does_not_stop_the_serve_loop() {
    let device = Arc::new(Keeper::default());
    let (inner, mut driver) = pipe();
    let tunnel = Held::new(inner);
    let served = {
        let (tunnel, device) = (tunnel.clone(), device.clone());
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    let first = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let second = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let kept = |count: usize| {
        let started = std::time::Instant::now();
        while device.kept.lock().unwrap().len() < count {
            if started.elapsed() > Duration::from_secs(3) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    };
    assert!(kept(2));
    // The PC stops reading: the first completion's write waits.
    *tunnel.held.lock().unwrap() = true;
    let completion = device.kept.lock().unwrap().remove(0);
    assert_eq!(completion.seqnum(), first);
    let completing = std::thread::spawn(move || completion.complete(Reply::read(vec![1])));
    while tunnel.waiting.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    // The serve loop still takes a submit, an unlink and a submit after it.
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let unlink = driver.unlink(second);
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    let took = kept(3);
    *tunnel.held.lock().unwrap() = false;
    tunnel.released.notify_all();
    assert!(took, "the serve loop waited behind the blocked write");
    completing.join().unwrap();
    // The unlink's answer comes after the completion it followed.
    let (header, data, _) = driver.reply(true);
    assert_eq!((status_of(&header), data), ((first, 0), vec![1]));
    assert_eq!(
        status_of(&driver.reply(false).0),
        (unlink, wire::ECONNRESET)
    );
    drop(driver);
    served.join().unwrap().unwrap();
}

/// A served device whose PC reads nothing, with [`MAX_IN_FLIGHT`] answers waiting for it and the
/// serve loop waiting for room to answer an unlink. Returns the transfer still in flight.
type Served = std::thread::JoinHandle<Result<(), ServeError>>;

fn full_queue() -> (Arc<Held>, Driver, Served, Completion) {
    let device = Arc::new(Keeper::default());
    let (inner, mut driver) = pipe();
    let tunnel = Held::new(inner);
    let served = {
        let (tunnel, device) = (tunnel.clone(), device.clone());
        std::thread::spawn(move || serve(tunnel, device))
    };
    driver.import("1-1").unwrap();
    tunnel.hold();
    let first = driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    for _ in 1..MAX_IN_FLIGHT {
        driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    }
    assert!(within(|| device.kept.lock().unwrap().len() == MAX_IN_FLIGHT));
    let mut kept = std::mem::take(&mut *device.kept.lock().unwrap());
    // The writer takes the first answer and waits in its write; the rest queue behind it.
    kept.remove(0).complete(Reply::read(vec![1]));
    assert!(within(|| tunnel.waiting.load(Ordering::SeqCst) > 0));
    for done in kept {
        done.complete(Reply::read(vec![1]));
    }
    // One more is taken, the next refused: its ENOMEM fills the queue.
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    assert!(within(|| device.kept.lock().unwrap().len() == 1));
    let in_flight = device.kept.lock().unwrap().remove(0);
    driver.submit(1, wire::DIR_IN, 8, [0; 8], &[], &[]);
    // An unlink of a transfer already answered: its answer would go past the queue's room,
    // so the serve loop waits. Only that unlink can make it wait: the refusal before it fit.
    driver.unlink(first);
    assert!(
        within(|| in_flight.shared.state().waiting_for_room),
        "the serve loop never waited for room"
    );
    (tunnel, driver, served, in_flight)
}

/// Waits up to 3 s for `served` to end.
fn ended(served: &Served) -> bool {
    within(|| served.is_finished())
}

#[test]
fn a_tunnel_closed_while_the_serve_loop_waits_for_room_ends_serving() {
    let (tunnel, _driver, served, in_flight) = full_queue();
    assert!(
        !served.is_finished(),
        "the serve loop does not wait for room"
    );
    tunnel.close();
    let ended = ended(&served);
    drop(in_flight);
    assert!(ended, "serve never returned");
    assert!(matches!(served.join().unwrap(), Err(ServeError::Io(_))));
}

#[test]
fn a_bad_reply_while_the_serve_loop_waits_for_room_ends_serving() {
    let (tunnel, _driver, served, in_flight) = full_queue();
    assert!(
        !served.is_finished(),
        "the serve loop does not wait for room"
    );
    // More data than the 8 bytes asked fails serving and closes the tunnel.
    in_flight.complete(Reply::read(vec![0; 9]));
    let ended = ended(&served);
    tunnel.close();
    assert!(ended, "serve never returned");
    assert!(matches!(served.join().unwrap(), Err(ServeError::Device(_))));
}

#[derive(Default)]
struct Capture(Mutex<Vec<u8>>);
impl Tunnel for Capture {
    fn read(&self, _: &mut [u8]) -> std::io::Result<usize> {
        unreachable!()
    }
    fn write_all(&self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
    fn close(&self) {}
}

fn captured_output() -> (Arc<Capture>, Arc<Shared>) {
    let tunnel = Arc::new(Capture::default());
    let shared = Arc::new(Shared {
        tunnel: tunnel.clone(),
        state: Mutex::new(State::default()),
        drained: Condvar::new(),
        queued: Condvar::new(),
    });
    (tunnel, shared)
}

#[test]
fn unlinking_the_front_serial_transfer_wakes_the_next_iso() {
    use std::sync::mpsc;

    struct Paused(mpsc::Sender<u32>, Mutex<()>);
    impl crate::usb::BlockingDevice for Paused {
        fn describe(&self) -> wire::Device {
            wire::Device::default()
        }
        fn transfer(&self, transfer: &Transfer, _: &AtomicBool) -> Reply {
            self.0.send(transfer.seqnum).unwrap();
            if transfer.seqnum == 1 {
                drop(self.1.lock().unwrap());
            }
            Reply::default()
        }
    }

    let (_, shared) = captured_output();
    let (tx, started) = mpsc::channel();
    let device = Blocking::new(Paused(tx, Mutex::new(())));
    let submit = |seqnum, iso| {
        device.submit(
            Transfer {
                seqnum,
                endpoint: 3,
                direction: Direction::In,
                flags: 0,
                length: 1,
                setup: [0; 8],
                data: vec![],
                interval: 1,
                start_frame: 0,
                iso,
            },
            Completion {
                shared: shared.clone(),
                asked: None,
            },
        );
    };
    let iso = vec![IsoPacket {
        offset: 0,
        length: 1,
        actual_length: 0,
        status: 0,
    }];
    let timeout = Duration::from_secs(2);
    let hold_first = device.device().1.lock().unwrap();
    let parked = device.on_iso_drain();
    submit(1, iso.clone());
    let first = started.recv_timeout(timeout);
    submit(2, vec![]);
    let waiting = parked.recv_timeout(timeout);
    submit(3, iso);
    device.unlink(2);
    // Nothing else is submitted and the first ISO is still in the device.
    let next = started.recv_timeout(timeout);
    drop(hold_first);
    device.close();
    assert_eq!(first, Ok(1));
    assert_eq!(waiting, Ok(()));
    assert_eq!(next, Ok(3));
}

#[test]
fn writer_coalesces_only_ready_replies_up_to_the_batch_limits() {
    for (count, size) in [
        (MAX_WRITE_REPLIES + 1, 0),
        (3, MAX_WRITE_BYTES / 2),
        (2, MAX_WRITE_BYTES),
    ] {
        let (tunnel, shared) = captured_output();
        for index in 0..count {
            let header = [index as u8; wire::HEADER_BYTES];
            let message = if size == 0 {
                OutMessage::Header(header)
            } else {
                OutMessage::Submit {
                    header,
                    data: vec![42; size],
                    iso: vec![],
                }
            };
            shared.send(shared.state(), message);
        }
        shared.write_out();
        let bytes = tunnel.0.lock().unwrap();
        if size == 0 {
            assert_eq!(bytes.len(), MAX_WRITE_REPLIES * wire::HEADER_BYTES);
            for (index, header) in bytes
                .as_chunks::<{ wire::HEADER_BYTES }>()
                .0
                .iter()
                .enumerate()
            {
                assert_eq!(*header, [index as u8; wire::HEADER_BYTES]);
            }
        } else {
            assert_eq!(bytes.len(), wire::HEADER_BYTES + size);
            assert!(bytes[wire::HEADER_BYTES..].iter().all(|&b| b == 42));
        }
        let state = shared.state();
        assert!(state.out.is_empty());
        assert_eq!(state.out_bytes, 0);
        assert!(matches!(state.failure, Some(ServeError::Io(_))));
    }
}
