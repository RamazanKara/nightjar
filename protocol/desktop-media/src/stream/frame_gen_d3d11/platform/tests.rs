//! The renderer's state on Windows' software renderer, without a stream.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use nightjar_core::frame_gen::Trial;

use super::*;
use crate::stream::direct::Direct;
use crate::stream::frame_gen::Arrival;
use crate::stream::frame_gen::timing::Shows;
use crate::stream::frame_gen_d3d11::Finder;
use crate::stream::frame_gen_d3d11::tests::{SIZE, Slow, decoded, picture, scene, software};

/// Long enough for every search on a slow PC.
const REFRESH_US: u64 = 60_000_000;

struct Rig {
    device: ID3D11Device,
    pass: Direct,
    own: Generator,
    shared: FrameGen,
    waker: Waker,
    shown: u32,
}

impl Rig {
    fn new() -> Self {
        let device = software();
        Self {
            // SAFETY: the device is this thread's.
            pass: unsafe { Direct::new(&device) }.unwrap(),
            device,
            own: Generator::default(),
            shared: FrameGen::default(),
            waker: Arc::new(|| {}),
            shown: 0,
        }
    }

    fn settle(&mut self, picture: (u32, u32)) -> bool {
        let place = Place {
            device: self.device.clone(),
            picture,
        };
        // SAFETY: the device is this thread's.
        unsafe { self.own.settle(&mut self.shared, place, REFRESH_US) }
    }

    fn look(&mut self) {
        // SAFETY: this thread's device.
        unsafe {
            self.own.look(&mut self.shared, 0, REFRESH_US, &self.waker);
        }
    }

    /// Looks until a search is ready, as the render loop does.
    fn wait(&mut self) {
        let begun = Instant::now();
        while matches!(self.own.stage, Stage::Trying(_) | Stage::Making(..)) {
            assert!(begun.elapsed() < Duration::from_secs(100));
            std::thread::sleep(Duration::from_millis(5));
            self.look();
        }
        assert!(
            matches!(self.own.stage, Stage::Ready(_)),
            "{:?}",
            self.shared
        );
    }

    fn show(&mut self) {
        self.shown += 1;
        // SAFETY: as above.
        unsafe {
            let texture = decoded(&self.device, &scene((self.shown % 4) as f32));
            let source = self.pass.luma(&picture(&texture), &mut |f| f()).unwrap();
            self.own
                .take(&mut self.shared, self.shown, &source, false, &mut |f| f())
                .unwrap();
        }
    }

    /// The next picture of a 60 fps stream on `screen`. True when it is searched.
    fn stream(&mut self, screen: &Screen) -> bool {
        let number = self.shown + 1;
        let at = u64::from(number) * 16_667;
        let new = Arrival {
            number,
            host_us: at,
            ..Arrival::default()
        };
        self.shared.picture(new, at, screen);
        let searched = self.own.searches(&mut self.shared, screen);
        if searched {
            self.show();
        } else {
            self.shown = number;
        }
        searched
    }

    fn engine(&self) -> &Engine {
        match &self.own.stage {
            Stage::Ready(engine) => engine,
            _ => panic!("no search is ready: {:?}", self.own),
        }
    }

    /// Two searches passed the test, and the driver's is in use.
    fn with_driver(&mut self, driver: Slow) {
        for (search, ms) in [(Search::Direct3D12, 1), (Search::Shader, 2)] {
            self.shared.tried(Trial {
                search,
                size: SIZE,
                right: 1.0,
                took: Duration::from_millis(ms),
            });
        }
        assert_eq!(self.shared.choose(REFRESH_US), Some(Search::Direct3D12));
        self.own.place = Some(Place {
            device: self.device.clone(),
            picture: SIZE,
        });
        // SAFETY: the device is this thread's.
        let engine =
            unsafe { Engine::new(&self.device, SIZE, Finder::Driver(Box::new(driver))) }.unwrap();
        self.own.stage = Stage::Ready(Box::new(engine));
    }
}

