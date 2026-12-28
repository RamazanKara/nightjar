use std::time::Duration;

use nightjar_core::frame_gen::{Method, Search, Trial};

use super::*;

/// From the present of a picture to its motion.
const SEARCH_US: u64 = 1_500;

fn on(refresh_us: u64, shows: Shows) -> Presenting<()> {
    let mut own = Presenting::new((), refresh_us, Method::Automatic);
    own.screen.shows = shows;
    own.shared.tried(Trial {
        search: Search::Shader,
        size: (1920, 1080),
        right: 1.0,
        took: Duration::from_micros(300),
    });
    assert!(own.shared.choose(refresh_us).is_some());
    (0..LEARN).for_each(|_| own.drew(300));
    own
}

fn picture(number: u32, period_us: u64) -> Shown {
    Shown {
        number,
        rtp: (u64::from(number) * period_us * 9 / 100) as u32,
        bytes: 0,
        ready_us: 0,
    }
}

/// A display at whole multiples of its refresh that takes one present ahead, as the presenter's
/// swap chain does.
struct Display {
    refresh_us: u64,
    shows: Shows,
    free_us: u64,
}

impl Display {
    fn present(&mut self, at_us: u64) -> u64 {
        let seen = match self.shows {
            Shows::AtRefresh => at_us.div_ceil(self.refresh_us) * self.refresh_us,
            _ => at_us,
        }
        .max(self.free_us);
        self.free_us = match self.shows {
            Shows::AtOnce => seen,
            _ => seen + self.refresh_us,
        };
        seen
    }

    /// Whether a present would wait behind another.
    fn full(&self, at_us: u64) -> bool {
        self.shows == Shows::AtRefresh && self.free_us > at_us + self.refresh_us
    }
}

#[derive(Default)]
struct Run {
    seen: Vec<u64>,
    generated: u32,
    refused: u32,
    /// How long after it was asked for each redraw was shown.
    redrawn: Vec<u64>,
}

fn run(
    arrivals: &[u64],
    period_us: u64,
    refresh_us: u64,
    shows: Shows,
    draw_us: u64,
    fill: bool,
) -> Run {
    run_with_redraws(arrivals, period_us, refresh_us, shows, draw_us, fill, None)
}

/// The loop with pictures at `arrivals`: it sleeps until the next picture or `due_us`, and each draw
/// takes `draw_us` of it, in which a picture that comes has to wait. The loop's first draws are of it.
/// With `redraws`, something over the picture changes that often.
fn run_with_redraws(
    arrivals: &[u64],
    period_us: u64,
    refresh_us: u64,
    shows: Shows,
    draw_us: u64,
    fill: bool,
    redraws: Option<u64>,
) -> Run {
    run_held(
        arrivals, period_us, refresh_us, shows, draw_us, fill, redraws, 1,
    )
}

