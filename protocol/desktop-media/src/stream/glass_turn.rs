//! At most one picture on its way to a Wayland desktop's screen.
//!
//! A swapchain holds three pictures or more, and the desktop takes one of them a refresh. A stream
//! with a picture for every refresh fills them as soon as one was late, and they never empty again:
//! every picture then waits behind the ones before it. At 120 fps on a 120 Hz screen that was 24 ms
//! from the decoder to the screen with VRR and 42 ms with V-Sync, where 116 fps took 10.
//!
//! So a present waits until the desktop answered for the one before (`wp_presentation`), and the
//! newest picture there is by then goes out: 14 ms at 120 fps with either. One that comes late moves
//! the ones after it back by as much, up to a refresh. Past that two are there at once, and the older
//! of them gives way. A stream slower than the screen mostly finds the last picture shown already. A
//! picture shown again just for the next one's sake (`even_refresh`) holds nothing up.
//!
//! One at a time is not enough where the desktop needs longer than a refresh for a picture: each one
//! would miss a refresh. KWin plans two refreshes ahead then, which on a fixed 240 Hz screen it always
//! does (`RenderLoopPrivate::scheduleRepaint`). Presents that keep missing the next refresh let a
//! second one on its way, then a third, and if that is not enough either, as many as the swapchain
//! takes. With V-Sync a second one also bridges an uneven network, whose pictures come too late for
//! their refresh and then two at once, more than once a second. That costs a refresh more delay, so
//! only fast screens get a third for it. After a while one at a time is tried again.

/// Switches the turns off with `=0`, for a comparison.
#[cfg(target_os = "linux")]
pub const GLASS_TURN_ENV: &str = "NIGHTJAR_GLASS_TURN";

/// A present on its way.
#[derive(Debug)]
struct Asked {
    at_us: u64,
    /// Since when it could have been made.
    since_us: Option<u64>,
    /// Its picture's number in the stream.
    number: Option<u32>,
    /// No picture waits for it ([`GlassTurn::repeats`]).
    repeat: bool,
}

/// The last presents, and when the screen shows them. Times are µs on the session clock.
#[derive(Debug, Default)]
pub struct GlassTurn {
    /// The presents the desktop has yet to answer for, the newest last.
    asked: Vec<Asked>,
    /// Since when the coming one could have been made, and whether it is a repeat.
    since_us: Option<u64>,
    number: Option<u32>,
    repeat: bool,
    /// When the last one was made, and the mean time between them.
    last_us: Option<u64>,
    apart_us: u64,
    /// When the screen last showed one.
    shown_us: Option<u64>,
    /// The last picture with a number that it showed, and since when that one could have been.
    shown: Option<(u32, u64)>,
    /// Presents in a row without an answer.
    silent: u32,
    /// Presents that could have been made right after a refresh began and missed the next, each
    /// counted `MISS` times, less all others. Not where the pictures themselves came further apart.
    missed: u32,
    /// A refresh got no picture, and none was left out since.
    gap: bool,
    /// Each such pair puts this a second further ahead of now.
    uneven_us: u64,
    /// How many more than one may be on their way.
    more: usize,
    /// When one at a time is tried again, and how long the next wait for that is.
    again_us: u64,
    rest_us: u64,
}

/// A repeat that waits for the screen to have no other picture on its way (µs).
const AGAIN_US: u64 = 500;
/// A picture that missed a refresh is on the screen with the one after. Longer than both and this no
/// present waits: the window is covered, or the desktop forgot to answer (µs).
const SPARE_US: u64 = 4_000;
/// More than the swapchain and the desktop hold.
const KEPT: usize = 8;
/// After so many presents without an answer none waits, until one comes.
const SILENT: u32 = 4;
/// A present that could be made this soon after a refresh began should be on the screen with the next,
/// however long the picture then took to upload and draw (µs).
const AT_ONCE_US: u64 = 1_500;
/// Eight that were not, in a row or more than one in ten of all presents, mean that the desktop needs
/// more of them on their way.
const MISS: u32 = 10;
/// The screen's times vary by this much, or by a 32nd of a refresh. Later than that is a miss: with
/// VRR a desktop that needs just over a refresh for a picture loses some without ever missing a whole
/// one (µs).
const VARIES_US: u64 = 150;
const MISSED: u32 = 8 * MISS;
/// Five do so soon after one at a time was tried again (µs): nothing has changed.
const TRIED: u32 = 5 * MISS;
const TRY_US: u64 = 5_000_000;
/// A refresh without a picture and a picture left out may come as often as this (µs), but for so many
/// more, or so many after such a try.
const PAIR_US: u64 = 1_000_000;
const PAIRS: u64 = 5;
const PAIRS_TRIED: u64 = 2;
/// Each more on its way holds the pictures a refresh longer. More than one is for an uneven network
/// only where they take no longer than this together: from 240 Hz (µs).
const BRIDGE_US: u64 = 8_500;
/// Presents further apart count as this far (µs).
const PAUSE_US: u64 = 50_000;
/// With so many more on their way there are no turns.
const NO_TURNS: usize = 3;
/// One at a time is tried again after this, and then after four times as long each, until it lasted
/// for `LASTED_US` (µs).
const REST_US: u64 = 5_000_000;
const LASTED_US: u64 = 60_000_000;
/// But never later than this, so one bad second does not hold a third one for half an hour (µs).
const LONGEST_US: u64 = 300_000_000;

