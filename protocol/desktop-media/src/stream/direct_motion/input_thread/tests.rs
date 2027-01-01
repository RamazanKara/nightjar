//! The order of events across the main thread's present, with devices that are only a list.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::super::{KeyRules, Rules, lock};
use super::{Devices, Gate, InputThread};
use crate::stream::render::delay_lent;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Key(char),
    /// Its handler must not run beside the main thread.
    Focus,
    /// Left to the main thread, with all that follows.
    Resize,
}

#[derive(Default)]
struct Inner {
    waiting: VecDeque<Event>,
    /// What was handled, and whether the input thread did.
    handled: Vec<(Event, bool)>,
}

/// SDL's devices, more or less: X11's one queue and Wayland's parked focus handlers.
struct Fake {
    inner: Mutex<Inner>,
    arrived: Condvar,
    gate: Arc<Gate>,
    main: std::thread::ThreadId,
    /// The main thread is inside the present.
    presenting: AtomicBool,
    refuses: AtomicBool,
    parked: AtomicBool,
    /// A dispatch found an event only the main thread may take.
    blocked: AtomicBool,
    dispatches: AtomicU32,
}

impl Fake {
    fn handle(&self, event: Event) {
        let on_input_thread = std::thread::current().id() != self.main;
        if event == Event::Focus && on_input_thread {
            self.parked.store(true, Ordering::SeqCst);
            self.gate.park();
            assert!(
                !self.presenting.load(Ordering::SeqCst),
                "a focus change ran beside the main thread's present"
            );
        }
        lock(&self.inner).handled.push((event, on_input_thread));
    }

    fn push(&self, event: Event) {
        lock(&self.inner).waiting.push_back(event);
        self.arrived.notify_all();
    }

    fn next(&self) -> Option<Event> {
        lock(&self.inner).waiting.pop_front()
    }
}

struct Handle(Arc<Fake>);

impl Devices for Handle {
    fn open(&self) -> bool {
        !self.0.refuses.load(Ordering::SeqCst)
    }
    fn close(&self) {}
    fn wait(&self) {
        let inner = lock(&self.0.inner);
        let _ = self
            .0
            .arrived
            .wait_timeout_while(inner, Duration::from_millis(5), |i| i.waiting.is_empty())
            .unwrap();
    }
    fn dispatch(&self) -> bool {
        self.0.dispatches.fetch_add(1, Ordering::SeqCst);
        loop {
            if lock(&self.0.inner).waiting.front() == Some(&Event::Resize) {
                self.0.blocked.store(true, Ordering::SeqCst);
                return false;
            }
            let Some(event) = self.0.next() else {
                return true;
            };
            self.0.handle(event);
        }
    }
}

struct Loop {
    fake: Arc<Fake>,
    thread: InputThread<Handle>,
}

impl Loop {
    fn new() -> Self {
        let gate = Arc::new(Gate::default());
        let fake = Arc::new(Fake {
            inner: Mutex::default(),
            arrived: Condvar::new(),
            gate: gate.clone(),
            main: std::thread::current().id(),
            presenting: AtomicBool::new(false),
            refuses: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            blocked: AtomicBool::new(false),
            dispatches: AtomicU32::new(0),
        });
        let thread = InputThread::start(gate, Handle(fake.clone())).unwrap();
        Self { fake, thread }
    }

    fn begin_present(&self) {
        self.fake.presenting.store(true, Ordering::SeqCst);
        self.thread.open();
    }

    fn end_present(&self) {
        self.fake.presenting.store(false, Ordering::SeqCst);
        self.thread.close();
    }

    /// The main loop's last wait before a picture, as `Streaming::delay_lending` has it.
    fn last_wait(&self, ns: u64, delay: impl FnOnce(u64)) {
        let keys = Rules {
            keys: Some(KeyRules {
                system_keys: false,
                right_alt_as_meta: false,
                swap_macos_modifiers: false,
                command_as_ctrl: false,
            }),
            ..Default::default()
        };
        delay_lent(
            ns,
            || keys,
            |rules| match rules {
                Some(_) => self.begin_present(),
                None => self.end_present(),
            },
            delay,
        );
    }

    /// The main loop's own pump.
    fn pump(&self) {
        while let Some(event) = self.fake.next() {
            self.fake.handle(event);
        }
    }

    fn handled(&self) -> Vec<(Event, bool)> {
        lock(&self.fake.inner).handled.clone()
    }

    /// Waits until `count` events were handled.
    fn until(&self, count: usize) {
        eventually(|| self.handled().len() >= count);
    }
}