/// [`run_with_redraws`] with fractional V-Sync: the loop holds each picture until `held` refreshes after the
/// last one's, and does nothing else meanwhile, unless frame generation takes the refreshes.
#[allow(clippy::too_many_arguments)]
fn run_held(
    arrivals: &[u64],
    period_us: u64,
    refresh_us: u64,
    shows: Shows,
    draw_us: u64,
    fill: bool,
    redraws: Option<u64>,
    held: u64,
) -> Run {
    let mut redraw_us = redraws.unwrap_or(u64::MAX);
    let every = redraws.unwrap_or(0);
    let mut own = on(refresh_us, shows);
    own.draws = Draws::default();
    let mut display = Display {
        refresh_us,
        shows,
        free_us: 0,
    };
    let mut out = Run::default();
    let mut now = 0;
    for (index, &arrival) in arrivals.iter().enumerate() {
        now = arrival.max(now);
        let number = index as u32;
        own.uploaded(0);
        assert_eq!(own.phase(now, true, false), 0.0);
        now += draw_us;
        own.drew(draw_us);
        if redraw_us <= now {
            out.redrawn.push(now - redraw_us);
            redraw_us += every;
        }
        if held > 1
            && !(fill && own.shared.takes_refreshes(&own.screen))
            && let Some(last) = out.seen.last()
        {
            // Its present opens the turn: just after the refresh before the one it is shown at.
            now = now.max(last + (held - 1) * refresh_us + 1);
        }
        out.seen.push(display.present(now));
        own.screen.refreshed_us =
            (shows == Shows::AtRefresh).then_some(now / refresh_us * refresh_us);
        own.presented(now, Some(picture(number, period_us)));
        let found = now + SEARCH_US;
        let mut searching = true;
        let end = arrivals.get(index + 1).copied().unwrap_or(arrival);
        while fill && now < end {
            if searching && now >= found {
                own.shared.motion_asked(number);
                searching = false;
            }
            let mut redraw_due = redraw_us;
            if redraw_us <= now {
                if let Some(until) = own.redraw_waits_us(now, None) {
                    redraw_due = until;
                } else {
                    own.begin(now, false, None, None);
                    own.phase(now, false, false);
                    now += draw_us;
                    own.drew(draw_us);
                    display.present(now);
                    own.presented(now, None);
                    out.redrawn.push(now - redraw_us);
                    redraw_us += every;
                    continue;
                }
            }
            // The end of the search wakes the loop, as a picture does.
            let due = own
                .due_us(now, None, Next::ByScreen, false)
                .map(|due| due.max(now) + 60);
            let woken = if searching { found } else { end }.min(redraw_due);
            now = due.unwrap_or(woken).min(woken).min(end);
            if now >= end || !own.begin(now, true, None, None) {
                if due.is_none() && !searching && redraw_due >= end {
                    break;
                }
                continue;
            }
            own.phase(now, false, false);
            now += draw_us;
            own.drew(draw_us);
            if !own.in_time(now, None) || display.full(now) {
                own.refused(now);
                out.refused += 1;
                continue;
            }
            display.present(now);
            own.presented(now, None);
            out.generated += 1;
            if redraw_us <= now {
                out.redrawn.push(now - redraw_us);
                redraw_us += every;
            }
        }
    }
    out
}

fn later(with: &Run, without: &Run) -> usize {
    (with.seen.iter().zip(&without.seen))
        .filter(|(with, without)| with > without)
        .count()
}

/// Wherever in a refresh the pictures come, however long the draws take, and from the first picture on.
#[test]
fn no_real_picture_is_put_behind_a_generated_one() {
    for (fps, hz) in [
        (30, 60),
        (30, 120),
        (60, 120),
        (60, 144),
        (60, 240),
        (120, 240),
    ] {
        let (period, refresh) = (1_000_000 / fps, 1_000_000 / hz);
        for shows in [Shows::AtRefresh, Shows::AtOnce, Shows::Follows] {
            for draw_us in [200, 1_000, 3_000, refresh] {
                let mut generated = 0;
                for part in 0..16 {
                    let from = 50_000 / refresh * refresh + part * refresh / 16;
                    let arrivals: Vec<u64> = (0..160).map(|n| from + n * period).collect();
                    let with = run(&arrivals, period, refresh, shows, draw_us, true);
                    let without = run(&arrivals, period, refresh, shows, draw_us, false);
                    assert_eq!(
                        later(&with, &without),
                        0,
                        "{fps} fps on {hz} Hz, {shows:?}, {draw_us} us, {part}/16"
                    );
                    generated += with.generated;
                }
                if shows == Shows::AtRefresh && draw_us == 200 {
                    // Not at every place in the refresh, but nearly.
                    assert!(generated > 16 * 100, "{fps} on {hz}: {generated}");
                }
            }
        }
    }
}

