//! The loop's steps in front of a desktop that takes pictures some milliseconds before each refresh, the
//! newest one or each as soon as it is there, draws them onto the screen with the graphics chip
//! that searches the motion too, and says when it showed them.

use std::time::Duration;

use nightjar_core::frame_gen::{Method, Search, Trial};

use super::*;

/// The desktop's answer after a refresh.
const ANSWERS_US: u64 = 300;
const DRAW_US: u64 = 400;
/// The desktop's own drawing.
const COMPOSES_US: u64 = 700;
/// Parts of a search the desktop's drawing waits for: the one under way and the one behind it.
const BEFORE: u64 = 2;
const STEP_US: u64 = 100;

/// What a desktop takes for the next refresh that is still to be made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Takes {
    /// The newest picture there is, [`Setup::takes_us`] before the refresh.
    Newest,
    /// The newest one as soon as it is there, for the second refresh from then, which it is not to be earlier
    /// than [`Setup::takes_us`] before: one that comes later has to wait for the next refresh. So does KWin
    /// (`RenderLoop`, 6.8) while it reckons with a refresh or more for its own drawing.
    AtOnce,
    /// The screen follows (VRR).
    Follows,
}

#[derive(Clone, Copy, Debug)]
struct Setup {
    fps: u64,
    hz: u64,
    takes: Takes,
    /// What it needs before a refresh.
    takes_us: u64,
    /// Where in a refresh the pictures come, and how unevenly.
    offset_us: u64,
    uneven_us: u64,
    search_us: u64,
    /// The search is handed to the graphics chip in so many.
    parts: u64,
}

#[derive(Default)]
struct Run {
    /// When each picture of the stream was on the screen.
    seen: Vec<Option<u64>>,
    /// Generated ones that were.
    generated: u32,
    searched: u32,
    /// The size searched at in the end.
    edge: u32,
    on: bool,
}

fn play(setup: Setup, pictures: u32, fill: bool) -> Run {
    let refresh = 1_000_000 / setup.hz;
    let period = 1_000_000 / setup.fps;
    let mut own = Presenting::new((), refresh, Method::Automatic);
    let screen = |refreshed_us| Screen {
        refresh_us: refresh,
        shows: if setup.takes == Takes::Follows {
            Shows::Follows
        } else {
            Shows::AtRefresh
        },
        refreshed_us,
    };
    if fill {
        own.shared.tried(Trial {
            search: Search::Shader,
            size: (1920, 1080),
            right: 1.0,
            took: Duration::from_micros(refresh / 8),
        });
        own.shared
            .may_search_at(vec![(1920, 1080), (1280, 720), (960, 540)]);
        own.shared.choose(refresh);
    }
    let arrives = |n: u32| {
        100_000
            + setup.offset_us
            + u64::from(n) * period
            + u64::from(n * 7 % 13) * setup.uneven_us / 12
    };
    // On their way to the screen: the stream's own by number, and when their draw is done.
    let mut queue: Vec<(Option<u32>, u64)> = Vec::new();
    let mut answers: Vec<(Option<u32>, u64)> = Vec::new();
    let mut out = Run {
        seen: vec![None; pictures as usize],
        ..Run::default()
    };
    let (mut next, mut busy_until, mut last, mut shown_us) = (0, 0, 0, 0);
    // The picture whose motion is searched for, with the end of that and of each part.
    let mut searching = None::<(u32, u64, u64)>;
    let mut left_out = false;
    // Until when the loop sleeps if nothing wakes it.
    let mut due = u64::MAX;
    let end = arrives(pictures - 1) + 50_000;
    for now in (0..end).step_by(STEP_US as usize) {
        let grid = (now + setup.takes_us) / refresh * refresh;
        let latch = (now + setup.takes_us) % refresh < STEP_US;
        let (at, takes) = match setup.takes {
            Takes::Follows => (now, now >= shown_us + refresh),
            Takes::Newest => (grid, latch),
            Takes::AtOnce => {
                let at = (now / refresh + 2) * refresh;
                let at = at.max(shown_us + refresh);
                (at, now + setup.takes_us >= at)
            }
        };
        let done = |(_, done): &(Option<u32>, u64)| *done <= now;
        let taken = if !takes {
            None
        } else {
            queue.iter().rposition(done)
        };
        if let Some(taken) = taken {
            let (picture, _) = queue[taken];
            queue.drain(..=taken);
            let mut at = at;
            if let Some((_, end, part)) =
                searching.as_mut().filter(|_| setup.takes != Takes::Follows)
            {
                let begins = (now + BEFORE * *part).min(*end).max(now);
                if begins + COMPOSES_US > at {
                    at += refresh;
                }
                *end += COMPOSES_US;
            }
            match picture {
                Some(number) => out.seen[number as usize] = Some(at),
                None => out.generated += 1,
            }
            shown_us = at;
            answers.push((picture, at));
        }
        let comes = next < pictures && now >= arrives(next);
        let found = searching.is_some_and(|(_, done, _)| now >= done);
        // Only these wake the loop: no answer of the screen does.
        let wakes = comes || found || now >= due;
        if now < busy_until || !wakes {
            continue;
        }
        answers.retain(|&(picture, at)| {
            let told = now >= at + ANSWERS_US;
            match picture {
                Some(number) if told => own.shared.seen(number, at),
                None if told => own.shared.generated_seen(1),
                _ => {}
            }
            !told
        });
        if let Some((number, ..)) = searching.take_if(|_| found) {
            own.shared.motion_found(number, now, refresh);
            own.shared.motion_asked(number);
        }
        own.shared.take_smaller();
        if comes {
            own.uploaded(0);
            own.phase(now, true, false);
            busy_until = now + DRAW_US;
            own.drew(DRAW_US);
            queue.push((Some(next), busy_until));
            let refreshed_us = busy_until / refresh * refresh;
            own.read_screen(screen(Some(refreshed_us)));
            own.presented(
                busy_until,
                Some(Shown {
                    number: next,
                    rtp: (u64::from(next) * period * 9 / 100) as u32,
                    bytes: 0,
                    ready_us: 0,
                }),
            );
            if fill && own.shared.worth_searching(&own.screen) {
                if std::mem::take(&mut left_out) {
                    own.shared.unsearched();
                }
                // Fewer texels take less time.
                let edge = u64::from(own.shared.edge());
                let took = setup.search_us * edge * edge / (1920 * 1920);
                own.shared.motion_begun(next, busy_until);
                searching = Some((next, busy_until + took, took / setup.parts));
                out.searched += 1;
            } else {
                left_out = true;
            }
            last = next;
            next += 1;
        } else if own.begin(now, true, None, None) {
            own.phase(now, false, false);
            busy_until = now + DRAW_US;
            own.drew(DRAW_US);
            if own.in_time(busy_until, None) {
                queue.push((None, busy_until));
                own.presented(busy_until, None);
            } else {
                own.refused(busy_until);
            }
        }
        let after = busy_until.max(now);
        due = own
            .due_us(after, None, Next::ByScreen, false)
            .map_or(u64::MAX, |due| due.max(now + STEP_US));
    }
    assert_eq!(last, pictures - 1);
    out.edge = own.shared.edge();
    out.on = own.shared.on();
    out
}

