//! The HDR switch over a fake screen: what is switched, what is put back, and when.

use super::*;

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
        Ok(self.screens.lock().unwrap().iter().find(|(name, _)| *name == screen).map(|(_, state)| *state))
    }

    fn set(&self, screen: &str, on: bool) -> Result<(), String> {
        self.sets.lock().unwrap().push(on);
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

    fn pause(&self, _: Duration) {}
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
        let here = screens.state(screen).unwrap().unwrap().on;
        match switch.start(|| Some(screen.to_owned()), here, *now) {
            Start::Wait { .. } => std::thread::sleep(Duration::from_millis(1)),
            done => return done,
        }
    }
    panic!("the start never ended");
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
    let begun = now;
    assert_eq!(started(&mut switch, &*screens, SCREEN, &mut now), Start::Go);
    assert!(now - begun < SETTLE && !switch.turning_on(), "no wait for a screen that is not switched");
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
    assert_eq!(switch.start(|| Some(SCREEN.to_owned()), true, now), Start::Go);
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
    assert_eq!(switch.start(|| Some(SCREEN.to_owned()), false, now), Start::Wait { reread: false });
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
        match switch.start(|| Some(SCREEN.to_owned()), true, now) {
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
        (Fake::with(ScreenHdr { by_policy: true, ..none }), Refusal::Policy, vec![]),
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
        assert_eq!(switch.start(|| Some(SCREEN.to_owned()), false, now), Start::Refused(refusal.clone()));
        assert_eq!(screens.sets(), sets, "{refusal:?}");
        assert!(dir.notes().all().is_empty(), "{refusal:?}");
        switch.new_start();
        assert!(matches!(switch.start(|| Some(SCREEN.to_owned()), false, now), Start::Wait { .. }));
    }
}

#[test]
fn a_screen_sdl_finds_no_hdr_on_is_put_back_and_said() {
    let (dir, screens) = (Dir::new("unseen"), Arc::new(Fake::with(OFF)));
    let mut switch = dir.switch(&screens);
    let mut now = Instant::now();
    let mut reread = 0;
    let refused = loop {
        now += Duration::from_millis(16);
        match switch.start(|| Some(SCREEN.to_owned()), false, now) {
            Start::Wait { reread: asked } => reread += u32::from(asked),
            done => break done,
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(refused, Start::Refused(Refusal::NoHeadroom));
    assert!((10..=20).contains(&reread), "SDL is told to look again, not with every frame: {reread}");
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