/// Fractional V-Sync holds each picture for its turn, and nothing else is shown meanwhile. It stands aside
/// while the refreshes between are filled, and no picture is shown later than it held them.
#[test]
fn fractional_v_sync_leaves_the_refreshes_to_generated_pictures() {
    for (fps, hz) in [(30, 60), (30, 120), (60, 120), (60, 240)] {
        let (period, refresh, held) = (1_000_000 / fps, 1_000_000 / hz, hz / fps);
        for draw_us in [200, 1_000] {
            let mut generated = 0;
            for part in 0..16 {
                let from = 50_000 / refresh * refresh + part * refresh / 16;
                let arrivals: Vec<u64> = (0..160).map(|n| from + n * period).collect();
                let run = |fill| {
                    let shows = Shows::AtRefresh;
                    run_held(&arrivals, period, refresh, shows, draw_us, fill, None, held)
                };
                let (with, without) = (run(true), run(false));
                assert_eq!(
                    later(&with, &without),
                    0,
                    "{fps} fps on {hz} Hz, {draw_us} us, {part}/16"
                );
                generated += with.generated;
            }
            // Not at every place in the refresh, but nearly, and at 120 Hz with slow draws at almost half.
            let least = if draw_us == 200 { 100 } else { 60 };
            assert!(
                generated > 16 * least,
                "{fps} on {hz}, {draw_us} us: {generated}"
            );
        }
    }
}

/// The hold asks frame generation, or the simulation above would say nothing about a stream.
#[test]
fn the_streams_hold_asks_frame_generation() {
    let pacing = &include_str!("../../render/pacing.rs").replace("\r\n", "\n");
    let from = pacing
        .find("fn vsync_refreshes(")
        .expect("the hold's refreshes");
    let whole = &pacing[from..];
    let end = whole.find("\n    }\n").expect("its end");
    let asks = whole[..end].find("if self.frame_gen_takes_refreshes() {");
    assert!(asks.unwrap() < whole[..end].find("self.held_times()").unwrap());
}

/// A redraw for a text or the overlay is shown soon, but no real picture waits for its refresh.
#[test]
fn no_real_picture_is_put_behind_a_redraw() {
    for (fps, hz) in [(30, 120), (60, 120), (60, 144), (60, 240), (120, 120)] {
        let (period, refresh) = (1_000_000 / fps, 1_000_000 / hz);
        for shows in [Shows::AtRefresh, Shows::Follows] {
            for draw_us in [200, 1_000] {
                for part in 0..16 {
                    let from = 50_000 / refresh * refresh + part * refresh / 16;
                    let arrivals: Vec<u64> = (0..160).map(|n| from + n * period).collect();
                    // At another place between two pictures each time, from the ninth on.
                    let every = Some(from + period * 8 + period * 3 / 7);
                    let with =
                        run_with_redraws(&arrivals, period, refresh, shows, draw_us, true, every);
                    let without = run(&arrivals, period, refresh, shows, draw_us, false);
                    let what = format!("{fps} fps on {hz} Hz, {shows:?}, {draw_us} us, {part}/16");
                    assert_eq!(later(&with, &without), 0, "{what}");
                    assert!(with.redrawn.len() > 5, "{what}: {}", with.redrawn.len());
                    let longest = with.redrawn.iter().max().unwrap();
                    assert!(*longest <= period + draw_us * 2, "{what}: {longest}");
                }
            }
        }
    }
}