#[test]
fn a_stream_finds_its_search_and_keeps_it_at_another_size() {
    let mut rig = Rig::new();
    assert!(!rig.settle(SIZE), "the searches are tried first");
    rig.wait();
    assert!(rig.settle(SIZE));
    assert_eq!(rig.engine().search(), Search::Shader);
    rig.show();
    assert!(
        rig.engine().moved(1, 0.5).is_none(),
        "one picture has no motion"
    );
    rig.show();
    assert!(rig.engine().moved(2, 0.5).is_some());
    assert!(rig.own.asked.is_none() && !rig.engine().polls());

    let half = (SIZE.0 / 2, SIZE.1 / 2);
    assert!(!rig.settle(half), "made anew on another thread");
    // Once more while that is under way: the last size counts.
    assert!(!rig.settle(SIZE) && !rig.settle(half));
    assert!(matches!(rig.own.stage, Stage::Making(Search::Shader, _)));
    rig.wait();
    assert!(rig.settle(half) && rig.engine().is_for(&rig.device, half));
    assert!(rig.engine().moved(2, 0.5).is_none());

    // A pacing it rests with, and it goes on: with the same search, not tried again.
    rig.shared.rest(Some("Low latency"));
    rig.look();
    assert!(matches!(rig.own.stage, Stage::Idle));
    rig.shared.rest(None);
    assert!(!rig.settle(half));
    assert!(matches!(rig.own.stage, Stage::Making(Search::Shader, _)));
    rig.wait();

    rig.shared.turn_off(Off::Slow);
    rig.look();
    assert!(
        matches!(rig.own.stage, Stage::Idle),
        "nothing stays on the card"
    );
    assert!(!rig.settle(SIZE) && matches!(rig.own.stage, Stage::Idle));
}

/// It passed the trials and cannot be made for the stream, as after a driver's update.
#[test]
fn a_search_that_cannot_be_made_gives_way_to_the_next() {
    let mut rig = Rig::new();
    for (search, ms) in [(Search::NvidiaOpticalFlow, 1), (Search::Shader, 2)] {
        rig.shared.tried(Trial {
            search,
            size: SIZE,
            right: 1.0,
            took: Duration::from_millis(ms),
        });
    }
    let first = rig.shared.choose(REFRESH_US);
    assert_eq!(first, Some(Search::NvidiaOpticalFlow));
    assert!(!rig.settle(SIZE), "made on another thread");
    rig.wait();
    assert_eq!(rig.engine().search(), Search::Shader);
    assert!(rig.shared.on());
}

#[test]
fn off_during_the_trials_waits_for_nothing() {
    let mut rig = Rig::new();
    assert!(!rig.settle(SIZE) && matches!(rig.own.stage, Stage::Trying(_)));
    assert!(rig.own.busy(false), "another choice waits for them");
    assert!(!rig.own.busy(true), "off does not");
    // One whose thread hangs, as in a driver's call.
    let (open, gate) = channel::<()>();
    // SAFETY: a live device, which is given nothing.
    let hangs = unsafe {
        Coming::begin(&rig.device, move |_| {
            let _ = gate.recv();
            Err("late".into())
        })
    };
    rig.own.stage = Stage::Trying(hangs.unwrap());
    let begun = Instant::now();
    drop(std::mem::take(&mut rig.own));
    assert!(begun.elapsed() < Duration::from_secs(2));
    drop(open);
}

#[test]
fn a_rest_during_the_trials_keeps_their_answer() {
    let mut rig = Rig::new();
    assert!(!rig.settle(SIZE));
    rig.shared.rest(Some("Low latency"));
    let begun = Instant::now();
    while matches!(rig.own.stage, Stage::Trying(_)) {
        assert!(begun.elapsed() < Duration::from_secs(100));
        std::thread::sleep(Duration::from_millis(5));
        rig.look();
    }
    assert!(matches!(rig.own.stage, Stage::Idle), "nothing on the card");
    rig.shared.rest(None);
    assert_eq!(rig.shared.state(), Ok(Some(Search::Shader)));
    assert!(!rig.settle(SIZE));
    rig.wait();
    assert_eq!(rig.engine().search(), Search::Shader);
}