/// Wherever in a refresh the pictures come, even or not, with a desktop that needs little or much time.
fn setups(fps: u64, hz: u64, takes: Takes) -> impl Iterator<Item = Setup> {
    let refresh = 1_000_000 / hz;
    (0..16).flat_map(move |part| {
        [0, 1_500].into_iter().flat_map(move |uneven_us| {
            [
                (refresh * 2 / 5, refresh * 2 / 5),
                (refresh * 3 / 5, refresh / 6),
                // Where it begins right before each refresh, for the one after.
                (refresh + STEP_US, refresh / 6),
                (refresh * 7 / 5, refresh * 2 / 5),
            ]
            .into_iter()
            .filter(move |&(takes_us, _)| (takes == Takes::AtOnce) == (takes_us >= refresh))
            .map(move |(takes_us, search_us)| Setup {
                fps,
                hz,
                takes,
                takes_us,
                offset_us: refresh * part / 16,
                uneven_us,
                search_us,
                parts: 10,
            })
        })
    })
}

const PICTURES: u32 = 240;

/// How often a picture of the stream comes another number of refreshes after the one before than the
/// stream's rate says.
fn uneven(run: &Run, setup: Setup) -> usize {
    let refresh = 1_000_000 / setup.hz;
    let few = setup.hz / setup.fps;
    let most = setup.hz.div_ceil(setup.fps);
    let seen: Vec<u64> = run.seen.iter().flatten().copied().collect();
    (seen.windows(2))
        .filter(|both| !(few..=most).contains(&((both[1] - both[0] + refresh / 2) / refresh)))
        .count()
}

/// How many pictures of the stream are seen later than without generated ones, or not at all; how many more
/// of them come unevenly; and the share of the free refreshes that is filled.
fn compare(setup: Setup) -> (usize, usize, u64) {
    let (with, without) = (play(setup, PICTURES, true), play(setup, PICTURES, false));
    assert!(with.on && with.edge == 1920, "{setup:?}: {}", with.edge);
    let refresh = 1_000_000 / setup.hz;
    let mut later = 0;
    for both in with.seen.iter().zip(&without.seen) {
        later += match both {
            (Some(with), Some(without)) => {
                assert!(*with <= without + refresh * 3 / 2, "{setup:?}: too late");
                usize::from(with > without)
            }
            (None, Some(_)) => 1,
            _ => 0,
        };
    }
    let more = uneven(&with, setup).saturating_sub(uneven(&without, setup));
    let free = u64::from(PICTURES) * (setup.hz - setup.fps) / setup.fps;
    (later, more, u64::from(with.generated) * 100 / free)
}