#[test]
fn a_redraw_waits_for_no_picture_of_a_stream_that_paused() {
    let mut own = on(8_333, Shows::AtRefresh);
    own.screen.refreshed_us = Some(0);
    for (number, at) in [(0, 1_000), (1, 17_666)] {
        assert_eq!(own.redraw_waits_us(at, None), None, "nothing is known yet");
        own.presented(at, Some(picture(number, 16_666)));
    }
    // Shown at 24 999: one behind it waits for that, and has the refresh at 33 332 to itself.
    assert_eq!(own.redraw_waits_us(18_000, None), Some(17_666 + 8_333));
    assert_eq!(own.redraw_waits_us(26_000, None), None);
    // The next picture is due at 34 332.
    let until = own.redraw_waits_us(33_400, None);
    assert_eq!(until, Some(17_666 + 2 * 16_666));
    assert_eq!(own.redraw_waits_us(until.unwrap(), None), None);
    // One that is here goes first, and nothing waits where nothing is generated.
    assert!(own.redraw_waits_us(26_000, Some(27_000)).is_some());
    own.turn_off(Off::Renderer);
    assert_eq!(own.redraw_waits_us(33_400, None), None);
}

#[test]
fn nothing_is_generated_before_the_time_of_a_draw_is_known() {
    let mut draws = Draws::default();
    for _ in 1..LEARN {
        draws.drew(400);
        assert_eq!(draws.next_us(), None);
    }
    draws.drew(400);
    assert_eq!(draws.next_us(), Some(600));
    // A slow first draw is no longer counted a second later, a slow generated one is.
    draws.drew(20_000);
    assert_eq!(draws.next_us(), Some(30_000));
    (0..DRAWS).for_each(|_| draws.drew(400));
    assert_eq!(draws.next_us(), Some(600));
    draws.generated(9_000);
    (0..DRAWS).for_each(|_| draws.forget_slowly());
    assert!(draws.next_us() > Some(7_500));
}

#[test]
fn a_draw_that_missed_its_refresh_is_not_presented() {
    let mut own = on(8_333, Shows::AtRefresh);
    own.screen.refreshed_us = Some(0);
    for (number, at) in [(0, 1_000), (1, 17_666)] {
        own.presented(at, Some(picture(number, 16_666)));
    }
    own.shared.motion_asked(1);
    // Shown at 24 999, so the one at 33 332 is free and the one after is the next picture's.
    let due = own.due_us(20_000, None, Next::ByScreen, false).unwrap();
    assert!((25_000..33_332).contains(&due), "{due}");
    assert!(own.begin(due, true, None, None));
    assert!(own.in_time(due + 500, None));
    assert!(!own.in_time(33_400, None));
    // The platform that chose the refresh itself says so itself.
    assert!(own.begin(due, true, None, Some(true)));
    assert!(own.in_time(33_400, None));
}

#[test]
fn an_uploaded_picture_is_not_moved_by_the_motion_of_the_one_before() {
    let mut own = on(8_333, Shows::AtOnce);
    for (number, at) in [(0, 0), (1, 33_333)] {
        own.presented(at, Some(picture(number, 33_333)));
    }
    own.shared.motion_asked(1);
    assert!(own.phase(43_000, false, false) > 0.0);
    // The next is uploaded, and the display refuses it: what is drawn meanwhile is that one.
    own.uploaded(0);
    assert_eq!(own.phase(52_000, false, false), 0.0);
    assert!(!own.begin(52_000, true, None, None));
    assert_eq!(own.due_us(52_000, None, Next::ByScreen, true), None);
    own.presented(52_500, None);
    own.presented(60_000, Some(picture(2, 33_333)));
    own.shared.motion_asked(2);
    assert!(own.phase(70_000, false, false) > 0.0);
}

#[test]
fn a_refused_refresh_is_not_tried_again() {
    let mut own = on(8_333, Shows::AtOnce);
    for (number, at) in [(0, 0), (1, 33_333)] {
        own.presented(at, Some(picture(number, 33_333)));
    }
    own.shared.motion_asked(1);
    assert!(own.begin(42_000, true, None, None) && own.filling());
    own.refused(42_100);
    assert!(!own.filling() && !own.begin(42_200, true, None, None));
    assert_eq!(
        own.due_us(42_200, None, Next::ByScreen, false),
        Some(42_100 + 8_333)
    );
    assert!(own.begin(50_500, true, None, None));
}