#[test]
fn nothing_is_searched_for_a_screen_without_free_refreshes() {
    let mut rig = Rig::new();
    rig.settle(SIZE);
    rig.wait();
    let screen = |refresh_us| Screen {
        refresh_us,
        shows: Shows::AtRefresh,
        refreshed_us: Some(4_000),
    };
    let (crowded, free) = (screen(16_667), screen(8_333));
    for _ in 0..8 {
        rig.stream(&crowded);
    }
    assert!(!rig.stream(&crowded));
    assert!(rig.engine().moved(rig.shown, 0.5).is_none());
    // On a faster one it goes on, and the first picture is not compared with one from long ago.
    assert!(rig.stream(&free));
    assert!(rig.engine().moved(rig.shown, 0.5).is_none());
    assert!(rig.stream(&free));
    assert!(rig.engine().moved(rig.shown, 0.5).is_some());
}

#[test]
fn a_driver_that_never_answers_gives_way_to_the_next_search() {
    let mut rig = Rig::new();
    let mut driver = Slow::new(&rig.device);
    let (goes, waits) = channel();
    driver.goes = Some(waits);
    let (answers, busy) = (Arc::clone(&driver.answers), Arc::clone(&driver.busy));
    rig.with_driver(driver);
    rig.show();
    assert!(rig.own.asked.is_none(), "nothing to compare it with");
    rig.show();
    assert!(rig.own.asked.is_some_and(|asked| asked.number == 2));
    assert!(rig.engine().polls(), "this driver tells nobody");
    answers.store(true, Ordering::Relaxed);
    rig.look();
    assert!(rig.own.asked.is_none() && rig.engine().ready());

    // It hangs: later pictures find it busy, and do not make its search look younger.
    answers.store(false, Ordering::Relaxed);
    rig.show();
    let since = rig.own.asked.unwrap().since;
    busy.store(true, Ordering::Relaxed);
    rig.show();
    assert_eq!(rig.own.asked.unwrap().since, since);
    // Software rendering can itself take longer than the driver's deadline.
    // Check both sides of that deadline independently of the time spent drawing.
    rig.own.asked.as_mut().unwrap().since = Instant::now();
    rig.look();
    assert_eq!(rig.engine().search(), Search::Direct3D12, "not yet");
    rig.own.asked.as_mut().unwrap().since = Instant::now() - STUCK - Duration::from_millis(20);
    rig.look();
    assert!(rig.own.asked.is_none());
    rig.show();
    rig.wait();
    assert_eq!(rig.engine().search(), Search::Shader);
    assert!(rig.shared.on());
    // Letting go of the one that hangs would still hang by now.
    goes.send(()).unwrap();
    rig.show();
    rig.show();
    assert!(rig.engine().moved(rig.shown, 0.5).is_some());
}

#[test]
fn a_search_that_can_tell_its_end_is_given_the_loops_waker() {
    let mut rig = Rig::new();
    let woken = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&woken);
    let waker: Waker = Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let mut driver = Slow::new(&rig.device);
    driver.tells = true;
    let kept: Arc<Mutex<Option<Waker>>> = Arc::clone(&driver.waker);
    // SAFETY: the device is this thread's.
    let mut engine =
        unsafe { Engine::new(&rig.device, SIZE, Finder::Driver(Box::new(driver))) }.unwrap();
    engine.wake(waker).unwrap();
    rig.own.stage = Stage::Ready(Box::new(engine));
    rig.show();
    rig.show();
    assert!(rig.own.asked.is_some() && !rig.engine().polls());
    kept.lock().unwrap().take().expect("the driver has it")();
    assert_eq!(woken.load(Ordering::Relaxed), 1);
}