impl GlassTurn {
    /// The coming present could have been made at `since_us`, but for its turn. None: it says nothing
    /// about how fast the desktop is.
    pub fn since(&mut self, since_us: Option<u64>) {
        self.since_us = since_us;
    }

    /// The coming present shows this picture of the stream; without a call none, but the pointer.
    pub fn shows(&mut self, number: u32) {
        self.number = Some(number);
    }

    /// The coming present shows the last picture again just for the next one to come on time
    /// (`even_refresh`). So that one does not wait for it: the desktop takes it in the repeat's place,
    /// or for the refresh after.
    pub fn repeats(&mut self) {
        self.repeat = true;
    }

    /// A present the desktop is to answer for goes out.
    pub fn presented(&mut self, at_us: u64) {
        self.apart_us = match self.last_us.replace(at_us) {
            Some(last) => (self.apart_us * 7 + at_us.saturating_sub(last).min(PAUSE_US)) / 8,
            None => PAUSE_US,
        };
        if self.asked.len() > self.more {
            self.silent = (self.silent + 1).min(SILENT);
        }
        if self.asked.len() == KEPT {
            self.asked.remove(0);
        }
        self.asked.push(Asked {
            at_us,
            since_us: self.since_us.take(),
            number: self.number.take(),
            repeat: std::mem::take(&mut self.repeat),
        });
    }

    /// The desktop answered for the present made at `asked_us`: it was shown at `glass_us`, or gave
    /// way to a later one, or was shown at a time the desktop does not tell (None).
    pub fn answered(&mut self, asked_us: u64, glass_us: Option<u64>, refresh_us: u64) {
        self.silent = 0;
        let asked = self.asked.iter().find(|asked| asked.at_us == asked_us);
        let since = asked.and_then(|asked| asked.since_us);
        let picture = asked.and_then(|asked| asked.number.zip(asked.since_us));
        self.asked.retain(|asked| asked.at_us > asked_us);
        let Some(glass) = glass_us else { return };
        let last = self.shown_us.replace(glass);
        if self.more > 0 && glass >= self.again_us {
            (self.more, self.missed, self.uneven_us) = (0, 0, 0);
        }
        // How far apart the stream brought the pictures that this one and the last shown are of: one
        // that comes 12 ms after the last may go on the screen 12 ms after it. Those left out in
        // between came as well.
        let before = self.shown;
        self.shown = picture.or(before);
        let came_us = match (before, picture) {
            (Some((last, last_us)), Some((number, us))) => {
                let pictures = number.wrapping_sub(last).clamp(1, KEPT as u32);
                us.saturating_sub(last_us) / u64::from(pictures)
            }
            (None, Some(_)) => refresh_us,
            // One for the pointer: nothing waits behind it.
            (_, None) => refresh_us + refresh_us / 2,
        };
        let varies_us = (refresh_us / 32).max(VARIES_US);
        let missed = |last: u64| glass > last + refresh_us + varies_us;
        self.gap |= last.is_some_and(missed);
        let slow = |last: u64| glass > last + refresh_us.max(came_us) + varies_us;
        let at_once = |last: &u64| since.is_some_and(|since| since <= last + AT_ONCE_US);
        self.missed = if last.filter(at_once).is_some_and(slow) {
            self.missed + MISS
        } else {
            self.missed.saturating_sub(1)
        };
        let enough = if self.tries(glass) { TRIED } else { MISSED };
        if self.missed >= enough && self.more < NO_TURNS {
            self.let_another(glass);
        }
    }

    /// Whether one at a time was tried again just before `now_us`.
    fn tries(&self, now_us: u64) -> bool {
        self.rest_us > 0 && (self.again_us..self.again_us + TRY_US).contains(&now_us)
    }

    fn let_another(&mut self, now_us: u64) {
        if self.more == 0 {
            if now_us > self.again_us + LASTED_US {
                self.rest_us = 0;
            }
            self.rest_us = (self.rest_us * 4).clamp(REST_US, LONGEST_US);
            self.again_us = now_us + self.rest_us;
        }
        (self.more, self.missed) = (self.more + 1, 0);
    }