#[test]
fn residual_presents_exclude_refusals_and_fallbacks() {
    let mut own = on(8_333, Shows::AtOnce);
    own.presented(0, Some(picture(0, 33_333)));
    own.presented(33_333, Some(picture(1, 33_333)));
    own.shared.motion_asked(1);
    let plan = Plan::Residual(1.0);
    assert!(own.draw_phase(42_000, false, plan) > 2.0);
    own.refused(42_000);
    assert_eq!(own.residual_shown(42_100), None);
    assert_eq!(own.residual_shown(50_500), Some(0.0));
    own.begin(50_500, true, None, None);
    assert_eq!(own.residual_draw, 0.0);
    assert!(own.draw_phase(50_500, false, plan) > 2.0);
    own.drawn_as_it_came(50_500);
    own.presented(50_500, None);
    assert_eq!(own.residual_presents, 0);
    assert_eq!(own.residual_shown(58_833), Some(0.0));
    assert!(own.draw_phase(58_833, false, plan) > 2.0);
    own.presented(58_833, None);
    assert_eq!(own.residual_presents, 1);
    assert_eq!(own.residual_shown(67_166), Some(1.0));
    own.draw_phase(67_166, false, Plan::Residual(0.5));
    own.refused(67_166);
    assert_eq!(own.residual_shown(75_500), Some(1.0));
    own.draw_phase(75_500, false, Plan::CameraOnly);
    own.presented(75_500, None);
    assert_eq!(own.residual_shown(83_833), Some(0.0));
    assert_eq!(own.draw_phase(83_833, true, plan), 0.0);
    assert!(
        own.summary()
            .ends_with("1 residual plans filtered, 4 residual draw attempts, 1 residual presents")
    );
}

#[test]
fn only_a_pass_with_nothing_else_to_show_fills_a_refresh() {
    let mut own = on(8_333, Shows::AtOnce);
    for (number, at) in [(0, 0), (1, 33_333)] {
        own.presented(at, Some(picture(number, 33_333)));
    }
    assert!(!own.begin(42_000, true, None, None), "no motion yet");
    let again = |polls| own.due_us(42_000, None, Next::ByScreen, polls);
    assert_eq!(again(true), Some(43_000));
    assert_eq!(again(false), None, "the end of the search wakes the loop");
    own.shared.motion_asked(1);
    assert!(!own.begin(42_000, false, None, None));
    assert!(!own.begin(42_000, true, Some(42_100), None));
    assert!(own.begin(42_000, true, None, None));
    let raw = own.phase(42_000, false, false);
    assert!(raw > 0.0);
    assert_eq!(
        own.draw_phase(42_000, false, Plan::Residual(0.5)),
        2.0 + raw * 0.5
    );
    assert_eq!(own.draw_phase(42_000, false, Plan::CameraOnly), 0.0);
    // Motion cover moves the picture itself.
    assert_eq!(own.phase(42_000, false, true), 0.0);
    own.set_aside();
    assert!(!own.begin(42_000, true, None, Some(true)));
    assert!(
        own.shared
            .take_notice()
            .is_some_and(|said| said.contains("split screen"))
    );
    own.set_aside();
    assert!(own.shared.take_notice().is_none(), "once");
}

#[test]
fn a_platform_that_knows_the_refreshes_decides() {
    let mut own = on(8_333, Shows::AtRefresh);
    for (number, at) in [(0, 0), (1, 33_333)] {
        own.presented(at, Some(picture(number, 33_333)));
    }
    assert_eq!(
        own.due_us(34_000, None, Next::At(Some(40_000)), true),
        Some(40_000)
    );
    assert_eq!(own.due_us(34_000, None, Next::At(None), true), None);
    assert!(own.begin(34_000, true, None, Some(true)));
    assert!(!own.begin(42_000, true, None, Some(false)));
}