/// A desktop that takes the newest picture shows none of the stream's later or less evenly, and loses none.
/// One that begins as soon as there is one does so too, but where they come at the very end of what a refresh
/// takes: there some wait one refresh behind a generated one, never two. Most of the free refreshes are filled.
/// One that takes them all in order is none for frame generation (`linux.rs`).
fn check(fps: u64, hz: u64) {
    for takes in [Takes::Newest, Takes::AtOnce] {
        let runs: Vec<_> = setups(fps, hz, takes)
            .map(|setup| (setup, compare(setup)))
            .collect();
        // Those that change, for the message.
        let (mut later, mut uneven, mut changed) = (0, 0, Vec::new());
        for run in &runs {
            let (_, (more_later, more_uneven, _)) = run;
            later += more_later;
            uneven += more_uneven;
            if more_later + more_uneven > 0 {
                changed.push(run);
            }
        }
        let all = PICTURES as usize * runs.len();
        let most = if takes == Takes::Newest {
            (0, 0)
        } else {
            (all / 25, all / 300)
        };
        assert!(
            later <= most.0 && uneven <= most.1,
            "{takes:?}: {later} later and {uneven} uneven of {all}: {changed:#?}"
        );
        let mut shares: Vec<u64> = runs.iter().map(|(_, (.., share))| *share).collect();
        shares.sort_unstable();
        // 87 are all of them: the first 32 pictures are for learning. In 144 a second one fits now and then.
        let least = if hz.is_multiple_of(fps) { 80 } else { 65 };
        assert!(shares[shares.len() / 4] >= least, "{takes:?}: {shares:?}");
    }
}

/// Handed over in one piece it holds the desktop's drawing up, and pictures of the stream are late.
#[test]
fn a_search_in_one_piece_makes_pictures_late() {
    let later = |parts: u64| -> usize {
        setups(60, 120, Takes::Newest)
            .map(|setup| compare(Setup { parts, ..setup }).0)
            .sum()
    };
    let (one, ten) = (later(1), later(10));
    assert!(one > PICTURES as usize && ten * 20 < one, "{one} {ten}");
}

/// Without refreshes to fill nothing is searched, and no picture is seen later.
#[test]
fn a_screen_without_spare_refreshes_is_left_alone() {
    for (fps, hz) in [(60, 60), (60, 75), (120, 120)] {
        for takes in [Takes::Newest, Takes::AtOnce] {
            for setup in setups(fps, hz, takes) {
                let with = play(setup, 600, true);
                assert!(with.on, "{setup:?}");
                assert_eq!(with.seen, play(setup, 600, false).seen, "{setup:?}");
                assert!(with.searched <= 2, "{}", with.searched);
            }
        }
    }
}

/// A VRR screen has no refreshes to count, and says when it showed a picture all the same.
#[test]
fn a_vrr_screen_shows_pictures_as_before_and_stays_on() {
    for (fps, hz) in [(60, 144), (60, 240)] {
        for setup in setups(fps, hz, Takes::Follows) {
            let setup = Setup {
                takes_us: 0,
                ..setup
            };
            let run = play(setup, 600, true);
            assert!(run.on && run.edge == 1920, "{setup:?}: {}", run.edge);
            let (later, _, share) = compare(setup);
            assert_eq!(later, 0, "{setup:?}");
            // One for each of the stream's at least, less the learning. At 144 Hz 2.8 ms are left over, too
            // little for uneven ones.
            let one_each = 100 * fps / (hz - fps);
            let least = if hz == 240 || setup.uneven_us == 0 {
                one_each * 7 / 10
            } else {
                0
            };
            assert!(share >= least, "{setup:?}: {share} %");
        }
    }
}

#[test]
fn pictures_are_seen_as_before_at_60_in_120() {
    check(60, 120);
}

#[test]
fn pictures_are_seen_as_before_at_30_in_120() {
    check(30, 120);
}

#[test]
fn pictures_are_seen_as_before_at_60_in_144() {
    check(60, 144);
}

#[test]
fn pictures_are_seen_as_before_at_72_in_144() {
    check(72, 144);
}

#[test]
fn pictures_are_seen_as_before_at_60_in_240() {
    check(60, 240);
}

#[test]
fn pictures_are_seen_as_before_at_120_in_240() {
    check(120, 240);
}

const SLOW: Setup = Setup {
    fps: 60,
    hz: 120,
    takes: Takes::Newest,
    takes_us: 3_000,
    offset_us: 2_000,
    uneven_us: 500,
    search_us: 9_000,
    parts: 10,
};

/// A search that is not done in time goes to a smaller size.
#[test]
fn a_search_that_is_late_again_and_again_goes_smaller_first() {
    let run = play(SLOW, 600, true);
    assert!(run.on && run.edge == 1280, "{} {}", run.edge, run.on);
    assert!(run.generated > 300, "{}", run.generated);
}

/// Off only when the smallest is too slow too.
#[test]
fn a_search_that_is_late_at_the_smallest_size_goes_off() {
    let slower = Setup {
        search_us: 60_000,
        ..SLOW
    };
    assert!(!play(slower, 900, true).on);
}