    /// With V-Sync a picture was left out, as a newer one is there for the same refresh. After a
    /// refresh without any, the network brought them unevenly; alone, there are more pictures than
    /// refreshes.
    pub fn left_out(&mut self, refresh_us: u64, now_us: u64) {
        let more = self.more + 1;
        let costly = more > 1 && more as u64 * refresh_us > BRIDGE_US;
        if !std::mem::take(&mut self.gap) || costly || more == NO_TURNS {
            return;
        }
        self.uneven_us = self.uneven_us.max(now_us) + PAIR_US;
        let pairs = if self.tries(now_us) {
            PAIRS_TRIED
        } else {
            PAIRS
        };
        if self.uneven_us > now_us + pairs * PAIR_US {
            self.uneven_us = 0;
            self.let_another(now_us);
        }
    }

    /// Whether the presents come about as fast as this screen takes them: only those queue up.
    pub fn as_fast_as(&self, refresh_us: u64) -> bool {
        self.last_us.is_some() && self.apart_us < refresh_us + refresh_us / 4
    }

    /// How many presents may be on their way; None: as many as the swapchain takes.
    pub fn at_a_time(&self) -> Option<usize> {
        (self.more < NO_TURNS).then_some(self.more + 1)
    }

    /// When a present may go out that must be the only one on its way, as far as is known at `now_us`.
    pub fn alone_from_us(&self, now_us: u64) -> u64 {
        now_us + if self.asked.is_empty() { 0 } else { AGAIN_US }
    }