#[test]
fn the_pcs_clock_is_counted_on_past_its_end() {
    let mut clock = HostClock::default();
    let first = clock.us(u32::MAX - 700);
    assert_eq!(clock.us(799), first + 16_666);
    assert_eq!(clock.us(u32::MAX - 700), first);
}

/// A game of its own rate in a stream, on a V-Sync display.
struct Game {
    /// Which of the game's pictures each of the stream's shows, and when the game made each.
    sent: Vec<usize>,
    made_us: Vec<u64>,
}

const STREAM_US: u64 = 16_667;

impl Game {
    fn new(periods: impl Iterator<Item = u64>, pictures: usize) -> Self {
        let mut made_us = vec![0];
        for period in periods {
            made_us.push(made_us[made_us.len() - 1] + period);
            if made_us[made_us.len() - 1] > STREAM_US * (pictures as u64 + 8) {
                break;
            }
        }
        let sent = (0..pictures as u64)
            .map(|n| {
                made_us
                    .iter()
                    .filter(|&&made| made <= n * STREAM_US)
                    .count()
                    - 1
            })
            .collect();
        Self { sent, made_us }
    }

    fn steady(fps: u64) -> Self {
        Self::new(std::iter::repeat(1_000_000 / fps), 300)
    }

    /// The game's time on the screen at every refresh, on average 50 times a second and more, from the
    /// moment everything is learned; and when each picture of the stream was seen.
    fn play(&self, refresh_us: u64, sizes: bool, fill: bool) -> (Vec<(u64, f64)>, Vec<u64>) {
        let mut own = on(refresh_us, Shows::AtRefresh);
        let (mut seen, mut screen): (Vec<u64>, Vec<(u64, f64)>) = (Vec::new(), Vec::new());
        // What the held picture shows, and what the one before did.
        let (mut new, mut old) = (0usize, 0usize);
        let mut free_us = 0;
        let mut show = |at: u64, time: f64, own: bool| {
            let shown = (at.div_ceil(refresh_us) * refresh_us).max(free_us);
            free_us = shown + refresh_us;
            screen.push((shown, time));
            if own {
                seen.push(shown);
            }
        };
        for (n, &shows) in self.sent.iter().enumerate() {
            let number = n as u32;
            let mut now = 100_000 + n as u64 * STREAM_US + 900;
            let again = n > 0 && shows == self.sent[n - 1];
            let mut came = picture(number, STREAM_US);
            came.bytes = match (sizes, again) {
                (false, _) => 0,
                (_, true) => 30_000,
                _ => 90_000,
            };
            own.screen.refreshed_us = Some(now / refresh_us * refresh_us);
            let at = |phase: f32, new: usize, old: usize| {
                let (new, old) = (self.made_us[new] as f64, self.made_us[old] as f64);
                new + f64::from(phase) * (new - old)
            };
            own.uploaded(came.bytes);
            let phase = own.phase(now, true, false);
            now += 300;
            // A new picture taken for a repeat is moved on by the motion of the one before.
            let past = self.made_us[new] - self.made_us[old];
            show(
                now,
                self.made_us[shows] as f64 + f64::from(phase) * past as f64,
                true,
            );
            own.presented(now, Some(came));
            if !again {
                (new, old) = (shows, new);
            }
            now += SEARCH_US;
            if n > 0 {
                own.shared
                    .compared(number, if again { 0.0 } else { 0.4 }, 0.0);
            }
            let end = 100_000 + (n as u64 + 1) * STREAM_US + 900;
            while let Some(due) = own
                .due_us(now, None, Next::ByScreen, false)
                .filter(|_| fill)
            {
                now = due.max(now) + 60;
                if now >= end || !own.begin(now, true, None, None) {
                    break;
                }
                let phase = own.phase(now, false, false);
                now += 300;
                assert!(own.in_time(now, None));
                show(now, at(phase, new, old), false);
                own.presented(now, None);
            }
        }
        let from = 100_000 + 40 * STREAM_US;
        screen.retain(|(shown, _)| *shown >= from);
        (screen, seen)
    }
}