fn eventually(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "never happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}

const SHORT: Duration = Duration::from_millis(40);

#[test]
fn keys_are_handled_during_the_present_and_by_the_main_loop_after_it() {
    let main = Loop::new();
    main.begin_present();
    main.fake.push(Event::Key('a'));
    main.fake.push(Event::Key('b'));
    main.until(2);
    main.end_present();
    main.fake.push(Event::Key('c'));
    std::thread::sleep(SHORT);
    assert_eq!(main.handled().len(), 2, "the input thread's turn is over");
    main.pump();
    main.begin_present();
    main.fake.push(Event::Key('d'));
    main.until(4);
    main.end_present();
    assert_eq!(
        main.handled(),
        [
            (Event::Key('a'), true),
            (Event::Key('b'), true),
            (Event::Key('c'), false),
            (Event::Key('d'), true)
        ]
    );
}

#[test]
fn a_focus_change_waits_for_the_present_and_the_key_after_it_waits_with_it() {
    let main = Loop::new();
    main.begin_present();
    main.fake.push(Event::Key('a'));
    main.fake.push(Event::Focus);
    main.fake.push(Event::Key('b'));
    eventually(|| main.fake.parked.load(Ordering::SeqCst));
    std::thread::sleep(SHORT);
    assert_eq!(main.handled(), [(Event::Key('a'), true)]);
    // The present is over: both are handled before the main loop goes on, in their order.
    main.end_present();
    assert_eq!(
        main.handled(),
        [
            (Event::Key('a'), true),
            (Event::Focus, true),
            (Event::Key('b'), true)
        ]
    );
}

#[test]
fn nothing_overtakes_an_event_left_to_the_main_thread() {
    let main = Loop::new();
    main.begin_present();
    main.fake.push(Event::Key('a'));
    main.fake.push(Event::Resize);
    main.fake.push(Event::Key('b'));
    eventually(|| main.fake.blocked.load(Ordering::SeqCst));
    // Its turn ended: it does not ask again and again for what it may not take.
    let asked = main.fake.dispatches.load(Ordering::SeqCst);
    std::thread::sleep(SHORT);
    assert_eq!(main.fake.dispatches.load(Ordering::SeqCst), asked);
    main.end_present();
    assert_eq!(main.handled(), [(Event::Key('a'), true)]);
    main.pump();
    main.begin_present();
    main.fake.push(Event::Key('c'));
    main.until(4);
    main.end_present();
    assert_eq!(
        main.handled(),
        [
            (Event::Key('a'), true),
            (Event::Resize, false),
            (Event::Key('b'), false),
            (Event::Key('c'), true)
        ]
    );
}

#[test]
fn events_the_main_thread_must_keep_stay_with_it() {
    let main = Loop::new();
    main.fake.refuses.store(true, Ordering::SeqCst);
    main.begin_present();
    main.fake.push(Event::Key('a'));
    std::thread::sleep(SHORT);
    main.end_present();
    assert!(main.handled().is_empty());
    main.pump();
    assert_eq!(main.handled(), [(Event::Key('a'), false)]);
}

/// Leaving the stream from inside a present (a panic on the way out) with a handler parked.
#[test]
fn the_thread_ends_with_the_stream_even_while_a_handler_is_parked() {
    let main = Loop::new();
    let fake = main.fake.clone();
    main.begin_present();
    fake.push(Event::Focus);
    eventually(|| fake.parked.load(Ordering::SeqCst));
    fake.presenting.store(false, Ordering::SeqCst);
    drop(main);
    assert_eq!(lock(&fake.inner).handled, [(Event::Focus, true)]);
}

/// The wait before a picture and the present after it lend the devices one after the other, with the
/// main loop's own pump between them: a focus change in the wait runs at its end, before the pump.
#[test]
fn a_focus_change_in_the_last_wait_is_handled_before_the_main_loop_reads_on() {
    let main = Loop::new();
    main.last_wait(60_000_000_000, |_| {
        main.fake.push(Event::Key('a'));
        main.fake.push(Event::Focus);
        main.fake.push(Event::Key('b'));
        eventually(|| main.fake.parked.load(Ordering::SeqCst));
        assert_eq!(main.handled(), [(Event::Key('a'), true)]);
    });
    let handled = [
        (Event::Key('a'), true),
        (Event::Focus, true),
        (Event::Key('b'), true),
        (Event::Key('c'), false),
        (Event::Key('d'), true),
    ];
    assert_eq!(main.handled(), handled[..3]);
    main.fake.push(Event::Key('c'));
    main.pump();
    main.begin_present();
    main.fake.push(Event::Key('d'));
    main.until(5);
    main.end_present();
    assert_eq!(main.handled(), handled);
}

/// Many short presents: every event is handled once, in order, whichever thread has its turn.
#[test]
fn no_event_is_lost_or_overtaken_across_many_presents() {
    every_event_is_handled_in_order(|main| {
        main.begin_present();
        std::thread::sleep(Duration::from_micros(300));
        main.end_present();
        main.pump();
    });
}

/// The same with the last wait before each picture, at the length it has with Real VRR, and at one
/// too short to lend.
#[test]
fn no_event_is_lost_or_overtaken_across_the_waits_before_the_presents() {
    every_event_is_handled_in_order(|main| {
        for ns in [1_400_000, 20_000] {
            main.last_wait(ns, super::super::delay_ns);
            main.pump();
        }
        main.begin_present();
        std::thread::sleep(Duration::from_micros(300));
        main.end_present();
        main.pump();
    });
}

/// Events come at any time while the main thread runs `frame` again and again.
fn every_event_is_handled_in_order(frame: impl Fn(&Loop)) {
    let main = Loop::new();
    let fake = main.fake.clone();
    let source = std::thread::spawn(move || {
        for n in 0..2_000u32 {
            fake.push(match n % 97 {
                0 => Event::Focus,
                50 => Event::Resize,
                _ => Event::Key(char::from_u32(0x4E00 + n).unwrap()),
            });
            if n % 7 == 0 {
                std::thread::sleep(Duration::from_micros(50));
            }
        }
    });
    let end = Instant::now() + Duration::from_secs(30);
    while main.handled().len() < 2_000 {
        assert!(
            Instant::now() < end,
            "only {} arrived",
            main.handled().len()
        );
        frame(&main);
    }
    source.join().unwrap();
    let keys: Vec<char> = main
        .handled()
        .iter()
        .filter_map(|(event, _)| match event {
            Event::Key(key) => Some(*key),
            _ => None,
        })
        .collect();
    assert!(keys.windows(2).all(|pair| pair[0] < pair[1]), "in order");
    assert!(main.handled().iter().any(|(_, thread)| *thread));
}
