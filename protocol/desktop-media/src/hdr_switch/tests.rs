//! The HDR switch over a fake screen: what is switched, what is put back, and when.

use super::*;
use std::sync::{Mutex, PoisonError};

const SCREEN: &str = r"\\?\DISPLAY#TST0001#5&1&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
const OTHER: &str = r"\\?\DISPLAY#TST0002#5&1&0&UID2#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

const OFF: ScreenHdr = ScreenHdr { supported: true, by_policy: false, on: false, asked: false };
const ON: ScreenHdr = ScreenHdr { on: true, asked: true, ..OFF };

#[derive(Default)]
struct Fake {
    screens: Mutex<Vec<(&'static str, ScreenHdr)>>,
    /// What was switched, in order.
    sets: Mutex<Vec<bool>>,
    /// Windows takes the request and stays in SDR.
    stuck: bool,
    /// A locked PC: Windows lets nobody switch.
    locked: AtomicBool,
    /// How often a screen says "asked for" before it shows HDR, as during the real change.
    slow: u32,
    changing: Mutex<u32>,
    battery: bool,
    remote: bool,
}

impl Fake {
    fn with(state: ScreenHdr) -> Self {
        Self { screens: Mutex::new(vec![(SCREEN, state), (OTHER, OFF)]), ..Self::default() }
    }

    fn now(&self) -> ScreenHdr {
        self.state(SCREEN).unwrap().unwrap()
    }

    /// The player's own hand.
    fn by_hand(&self, on: bool) {
        self.screens.lock().unwrap()[0].1 = if on { ON } else { OFF };
    }

    fn sets(&self) -> Vec<bool> {
        self.sets.lock().unwrap().clone()
    }
}

impl Screens for Fake {
    fn state(&self, screen: &str) -> Result<Option<ScreenHdr>, String> {
        let mut state = self.screens.lock().unwrap().iter().find(|(name, _)| *name == screen).map(|(_, state)| *state);
        let mut changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(state) = state.as_mut().filter(|_| *changing > 0) {
            *changing -= 1;
            state.on = !state.on;
        }
        Ok(state)
    }

    fn set(&self, screen: &str, on: bool) -> Result<(), String> {
        if self.locked.load(Ordering::Relaxed) {
            return Err("Windows error 5".to_owned());
        }
        self.sets.lock().unwrap().push(on);
        *self.changing.lock().unwrap() = self.slow;
        for (name, state) in self.screens.lock().unwrap().iter_mut() {
            if *name == screen {
                state.asked = on;
                state.on = on && !self.stuck;
            }
        }
        Ok(())
    }

    fn remote_session(&self) -> bool {
        self.remote
    }

    fn on_battery(&self) -> bool {
        self.battery
    }