/// How far the steps from refresh to refresh are from the time between them, on average in us.
fn unevenness(screen: &[(u64, f64)], refresh_us: u64) -> f64 {
    let (first, last) = (screen[0].0, screen[screen.len() - 1].0);
    let at = |time: u64| {
        screen
            .iter()
            .rev()
            .find(|(shown, _)| *shown <= time)
            .unwrap()
            .1
    };
    let steps: Vec<f64> = (first..last)
        .step_by(refresh_us as usize)
        .map(|time| (at(time + refresh_us) - at(time) - refresh_us as f64).abs())
        .collect();
    steps.iter().sum::<f64>() / steps.len() as f64
}

fn back(screen: &[(u64, f64)]) -> usize {
    screen
        .windows(2)
        .filter(|two| two[1].1 < two[0].1 - 200.0)
        .count()
}

#[test]
fn a_game_slower_than_the_stream_moves_evenly() {
    for (hz, refresh_us) in [(60, 16_667), (120, 8_333), (144, 6_944)] {
        for fps in [30, 40, 45] {
            for sizes in [true, false] {
                let game = Game::steady(fps);
                let (held, plain) = game.play(refresh_us, sizes, false);
                let (moved, seen) = game.play(refresh_us, sizes, true);
                let name = format!("{fps} in 60 on {hz} Hz, sizes {sizes}");
                assert_eq!(seen, plain, "{name}: a picture of the stream is later");
                assert_eq!(back(&moved), 0, "{name}: steps back");
                // Without any of it: the same pictures, each as it came.
                let still: Vec<_> = held
                    .iter()
                    .map(|&(shown, _)| {
                        let n = seen.iter().position(|&at| at == shown).unwrap();
                        (shown, game.made_us[game.sent[n]] as f64)
                    })
                    .collect();
                let (with, without) = (
                    unevenness(&moved, refresh_us),
                    unevenness(&still, refresh_us),
                );
                assert!(
                    with < without * 0.8,
                    "{name}: {with:.0} us, was {without:.0}"
                );
            }
        }
    }
}

/// Between 25 and 60 fps from picture to picture: with the sizes nearly every repeat is known at once.
#[test]
fn an_uneven_game_moves_evener_and_hardly_ever_back() {
    let mut seed = 5u32;
    let periods = std::iter::from_fn(|| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        Some(16_667 + u64::from(seed >> 16) % 23_333)
    });
    let game = Game::new(periods, 600);
    for (hz, refresh_us) in [(60, 16_667), (120, 8_333), (144, 6_944)] {
        let (moved, seen) = game.play(refresh_us, true, true);
        let (_, plain) = game.play(refresh_us, true, false);
        assert_eq!(seen, plain, "{hz} Hz: a picture of the stream is later");
        let still: Vec<_> = seen
            .iter()
            .zip(&game.sent)
            .skip(41)
            .map(|(&shown, &shows)| (shown, game.made_us[shows] as f64))
            .collect();
        let (with, without) = (
            unevenness(&moved, refresh_us),
            unevenness(&still, refresh_us),
        );
        assert!(
            with < without * 0.8,
            "{hz} Hz: {with:.0} us, was {without:.0}"
        );
        assert!(
            back(&moved) * 20 < moved.len(),
            "{hz} Hz: {} of {}",
            back(&moved),
            moved.len()
        );
    }
}