    /// Until when the next present waits; None: it goes out now.
    pub fn waits_until_us(&self, refresh_us: u64, now_us: u64) -> Option<u64> {
        if self.silent == SILENT {
            return None;
        }
        // Answered, this one leaves room for another.
        let mut asked = self.asked.iter().rev().filter(|asked| !asked.repeat);
        let asked = asked.nth(self.at_a_time()? - 1)?.at_us;
        let longest = asked + 2 * refresh_us + SPARE_US;
        // A readable Wayland display wakes the loop, even if SDL has no event of
        // its own. Only a missing answer needs a timer.
        (now_us < longest).then_some(longest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// The shortest refresh of a 120 Hz screen, and one picture of a PC that is a little faster.
    const REFRESH: u64 = 8_333;
    const PICTURE: f64 = 8_319.0;
    /// From a present to the desktop's own commit to the screen.
    const DESKTOP_US: u64 = 1_500;

    /// A desktop that keeps the newest picture it got and puts it on the screen when that is free:
    /// at once with VRR, else at the next refresh.
    struct Desktop {
        vrr: bool,
        /// How long it needs for a picture; it works on more than one at a time.
        needs_us: u64,
        waiting: VecDeque<(u64, usize)>,
        last_us: u64,
        /// Pictures on the screen: which, and when.
        shown: Vec<(usize, u64)>,
        answers: VecDeque<(u64, u64)>,
    }

    impl Desktop {
        fn step(&mut self, now: u64) {
            let free = if self.vrr {
                now >= self.last_us + REFRESH
            } else {
                // The step that a refresh begins in.
                now % REFRESH < 50 && now / REFRESH > self.last_us / REFRESH
            };
            if free
                && (self.waiting.front()).is_some_and(|&(at, _)| now >= at + self.needs_us)
                && let Some((at, picture)) = self.waiting.pop_front()
            {
                self.last_us = now;
                self.shown.push((picture, now));
                self.answers.push_back((at, now));
            }
        }
    }

    /// Plays pictures that are ready at `ready`: with the turn, or presenting each one at once into
    /// a queue. Which picture came on the screen when.
    fn play(ready: &[u64], vrr: bool, turns: bool) -> Vec<(usize, u64)> {
        play_on(ready, vrr, turns, DESKTOP_US)
    }

    /// As [`play`], on a desktop that needs this long for a picture.
    fn play_on(ready: &[u64], vrr: bool, turns: bool, needs_us: u64) -> Vec<(usize, u64)> {
        play_drawn(ready, vrr, turns, needs_us, 50)
    }

    /// As [`play_on`], with this long for each picture's upload and drawing.
    fn play_drawn(
        ready: &[u64],
        vrr: bool,
        turns: bool,
        needs_us: u64,
        draw_us: u64,
    ) -> Vec<(usize, u64)> {
        let mut desktop = Desktop {
            vrr,
            needs_us,
            waiting: VecDeque::new(),
            last_us: 0,
            shown: Vec::new(),
            answers: VecDeque::new(),
        };
        let mut turn = GlassTurn::default();
        let mut next = 0;
        // Until when the picture before `next` is drawn, and since when it could have been.
        let mut drawn: Option<(u64, Option<u64>)> = None;
        for now in (0..ready.last().unwrap() + 50_000).step_by(50) {
            desktop.step(now);
            // Read a little later, as the loop sees it.
            while let Some(&(asked, glass)) = desktop.answers.front()
                && now >= glass + 200
            {
                desktop.answers.pop_front();
                turn.answered(asked, Some(glass), REFRESH);
            }
            if let Some((_, since)) = drawn.take_if(|(at, _)| now >= *at) {
                turn.since(since);
                turn.shows(next as u32 - 1);
                turn.presented(now);
                desktop.waiting.push_back((now, next - 1));
            }
            let due = ready[next..].iter().take_while(|&&at| at <= now).count();
            // As `sync_turns` has it with V-Sync.
            let turns = turns && (vrr || turn.as_fast_as(REFRESH)) && turn.at_a_time().is_some();
            let blocked = if turns {
                turn.waits_until_us(REFRESH, now).is_some()
            } else {
                desktop.waiting.len() >= 3
            };
            if due > 0 && !blocked && drawn.is_none() {
                next += if turns { due } else { 1 };
                if turns && due > 1 && !vrr {
                    turn.left_out(REFRESH, now);
                }
                drawn = Some((now + draw_us, turns.then(|| ready[next - 1])));
            }
        }
        desktop.shown
    }

    /// `count` pictures `interval` µs apart, each up to `jitter` later, and one of them `late`.
    fn pictures(count: usize, interval: f64, jitter: f64, late: u64) -> Vec<u64> {
        let mut seed = 1u64;
        let mut last = 0;
        (0..count)
            .map(|n| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let part = (seed >> 33) as f64 / (1u64 << 31) as f64;
                let late = if n == count / 8 { late } else { 0 };
                last =
                    (last + 1).max((10_000.0 + n as f64 * interval + jitter * part) as u64 + late);
                last
            })
            .collect()
    }

    /// The mean delay of the later half's pictures, from ready to the screen.
    fn delay(ready: &[u64], shown: &[(usize, u64)]) -> u64 {
        let late: Vec<_> = (shown.iter())
            .filter(|(picture, _)| *picture >= ready.len() / 2)
            .map(|&(picture, at)| at - ready[picture])
            .collect();
        late.iter().sum::<u64>() / late.len() as u64
    }

    #[test]
    fn a_queue_that_filled_once_empties_again() {
        for vrr in [true, false] {
            let ready = pictures(2_400, PICTURE, 2_000.0, 30_000);
            let queued = delay(&ready, &play(&ready, vrr, false));
            let shown = play(&ready, vrr, true);
            let turned = delay(&ready, &shown);
            assert!(queued > 20_000, "vrr {vrr}: {queued}");
            assert!(turned < 13_000, "vrr {vrr}: {turned}");
            // Some 6 pictures more than refreshes in that time, and the late one's.
            let left_out = ready.len() - shown.len();
            assert!(left_out <= 14, "vrr {vrr}: {left_out}");
        }
    }

    #[test]
    fn the_screen_keeps_its_rhythm_whatever_the_phase() {
        // With V-Sync, pictures that come just as the refresh's deadline passes: not one shown twice
        // for every one left out, but one refresh back for all of them.
        for phase in (0..8_300).step_by(700) {
            let ready: Vec<_> = pictures(1_200, REFRESH as f64, 2_000.0, 0)
                .into_iter()
                .map(|at| at + phase)
                .collect();
            for vrr in [true, false] {
                let shown = play(&ready, vrr, true);
                let long = gaps(&shown);
                assert!(long <= 2, "phase {phase}, vrr {vrr}: {long} gaps");
                assert!(ready.len() - shown.len() <= 2, "phase {phase}, vrr {vrr}");
            }
        }
    }

    /// Refreshes without a new picture.
    fn gaps(shown: &[(usize, u64)]) -> usize {
        (shown.windows(2))
            .filter(|w| w[1].1 - w[0].1 > REFRESH * 3 / 2)
            .count()
    }

    /// `ready` over a network that stands still for 10 ms with one picture in `every`: what was to come
    /// meanwhile comes right after.
    fn stalled(ready: &[u64], every: usize) -> Vec<u64> {
        let (mut until, mut last) = (0, 0);
        (ready.iter().enumerate())
            .map(|(n, &at)| {
                if n % every == every / 2 {
                    until = at + 10_000;
                }
                last = at.max(until).max(last + 300);
                last
            })
            .collect()
    }

    #[test]
    fn a_second_one_bridges_an_uneven_network_with_v_sync() {
        // Ready 5.5 ms after a refresh, the one that stalls misses the next, and the one after it is
        // there too when that is over.
        let ready: Vec<_> = pictures(9_600, REFRESH as f64, 500.0, 0)
            .into_iter()
            .map(|at| at + 4_200)
            .collect();
        for (every, bridged) in [(50, true), (200, false)] {
            let ready = stalled(&ready, every);
            let (queued, shown) = (play(&ready, false, false), play(&ready, false, true));
            let (stalls, gaps) = (ready.len() / every, gaps(&shown));
            let (before, turned) = (delay(&ready, &queued), delay(&ready, &shown));
            if bridged {
                assert!(gaps < stalls / 10, "{gaps} of {stalls}");
                assert!(turned < before + 500, "{before} to {turned}");
            } else {
                // Less than one a second is not worth a refresh more for all the others.
                assert!(gaps >= stalls - 1, "{gaps} of {stalls}");
                assert!(turned + 5_000 < before, "{before} to {turned}");
            }
        }
    }

    #[test]
    fn more_pictures_than_refreshes_need_no_second_one() {
        // 144 fps on 120 Hz: every sixth is left out, and no refresh goes without.
        let ready = pictures(4_800, 6_944.0, 1_000.0, 0);
        let shown = play(&ready, false, true);
        assert!(gaps(&shown) <= 2, "{}", gaps(&shown));
        assert!(delay(&ready, &shown) < 13_000, "{}", delay(&ready, &shown));
    }

    #[test]
    fn slower_pictures_never_wait() {
        let ready = pictures(600, 16_667.0, 3_000.0, 0);
        assert_eq!(play(&ready, true, true), play(&ready, true, false));
        assert_eq!(play(&ready, true, true).len(), ready.len());
    }

    #[test]
    fn a_desktop_that_needs_longer_than_a_refresh_still_shows_a_picture_in_each() {
        // KWin on a screen with a fixed 240 Hz, for one. One at a time would show every second.
        let ways = [
            REFRESH - 800,
            REFRESH + 300,
            REFRESH + 1_000,
            2 * REFRESH + 1_000,
        ];
        for (needs_us, draw_us) in ways.into_iter().flat_map(|us| [(us, 50), (us, 2_500)]) {
            for vrr in [true, false] {
                let ready = pictures(2_400, PICTURE, 2_000.0, 30_000);
                let (queued, shown) = (
                    play_drawn(&ready, vrr, false, needs_us, draw_us),
                    play_drawn(&ready, vrr, true, needs_us, draw_us),
                );
                let which = format!("{needs_us} µs, drawn in {draw_us}, vrr {vrr}");
                // Where it only just makes a refresh, some pictures miss it.
                let least = queued.len() * 39 / 40;
                assert!(shown.len() >= least, "{which}: {}", shown.len());
                let (before, turned) = (delay(&ready, &queued), delay(&ready, &shown));
                assert!(turned <= before, "{which}: {before} to {turned}");
                if needs_us < 2 * REFRESH {
                    assert!(turned + 5_000 < before, "{which}: {before} to {turned}");
                }
            }
        }
    }

    #[test]
    fn one_at_a_time_is_tried_again_and_less_often_each_time() {
        // A busy moment, then a desktop that is quick again.
        let mut turn = GlassTurn::default();
        let (mut glass, mut tries) = (0, Vec::new());
        for n in 0..15_000u64 {
            let one = turn.at_a_time() == Some(1);
            turn.since(Some(glass));
            turn.presented(glass + 300);
            let slow = n < 100 || tries.len() < 3;
            let next = glass + if slow && one { 2 * REFRESH } else { REFRESH };
            turn.answered(glass + 300, Some(next), REFRESH);
            glass = next;
            if one && turn.at_a_time() == Some(2) {
                tries.push(glass);
            }
        }
        assert_eq!(turn.at_a_time(), Some(1));
        let apart: Vec<_> = tries
            .windows(2)
            .map(|w| (w[1] - w[0]) / 1_000_000)
            .collect();
        assert_eq!(apart, [5, 20]);
    }

    /// Presents one after another, each answered before the next.
    struct Row {
        turn: GlassTurn,
        refresh_us: u64,
        /// When the screen last showed one.
        glass_us: u64,
        /// The last picture's number, and since when it could be made; None: not known.
        picture: (u32, Option<u64>),
    }

    impl Row {
        fn of(refresh_us: u64) -> Self {
            let mut row = Self {
                turn: GlassTurn::default(),
                refresh_us,
                glass_us: 1_000_000,
                picture: (0, None),
            };
            row.show(None, 0);
            row
        }

        /// The newest of the pictures, one a refresh, that could be made up to `since_us` after the
        /// last was shown comes on the screen this much later than a refresh after it.
        fn show(&mut self, since_us: Option<u64>, late_us: u64) {
            let upto_us = self.glass_us + since_us.unwrap_or(0);
            let (number, made_us) = self.picture;
            let refreshes = made_us.map(|us| upto_us.saturating_sub(us) / self.refresh_us);
            let more = refreshes.unwrap_or(1).max(1);
            let made_us = made_us.map_or(upto_us, |us| us + more * self.refresh_us);
            let made_us = made_us.min(upto_us);
            self.show_picture(number + more as u32, since_us.map(|_| made_us), late_us);
        }

        fn show_picture(&mut self, number: u32, made_us: Option<u64>, late_us: u64) {
            let at_us = made_us.unwrap_or(0).max(self.glass_us) + 300;
            self.picture = (number, made_us);
            self.turn.since(made_us);
            self.turn.shows(number);
            self.turn.presented(at_us);
            self.glass_us += self.refresh_us + late_us;
            (self.turn).answered(at_us, Some(self.glass_us), self.refresh_us);
        }

        /// How many of them in a row, up to 100, until more may be on their way.
        fn until_more(&mut self, since_us: Option<u64>, late_us: u64) -> Option<usize> {
            let before = self.turn.at_a_time();
            (1..=100).find(|_| {
                self.show(since_us, late_us);
                self.turn.at_a_time() != before
            })
        }

        /// Pictures on time until then.
        fn go_on(&mut self, until_us: u64) {
            while self.glass_us + self.refresh_us < until_us {
                self.show(Some(300), 0);
            }
        }

        /// Pictures on time until one at a time is tried again.
        fn until_one(&mut self) {
            while self.turn.at_a_time() != Some(1) {
                self.show(Some(300), 0);
            }
        }

        /// A picture misses its refresh, as it came late itself, and one is left out after it.
        fn uneven(&mut self) {
            let made_us = self.glass_us + 5_000;
            self.show_picture(self.picture.0 + 1, Some(made_us), self.refresh_us);
            self.turn.left_out(self.refresh_us, self.glass_us + 300);
        }

        /// How many of those, this far apart, until more may be on their way.
        fn uneven_until_more(&mut self, apart_us: u64) -> Option<usize> {
            let before = self.turn.at_a_time();
            (1..=30).find(|_| {
                self.go_on(self.glass_us + apart_us - 2 * self.refresh_us);
                self.uneven();
                self.turn.at_a_time() != before
            })
        }
    }

    #[test]
    fn eight_misses_of_the_desktop_let_another_on_its_way() {
        let whole = REFRESH;
        for (refresh_us, since_us, late_us, more) in [
            (REFRESH, Some(300), whole, true),
            // With VRR it need not be a whole refresh, only more than the times vary.
            (REFRESH, Some(300), 300, true),
            (REFRESH, Some(300), 200, false),
            (2_000, Some(300), 160, true),
            (2_000, Some(300), 140, false),
            // This one came late itself, whatever the desktop did.
            (REFRESH, Some(1_400), whole, true),
            (REFRESH, Some(1_600), whole, false),
            (REFRESH, None, whole, false),
        ] {
            let misses = Row::of(refresh_us).until_more(since_us, late_us);
            let which = format!("{since_us:?} of {refresh_us}, {late_us} late");
            assert_eq!(misses, more.then_some(8), "{which}");
        }
        // Those that give way to a later one are none, and make none good.
        let mut row = Row::of(REFRESH);
        for _ in 0..8 {
            assert_eq!(row.turn.at_a_time(), Some(1));
            row.turn.presented(row.glass_us + 100);
            row.turn.answered(row.glass_us + 100, None, REFRESH);
            row.show(Some(300), REFRESH);
        }
        assert_eq!(row.turn.at_a_time(), Some(2));
        // Eight more, and another. Eight more, and there are no turns.
        assert_eq!(row.until_more(Some(300), REFRESH), Some(8));
        assert_eq!(row.turn.at_a_time(), Some(3));
        assert_eq!(row.until_more(Some(300), REFRESH), Some(8));
        assert_eq!(row.turn.at_a_time(), None);
        assert_eq!(row.turn.waits_until_us(REFRESH, row.glass_us), None);
    }

    #[test]
    fn pictures_that_come_further_apart_let_none() {
        // As at a stream's launch on the TV (26 December 2026): each is there as the screen shows the
        // last one, and is on it as long after that as it came after it.
        for (left_out, more) in [(0, 1), (1, 2)] {
            let mut row = Row::of(REFRESH);
            for n in 1..100 {
                let made_us = row.glass_us + 300;
                row.show_picture(100 + n * (1 + left_out), Some(made_us), 4_000);
            }
            assert_eq!(row.turn.at_a_time().unwrap_or(4) >= 2, more == 2);
        }
    }

    #[test]
    fn a_present_for_the_pointer_may_take_half_a_refresh_more() {
        for (late_us, more) in [(4_300, None), (4_600, Some(8))] {
            let mut row = Row::of(REFRESH);
            row.show(Some(300), 0);
            let found = (1..=100).find(|_| {
                let at_us = row.glass_us + 300;
                row.turn.since(Some(at_us));
                row.turn.presented(at_us);
                row.glass_us += REFRESH + late_us;
                (row.turn).answered(at_us, Some(row.glass_us), REFRESH);
                row.turn.at_a_time() != Some(1)
            });
            assert_eq!(found, more, "{late_us}");
        }
    }

    #[test]
    fn a_miss_now_and_then_lets_none() {
        for (every, more) in [(12, false), (9, true)] {
            let mut row = Row::of(REFRESH);
            for n in 0..500 {
                row.show(Some(300), if n % every == 0 { REFRESH } else { 0 });
            }
            assert_eq!(row.turn.at_a_time() == Some(2), more, "one in {every}");
        }
    }

    #[test]
    fn a_new_try_ends_sooner_but_only_while_it_is_new() {
        // The first new try, 5 s after the second one was let on its way, with some misses just
        // before it: they do nothing, and do not count again.
        let tried = |misses: u64| {
            let mut row = Row::of(REFRESH);
            row.until_more(Some(300), REFRESH);
            let again_us = row.glass_us + 5_000_000;
            row.go_on(again_us - 2 * misses * REFRESH);
            (0..misses).for_each(|_| row.show(Some(300), REFRESH));
            row.go_on(again_us);
            assert_eq!(row.turn.at_a_time(), Some(2));
            row.show(Some(300), 0);
            row.show(Some(300), 0);
            assert_eq!(row.turn.at_a_time(), Some(1));
            row
        };
        assert_eq!(tried(0).until_more(Some(300), REFRESH), Some(5));
        assert_eq!(tried(7).until_more(Some(300), REFRESH), Some(5));
        // It goes well for a while, then not: as if for the first time.
        let mut row = tried(0);
        row.go_on(row.glass_us + 5_100_000);
        assert_eq!(row.until_more(Some(300), REFRESH), Some(8));
        // And the next try is 20 s later, but 5 again after a minute that went well.
        for (well_us, rest_us) in [(40_000_000, 20_000_000), (61_000_000, 5_000_000)] {
            let mut row = tried(0);
            row.go_on(row.glass_us + well_us);
            row.until_more(Some(300), REFRESH);
            let from_us = row.glass_us;
            row.until_one();
            let rested_us = row.glass_us - from_us;
            assert!(rested_us.abs_diff(rest_us) < 2 * REFRESH, "{rested_us}");
        }
    }

    #[test]
    fn a_desktop_that_never_gets_faster_is_asked_every_five_minutes() {
        let mut row = Row::of(REFRESH);
        let mut tries = Vec::new();
        for _ in 0..30 {
            row.until_more(Some(300), REFRESH);
            let from_us = row.glass_us;
            // Nothing in between, but for one that shows when the next try is due.
            row.glass_us = row.turn.again_us - 1;
            row.show(Some(300), 0);
            assert_eq!(row.turn.at_a_time(), Some(1));
            tries.push((row.turn.again_us - from_us) / 1_000_000);
        }
        assert_eq!(tries[..5], [5, 20, 80, 300, 300]);
        assert!(tries[5..].iter().all(|&rest| rest == 300));
    }

    #[test]
    fn a_new_try_counts_an_uneven_network_from_nothing() {
        // On a 240 Hz screen, where a third one is counted for while two are on their way.
        let mut row = Row::of(4_167);
        row.until_more(Some(300), 4_167);
        while row.turn.uneven_us < row.turn.again_us + 2 * PAIR_US {
            row.go_on(row.turn.again_us - 40_000);
            row.uneven();
            assert_eq!(row.turn.at_a_time(), Some(2));
        }
        row.until_one();
        assert_eq!(row.uneven_until_more(40_000), Some(3));
    }

    #[test]
    fn more_than_one_uneven_pair_a_second_lets_another_on_its_way() {
        // Every 0.52 s, the tenth is more than five seconds ahead.
        assert_eq!(Row::of(REFRESH).uneven_until_more(520_000), Some(10));
        assert_eq!(Row::of(REFRESH).uneven_until_more(1_100_000), None);
        // Of a new try, the fourth is more than two. What was ahead before it does not count again.
        for (apart_us, first, then) in [(520_000, 10, 4), (33_333, 6, 3)] {
            let mut row = Row::of(REFRESH);
            assert_eq!(row.uneven_until_more(apart_us), Some(first));
            row.until_one();
            assert_eq!(row.uneven_until_more(apart_us), Some(then));
        }
        // A third one only where both cost less than 8.5 ms, and never the end of the turns.
        for (refresh_us, third) in [
            (16_667, None),
            (REFRESH, None),
            (6_061, None),
            (4_167, Some(3)),
            (2_083, Some(3)),
        ] {
            let mut row = Row::of(refresh_us);
            row.uneven_until_more(33_333);
            assert_eq!(row.turn.at_a_time(), Some(2));
            let more = row
                .uneven_until_more(33_333)
                .map(|_| row.turn.at_a_time().unwrap());
            assert_eq!(more, third, "{refresh_us}");
            assert_eq!(row.uneven_until_more(33_333), None, "{refresh_us}");
        }
        // Left out without a refresh that got none: more pictures than refreshes.
        let mut row = Row::of(REFRESH);
        row.uneven();
        for _ in 0..1_000 {
            row.show(Some(300), 0);
            row.turn.left_out(REFRESH, row.glass_us + 300);
        }
        assert_eq!(row.turn.at_a_time(), Some(1));
    }

    #[test]
    fn pictures_are_fast_soon_after_a_pause_but_not_at_once() {
        let mut row = Row::of(REFRESH);
        for _ in 0..2 {
            let fast = (1..=100).find(|_| {
                row.show(Some(300), 0);
                row.turn.as_fast_as(REFRESH)
            });
            assert!((15..=30).contains(&fast.unwrap()), "{fast:?}");
            row.glass_us += 60_000_000;
            row.show(Some(300), 0);
            // One long gap says nothing yet, but another does.
            row.glass_us += 60_000_000;
            row.show(Some(300), 0);
            row.glass_us += 60_000_000;
            row.show(Some(300), 0);
            assert!(!row.turn.as_fast_as(REFRESH));
        }
    }

    #[test]
    fn only_presents_about_as_fast_as_the_screen_queue_up() {
        for (fps, fast) in [(120.0, true), (100.0, true), (90.0, false), (60.0, false)] {
            let mut turn = GlassTurn::default();
            // The still desktop before it, and a hitch.
            let still = (0..20).map(|n| n * 50_000);
            for at in still.chain(
                pictures(100, 1e6 / fps, 1_500.0, 30_000)
                    .iter()
                    .map(|at| at + 1_000_000),
            ) {
                turn.presented(at);
                turn.answered(at, Some(at + 5_000), REFRESH);
            }
            assert_eq!(turn.as_fast_as(REFRESH), fast, "{fps} fps");
        }
    }

    #[test]
    fn a_turn_sets_one_deadline_for_a_missing_answer_even_on_variable_refresh() {
        let mut turn = GlassTurn::default();
        turn.presented(0);
        turn.answered(0, Some(1_000), REFRESH);
        for asked in [2_000, 20_000] {
            turn.presented(asked);
            let deadline = asked + 2 * REFRESH + SPARE_US;
            assert_eq!(turn.waits_until_us(REFRESH, asked), Some(deadline));
            assert_eq!(turn.waits_until_us(REFRESH, deadline - 1), Some(deadline));
            assert_eq!(turn.waits_until_us(REFRESH, deadline), None);
            turn.answered(asked, Some(asked + 3_000), REFRESH);
            assert_eq!(turn.waits_until_us(REFRESH, asked + 3_000), None);
        }
    }

    #[test]
    fn a_desktop_that_does_not_answer_holds_nothing_up_for_long() {
        let mut turn = GlassTurn::default();
        assert_eq!(turn.waits_until_us(REFRESH, 0), None);
        let mut at = 100_000;
        for _ in 0..=SILENT {
            turn.presented(at);
            let mut now = at;
            while let Some(until) = turn.waits_until_us(REFRESH, now) {
                assert!(until > now);
                now = until;
            }
            assert!(now <= at + 2 * REFRESH + 4_500);
            at = now.max(at + 1);
        }
        assert_eq!(turn.waits_until_us(REFRESH, at), None);
        // An answer for an earlier present says that the desktop answers, but not for the last one.
        turn.answered(at - 50_000, None, REFRESH);
        assert!(turn.waits_until_us(REFRESH, at).is_some());
        turn.answered(at, Some(at + 5_000), REFRESH);
        assert_eq!(turn.waits_until_us(REFRESH, at + 5_000), None);
    }
}