    fn pause(&self, _: Duration) {
        if self.slow > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nightjar-hdr-switch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn notes(&self) -> Notes {
        Notes { dir: self.0.clone() }
    }

    fn switch(&self, screens: &Arc<Fake>) -> HdrSwitch {
        HdrSwitch::new(self.0.clone(), screens.clone(), Arc::new(|| {}))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Asks as the launcher does with each frame, SDL following Windows at once. The clock runs on.
fn started(switch: &mut HdrSwitch, screens: &dyn Screens, screen: &str, now: &mut Instant) -> Start {
    for _ in 0..2000 {
        *now += Duration::from_millis(16);
        match asks(switch, screens, screen, *now) {
            Start::Wait { .. } => std::thread::sleep(Duration::from_millis(1)),
            done => return done,
        }
    }
    panic!("the start never ended");
}

fn asks(switch: &mut HdrSwitch, screens: &dyn Screens, screen: &str, now: Instant) -> Start {
    let state = screens.state(screen).unwrap().unwrap();
    switch.start(|| Some((screen.to_owned(), state)), || if state.on { Seen::Lit } else { Seen::Sdr }, now)
}

/// A start whose window says the same of the screen's HDR all along.
fn asks_with(switch: &mut HdrSwitch, screens: &dyn Screens, shown: Seen, now: Instant) -> Start {
    switch.start(|| Some((SCREEN.to_owned(), screens.state(SCREEN).unwrap().unwrap())), || shown, now)
}

/// Frames of the launcher with nothing going on, until the switch has nothing left to do.
fn idle(switch: &mut HdrSwitch, may_retry: bool, now: &mut Instant) {
    for _ in 0..2000 {
        *now += Duration::from_millis(16);
        switch.step(true, may_retry, *now);
        if !switch.busy() && matches!(switch.phase, Phase::Idle) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the switch stays busy");
}

#[test]
fn a_screen_with_hdr_off_is_switched_for_the_stream_and_back() {
    let (dir, screens) = (Dir::new("once"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    assert!(screens.now().on && dir.notes().has(SCREEN));
    // The stream runs.
    switch.step(false, false, now);
    assert_eq!(screens.sets(), [true]);
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.now(), OFF);
    assert_eq!(screens.sets(), [true, false]);
    assert!(dir.notes().all().is_empty());
}

#[test]
fn the_players_own_hdr_is_never_touched() {
    let (dir, screens) = (Dir::new("own"), Arc::new(Fake::with(ON)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    // The same frame, whatever the window's own report says, and no word of turning anything on.
    for shown in [Seen::Sdr, Seen::Lit] {
        assert_eq!(asks_with(&mut switch, &*screens, shown, now), Start::Go);
        assert!(!switch.turning_on() && !switch.busy());
    }
    idle(&mut switch, false, &mut now);
    switch.finish();
    assert!(screens.sets().is_empty() && screens.now().on);
}

#[test]
fn starting_again_from_the_card_of_a_dropped_stream_switches_once() {
    let (dir, screens) = (Dir::new("retry"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    for _ in 0..5 {
        now += Duration::from_secs(1);
        switch.step(true, true, now);
    }
    assert_eq!(asks_with(&mut switch, &*screens, Seen::Lit, now), Start::Go);
    assert_eq!(screens.sets(), [true]);
    // Nobody starts again: it does not stay for ever.
    switch.step(true, true, now);
    now += KEPT_FOR_RETRY;
    idle(&mut switch, true, &mut now);
    assert_eq!(screens.sets(), [true, false]);
}

#[test]
fn a_cancelled_start_is_put_back() {
    let (dir, screens) = (Dir::new("cancel"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(asks_with(&mut switch, &*screens, Seen::Sdr, now), Start::Wait { reread: false });
    assert!(switch.turning_on() && switch.busy());
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.now(), OFF);
}

#[test]
fn what_the_player_switches_during_the_stream_stays() {
    let (dir, screens) = (Dir::new("hand"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    // Off, and on again: from here on it is theirs.
    screens.by_hand(false);
    switch.screen_changed();
    for _ in 0..500 {
        if !dir.notes().has(SCREEN) {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    screens.by_hand(true);
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.sets(), [true]);
    assert!(screens.now().on);

    // Off until the end: nothing to put back either.
    screens.by_hand(false);
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    screens.by_hand(false);
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.sets(), [true, true]);
    assert!(dir.notes().all().is_empty());
}

#[test]
fn the_next_start_makes_a_crash_good_once() {
    let (dir, screens) = (Dir::new("crash"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    drop(switch);
    let mut next = dir.switch(&screens);
    idle(&mut next, false, &mut now);
    assert_eq!(screens.sets(), [true, false]);
    // The player's own from now on.
    screens.by_hand(true);
    idle(&mut dir.switch(&screens), false, &mut now);
    assert!(screens.now().on);

    // A note whose screen was switched off since is no reason to touch it later.
    dir.notes().write(SCREEN).unwrap();
    screens.by_hand(false);
    idle(&mut dir.switch(&screens), false, &mut now);
    screens.by_hand(true);
    idle(&mut dir.switch(&screens), false, &mut now);
    assert_eq!(screens.sets(), [true, false]);
}

#[test]
fn the_last_of_two_windows_puts_the_screen_back() {
    let (dir, screens) = (Dir::new("two"), Arc::new(Fake::with(OFF)));
    let (mut first, mut second) = (dir.switch(&screens), dir.switch(&screens));
    let mut now = Instant::now();
    assert_eq!(started(&mut first, &*screens, SCREEN, &mut now), Start::Go);
    assert_eq!(started(&mut second, &*screens, SCREEN, &mut now), Start::Go);
    idle(&mut first, false, &mut now);
    assert!(screens.now().on, "the second still streams");
    idle(&mut second, false, &mut now);
    assert_eq!(screens.sets(), [true, false]);
}

#[test]
fn a_window_on_another_screen_switches_that_one() {
    let (dir, screens) = (Dir::new("moved"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    assert_eq!(started(&mut switch, &*screens, OTHER, &mut now), Start::Go);
    assert_eq!(screens.now(), OFF);
    assert!(screens.state(OTHER).unwrap().unwrap().on);
    switch.finish();
    assert!(!screens.state(OTHER).unwrap().unwrap().on);
}

#[test]
fn a_window_that_opened_on_an_hdr_screen_still_has_this_one_switched() {
    let (dir, screens) = (Dir::new("stale"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let (mut now, mut rereads) = (Instant::now(), 0);
    // SDL says HDR all along: the window was dragged here from a screen that shows it.
    loop {
        now += Duration::from_millis(16);
        match asks_with(&mut switch, &*screens, Seen::Lit, now) {
            Start::Wait { reread } => rereads += usize::from(reread),
            done => break assert_eq!(done, Start::Go),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(screens.now().on && rereads > 0, "and SDL reads it again");
    switch.finish();
    assert_eq!(screens.now(), OFF);
}

#[test]
fn a_refusal_names_its_reason_and_leaves_nothing_behind() {
    let none = ScreenHdr::default();
    let cases = [
        (Fake::with(none), Refusal::NoHdr, vec![]),
        (Fake::with(ScreenHdr { by_policy: true, ..OFF }), Refusal::Policy, vec![]),
        (Fake { battery: true, ..Fake::with(ScreenHdr { by_policy: true, ..OFF }) }, Refusal::Battery, vec![]),
        (Fake { battery: true, ..Fake::with(ScreenHdr { by_policy: true, ..none }) }, Refusal::NoHdr, vec![]),
        (Fake { remote: true, ..Fake::with(none) }, Refusal::RemoteDesktop, vec![]),
        (Fake { battery: true, stuck: true, ..Fake::with(OFF) }, Refusal::Battery, vec![true, false]),
        (Fake { battery: true, ..Fake::with(ScreenHdr { asked: true, ..OFF }) }, Refusal::Battery, vec![]),
        (Fake { stuck: true, ..Fake::with(OFF) }, Refusal::NotChanged("the screen stayed in SDR".into()), vec![true, false]),
    ];
    for (index, (fake, refusal, sets)) in cases.into_iter().enumerate() {
        let (dir, screens) = (Dir::new(&format!("refused-{index}")), Arc::new(fake));
        let mut switch = dir.switch(&screens);
        let mut now = Instant::now();
        assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Refused(refusal.clone()));
        // The same start comes back here until its card is up; the next one tries again.
        assert_eq!(asks_with(&mut switch, &*screens, Seen::Sdr, now), Start::Refused(refusal.clone()));
        assert_eq!(screens.sets(), sets, "{refusal:?}");
        assert!(dir.notes().all().is_empty(), "{refusal:?}");
        switch.new_start();
        assert!(matches!(asks_with(&mut switch, &*screens, Seen::Sdr, now), Start::Wait { .. }));
    }
}

/// The end of a start whose window says `shown` all along, and how often SDL was to look again.
fn ends_with(switch: &mut HdrSwitch, screens: &dyn Screens, shown: Seen, now: &mut Instant) -> (Start, u32) {
    let mut reread = 0;
    for _ in 0..2000 {
        *now += Duration::from_millis(16);
        match asks_with(switch, screens, shown, *now) {
            Start::Wait { reread: asked } => reread += u32::from(asked),
            done => return (done, reread),
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the start never ended");
}

#[test]
fn a_screen_whose_picture_stays_in_sdr_is_put_back_and_said() {
    let (dir, screens) = (Dir::new("unseen"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    let (refused, reread) = ends_with(&mut switch, &*screens, Seen::Sdr, &mut now);
    assert!(matches!(refused, Start::Refused(Refusal::NotChanged(_))), "{refused:?}");
    assert!((10..=20).contains(&reread), "SDL is told to look again, not with every frame: {reread}");
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.now(), OFF);
}

// nightjar#534: such a screen was switched on, refused and switched off again.
#[test]
fn a_screen_in_hdr_that_names_no_brightness_for_it_starts_all_the_same() {
    let (dir, screens) = (Dir::new("no-peak"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    let (started, reread) = ends_with(&mut switch, &*screens, Seen::Hdr, &mut now);
    assert_eq!(started, Start::Go);
    assert!(reread >= 10, "a better value had its time to come: {reread}");
    assert!(screens.now().on && !switch.busy());
    assert_eq!(asks_with(&mut switch, &*screens, Seen::Hdr, now), Start::Go, "the next one waits no more");
    idle(&mut switch, false, &mut now);
    assert_eq!(screens.now(), OFF);
}

#[test]
fn a_torn_note_and_a_screen_that_is_away_are_told_apart() {
    let (dir, screens) = (Dir::new("torn"), Arc::new(Fake::with(ON)));
    let gone = r"\\?\DISPLAY#GONE";
    dir.notes().hold(gone).unwrap();
    dir.notes().write(gone).unwrap();
    fs::write(dir.0.join("0011223344556677.note"), r"\\?\DISP").unwrap();
    assert_eq!(dir.notes().all(), [gone]);
    assert!(!dir.0.join("0011223344556677.note").exists());
    assert_eq!(put_back(&*screens, &dir.notes(), gone), PutBack::Away);
    assert!(dir.notes().has(gone), "it waits for its screen");
}

#[test]
fn a_screen_that_could_not_go_back_goes_back_later() {
    // The PC is locked, or the monitor unplugged, when the stream ends.
    for away in [false, true] {
        let (dir, screens) = (Dir::new(&format!("later-{away}")), Arc::new(Fake::with(OFF)));
        let mut switch = dir.switch(&screens);
        let mut now = Instant::now();
        assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
        screens.locked.store(!away, Ordering::Relaxed);
        let unplugged = away.then(|| screens.screens.lock().unwrap().remove(0));
        idle(&mut switch, false, &mut now);
        assert!(dir.notes().has(SCREEN));
        // Not with every frame.
        switch.step(true, false, now + RETRY_EVERY / 2);
        assert!(!switch.busy());

        screens.locked.store(false, Ordering::Relaxed);
        if let Some(screen) = unplugged {
            screens.screens.lock().unwrap().insert(0, screen);
        }
        assert!(!switch.take_late_notice());
        now += RETRY_EVERY * 2;
        idle(&mut switch, false, &mut now);
        assert_eq!(screens.now(), OFF, "unplugged {away}");
        assert!(switch.take_late_notice(), "the player hears of it");
        assert!(!switch.take_late_notice(), "once");
    }
}

#[test]
fn leaving_tries_once_more_what_could_not_go_back() {
    let (dir, screens) = (Dir::new("leaving"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    screens.locked.store(true, Ordering::Relaxed);
    idle(&mut switch, false, &mut now);
    screens.locked.store(false, Ordering::Relaxed);
    switch.finish();
    assert_eq!(screens.now(), OFF);
}

#[test]
fn a_stream_in_sdr_waits_until_the_screen_is_back() {
    // Cancelled while Windows still switches, or held for another try.
    for cancelled in [true, false] {
        let (dir, screens) = (Dir::new(&format!("sdr-{cancelled}")), Arc::new(Fake::with(OFF)));
        let mut switch = dir.switch(&screens);
        let mut now = Instant::now();
        if cancelled {
            assert_eq!(asks(&mut switch, &*screens, SCREEN, now), Start::Wait { reread: false });
        } else {
            assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
            switch.step(true, true, now);
        }
        let mut frames = 0;
        while switch.start_without(now) {
            frames += 1;
            assert!(frames < 2000, "it never starts");
            switch.step(false, false, now);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(screens.now(), OFF, "cancelled {cancelled}");
        assert!(!switch.start_without(now), "nothing to wait for");
    }
}

#[test]
fn a_locked_pc_does_not_keep_a_stream_in_sdr_waiting() {
    let (dir, screens) = (Dir::new("sdr-locked"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    screens.locked.store(true, Ordering::Relaxed);
    let mut frames = 0;
    while switch.start_without(now) {
        frames += 1;
        assert!(frames < 2000, "it never starts");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn two_windows_that_start_at_once_both_get_the_screen() {
    let (dir, screens) = (Dir::new("at-once"), Arc::new(Fake { slow: 20, ..Fake::with(OFF) }));
    let both: Vec<_> = (0..2)
        .map(|_| {
            let (screens, notes) = (screens.clone(), dir.notes());
            std::thread::spawn(move || turn_on(&*screens, &notes, SCREEN.to_owned()).map(|held| held.screen))
        })
        .collect();
    for window in both {
        assert_eq!(window.join().unwrap(), Ok(SCREEN.to_owned()));
    }
    assert_eq!(screens.sets(), [true], "switched once");
    assert!(dir.notes().has(SCREEN));
}

#[test]
fn the_note_goes_with_the_request_and_not_with_the_picture() {
    // Nightjar can be gone before the screen has changed.
    struct Slow(Fake, Notes, Mutex<Vec<bool>>);
    impl Screens for Slow {
        fn state(&self, screen: &str) -> Result<Option<ScreenHdr>, String> {
            // Asked for off, still shown.
            let state = self.0.state(screen)?.map(|state| ScreenHdr { on: true, ..state });
            self.2.lock().unwrap().push(self.1.has(screen));
            Ok(state)
        }
        fn set(&self, screen: &str, on: bool) -> Result<(), String> {
            self.0.set(screen, on)
        }
        fn remote_session(&self) -> bool {
            false
        }
        fn on_battery(&self) -> bool {
            false
        }
        fn pause(&self, _: Duration) {}
    }
    let dir = Dir::new("note");
    dir.notes().hold(SCREEN).unwrap();
    dir.notes().write(SCREEN).unwrap();
    let screens = Slow(Fake::with(ON), dir.notes(), Mutex::default());
    assert_eq!(put_back(&screens, &dir.notes(), SCREEN), PutBack::Done);
    let noted = screens.2.lock().unwrap();
    assert_eq!(noted.iter().filter(|noted| **noted).count(), 2, "before the request and right after it: {}", noted.len());
}

#[test]
fn a_window_that_joins_another_says_nothing_of_turning_on() {
    let (dir, screens) = (Dir::new("join"), Arc::new(Fake::with(OFF)));
    let (mut first, mut second) = (dir.switch(&screens), dir.switch(&screens));
    let mut now = Instant::now();
    assert_eq!(started(&mut first, &*screens, SCREEN, &mut now), Start::Go);
    assert_eq!(asks(&mut second, &*screens, SCREEN, now), Start::Wait { reread: false });
    assert!(!second.turning_on());
    assert_eq!(started(&mut second, &*screens, SCREEN, &mut now), Start::Go);
    first.finish();
    assert!(screens.now().on, "the second still streams");
    second.finish();
    assert_eq!(screens.now(), OFF);
}

#[test]
fn a_screen_on_its_way_to_sdr_is_not_the_players_own_hdr() {
    let (dir, screens) = (Dir::new("on-its-way"), Arc::new(Fake::with(ScreenHdr { asked: false, ..ON })));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    // Another window has asked Windows for SDR and its note is gone; the screen follows later.
    let other = dir.notes().change().unwrap();
    assert_eq!(asks(&mut switch, &*screens, SCREEN, now), Start::Wait { reread: false });
    assert!(switch.turning_on(), "and the player hears of it");
    screens.by_hand(false);
    drop(other);
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    assert!(screens.now().on && dir.notes().has(SCREEN));
    switch.finish();
    assert_eq!(screens.now(), OFF);
}

#[test]
fn leaving_takes_over_from_a_window_that_went_without_putting_back() {
    let (dir, screens) = (Dir::new("took-over"), Arc::new(Fake::with(OFF)));
    let answered = Arc::new(AtomicBool::new(false));
    let wake = answered.clone();
    let mut first = HdrSwitch::new(dir.0.clone(), screens.clone(), Arc::new(move || wake.store(true, Ordering::Release)));
    let mut second = dir.switch(&screens);
    let mut now = Instant::now();
    assert_eq!(started(&mut first, &*screens, SCREEN, &mut now), Start::Go);
    assert_eq!(started(&mut second, &*screens, SCREEN, &mut now), Start::Go);
    // The first stream ends while the second still runs, then the second's process is gone.
    answered.store(false, Ordering::Release);
    first.step(true, false, now);
    while !answered.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(screens.now().on);
    drop(second);
    first.finish();
    assert_eq!(screens.now(), OFF);
}

#[test]
fn leaving_gives_the_way_back_its_own_time() {
    /// Before Windows 11 24H2: the request reads as done only once the screen has changed.
    struct Old(Mutex<(bool, Instant)>);
    const TAKES: Duration = Duration::from_millis(600);
    impl Screens for Old {
        fn state(&self, _: &str) -> Result<Option<ScreenHdr>, String> {
            let (wanted, since) = *self.0.lock().unwrap();
            Ok(Some(if wanted == (since.elapsed() >= TAKES) { ON } else { OFF }))
        }
        fn set(&self, _: &str, on: bool) -> Result<(), String> {
            *self.0.lock().unwrap() = (on, Instant::now());
            Ok(())
        }
        fn remote_session(&self) -> bool {
            false
        }
        fn on_battery(&self) -> bool {
            false
        }
    }
    let dir = Dir::new("own-time");
    let screens = Arc::new(Old(Mutex::new((false, Instant::now()))));
    std::thread::sleep(TAKES);
    let mut switch = HdrSwitch::new(dir.0.clone(), screens.clone(), Arc::new(|| {}));
    assert_eq!(asks(&mut switch, &*screens, SCREEN, Instant::now()), Start::Wait { reread: false });
    // Enough for either change, too short for both.
    switch.finish_within(TAKES * 7 / 4);
    assert!(!dir.notes().has(SCREEN), "no note stays that later takes the player's own HDR");
    assert_eq!(screens.state(SCREEN), Ok(Some(OFF)));
}

#[test]
fn a_note_is_never_there_half_written() {
    let dir = Dir::new("whole");
    dir.notes().hold(SCREEN).unwrap();
    let (note, before) = (dir.notes().path(SCREEN, "note"), dir.0.join("before"));
    fs::write(&note, "torn").unwrap();
    fs::hard_link(&note, &before).unwrap();
    dir.notes().write(SCREEN).unwrap();
    assert_eq!(dir.notes().all(), [SCREEN]);
    assert_eq!(fs::read_to_string(&before).unwrap(), "torn", "a finished file took its place, nobody wrote into it");
}