/// The view stops: the last picture is sent again and again, and shown as it is from the second on.
#[test]
fn a_view_that_stops_does_not_run_on() {
    for fps in [60, 30] {
        let period = 1_000_000 / fps;
        let mut game = Game::steady(fps);
        let stop = 200;
        for n in stop..300 {
            game.sent[n] = game.sent[stop];
        }
        let (screen, _) = game.play(8_333, true, true);
        let end = game.made_us[game.sent[stop]] as f64;
        let stopped = 100_000 + stop as u64 * STREAM_US;
        for &(shown, time) in screen.iter().filter(|(shown, _)| *shown > stopped) {
            assert!(
                time <= end + period as f64 + 1.0,
                "{fps}: at most one period too far"
            );
            if shown > stopped + 3 * period + 20_000 {
                assert_eq!(time, end, "{fps}: at rest");
            }
        }
    }
}

/// A desktop with VRR for every full-screen window: V-Sync is chosen, and still each present makes its
/// refresh. A 60 fps stream has nothing free on such a 120 Hz screen, and that is said.
#[test]
fn a_screen_that_follows_in_spite_of_v_sync_is_found_out() {
    let play = |follows: bool| {
        let mut own = on(8_333, Shows::AtRefresh);
        let (mut generated, mut said) = (0, Vec::new());
        for n in 0..400u32 {
            // Up to 1.2 ms from the PC's rhythm, as measured, and well after a refresh.
            let at = 1_003_000 + u64::from(n) * 16_666 + u64::from(n * 7 % 13) * 100;
            let refresh = if follows {
                at - 10_000
            } else {
                at / 8_333 * 8_333
            };
            own.uploaded(0);
            own.phase(at, true, false);
            own.read_screen(Screen {
                refresh_us: 8_333,
                shows: Shows::AtRefresh,
                refreshed_us: Some(refresh),
            });
            own.presented(at, Some(picture(n, 16_667)));
            own.shared.motion_asked(n);
            if n > 20
                && own
                    .due_us(at + 1_500, None, Next::ByScreen, false)
                    .is_some()
            {
                generated += 1;
                own.phase(at + 8_400, false, false);
                own.presented(at + 8_400, None);
            }
            said.extend(own.shared.take_notice());
        }
        (own.screen.shows, generated, said.len())
    };
    assert_eq!(play(true), (Shows::Follows, 0, 1));
    let (shows, generated, said) = play(false);
    assert!(
        shows == Shows::AtRefresh && generated > 300 && said == 0,
        "{generated} {said}"
    );
}

/// A game at half the stream's rate: the pictures sent again are the stream's too, and a redraw waits for
/// them as for new ones.
#[test]
fn a_redraw_waits_for_the_pictures_of_a_slower_game_too() {
    let mut own = on(8_333, Shows::AtRefresh);
    own.screen.refreshed_us = Some(0);
    let mut at = 0;
    for n in 0..41 {
        at = 1_000 + u64::from(n) * 16_666;
        own.uploaded(0);
        own.phase(at, true, false);
        own.presented(at, Some(picture(n, 16_666)));
        own.shared.motion_asked(n);
        own.shared.compared(n, f32::from(n % 2 == 0), 0.0);
    }
    // The last one is new, and the next, due in 16.7 ms, shows it again.
    own.uploaded(0);
    at += 16_666;
    own.phase(at, true, false);
    own.presented(at, Some(picture(41, 16_666)));
    own.shared.compared(41, 0.0, 0.0);
    assert!(
        own.redraw_waits_us(at + 16_000, None).is_some(),
        "the next is due"
    );
    assert_eq!(own.redraw_waits_us(at + 2 * 16_666, None), None, "paused");
}

#[test]
fn a_repeat_or_skip_invalidates_the_pair_for_motion_cover() {
    let mut own = on(8_333, Shows::AtOnce);
    for (number, again, expected) in [
        (1, false, false),
        (2, false, true),
        (3, true, false),
        (4, false, false),
        (5, false, true),
        (7, false, false),
    ] {
        let time = number as u64 * 16_667;
        own.shared.schedule.picture(number, time, time, 0, again);
        own.shared.schedule.told(number, again);
        assert_eq!(
            own.shared.schedule.adjacent_pair(),
            expected,
            "frame {number}"
        );
    }
}
