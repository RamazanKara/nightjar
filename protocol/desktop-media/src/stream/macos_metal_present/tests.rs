//! `OneWaiting`, alone and in a simulated Mac display around the real decision code: the skip rule
//! (`SkippedPicture`), the client's phase reports (`Phase`) and the PC's phase lock (`PhaseLock`).
//!
//! The display and the arrivals are a model, so its numbers compare two ways of presenting. They
//! are no measurement of a Mac.

use std::collections::VecDeque;
use std::time::Duration;

use rubylight_protocol::phase_lock::PhaseLock;

use super::depth::{Depth, Reserve, Watch};
use super::lead::{Lead, Told};
use super::{Fixed, Follows, OneWaiting, PRESENT_LEAD_US, Turn};
use crate::config::FramePacing;
use crate::stream::phase::{Phase, aimed};
use crate::stream::present::{
    PacingMode, REFUSED_HOLD, SkippedPicture, deadline_before_refresh, phase_lock_aim_us,
    skips_instead_of_waiting, take_over_kept,
};

const HOLD: Option<Duration> = Some(REFUSED_HOLD);
/// A refresh at 1 s and 60 Hz.
const AT_60: (i64, i64) = (1_000_000, 16_666_667);

#[test]
fn the_flush_and_present_time_stays_comparable_across_builds() {
    let mut one = OneWaiting::default();
    one.drew(800, 1_900);
    one.drew(950, 1_400);
    let tally = one.take_tally();
    assert_eq!(
        (tally.longest_draw_us, tally.longest_full_draw_us),
        (950, 1_900)
    );
}

#[test]
fn a_picture_too_early_even_after_drawing_can_skip_the_draw() {
    let mut one = OneWaiting::default();
    one.presented(1_001_000, AT_60, None);
    one.draw_us = 700;
    assert!(one.skip_draw(1_009_333, HOLD, None));
    assert_eq!(one.refused_at_us(1_009_333), 1_010_033);
    one.draw_us = 4_000;
    assert!(!one.skip_draw(1_005_000, HOLD, None));
    one.draw_us = 700;
    // A picture near the edge of its hold can still make it by the end of the draw.
    assert_eq!(one.turn(1_011_500, HOLD), Turn::NextPicture);
    assert!(!one.skip_draw(1_011_500, HOLD, None));
    assert_eq!(one.turn(1_011_800, HOLD), Turn::At(1_013_666));
    // A kept picture retried after the desktop goes still waits its turn.
    assert!(!one.skip_draw(1_009_333, None, None));
    let fill = super::Fill {
        begin_us: 1_025_000,
        latest_us: 1_030_333,
        shown_at_us: 1_033_333,
    };
    assert!(!one.skip_draw(fill.latest_us, None, Some(fill)));
    assert!(one.skip_draw(fill.latest_us + 1, None, Some(fill)));
}

#[test]
fn of_a_burst_within_one_refresh_only_the_first_picture_is_presented() {
    let mut one = OneWaiting::default();
    assert_eq!(one.turn(1_001_000, HOLD), Turn::Now, "nothing waits yet");
    one.presented(1_001_000, AT_60, None);
    // It shows at the refresh 16.667 ms after the first.
    assert_eq!(one.turn(1_003_000, HOLD), Turn::NextPicture);
    assert_eq!(one.turn(1_004_500, HOLD), Turn::NextPicture);
    assert_eq!(
        one.turn(1_004_500, None),
        Turn::At(1_013_666),
        "one that waits its turn waits until the display took the last"
    );
    assert_eq!(
        one.turn(1_012_000, HOLD),
        Turn::At(1_013_666),
        "within its hold"
    );
    assert_eq!(one.turn(1_013_666, HOLD), Turn::Now, "the display took it");
}

#[test]
fn a_picture_presented_too_late_for_a_refresh_waits_for_the_one_after() {
    let mut one = OneWaiting::default();
    one.presented(1_016_666 - PRESENT_LEAD_US as u64 + 100, AT_60, None);
    assert_eq!(one.turn(1_020_000, None), Turn::At(1_030_333));
    let mut quick = OneWaiting::new(Some(1_000));
    quick.presented(1_016_666 - PRESENT_LEAD_US as u64 + 100, AT_60, None);
    assert_eq!(quick.turn(1_020_000, None), Turn::Now, "a run's own lead");
}

#[test]
fn a_queue_that_was_let_grow_is_waited_out_and_never_counts_past_metals_three_drawables() {
    let mut one = OneWaiting::default();
    for _ in 0..3 {
        one.presented(1_001_000, AT_60, None);
    }
    assert_eq!(one.turn(1_001_000, None), Turn::At(1_046_999));
    for _ in 0..20 {
        one.presented(1_001_000, AT_60, None);
    }
    assert_eq!(one.turn(1_001_000, None), Turn::At(1_046_999));
    one.restart();
    assert_eq!(one.turn(1_001_000, None), Turn::Now, "another display");
}

/// The display link's period is rounded and its times move by some microseconds: over an hour of
/// presents neither may add up to a wait.
#[test]
fn small_errors_of_the_refresh_times_do_not_add_up() {
    let mut one = OneWaiting::default();
    let period_ns = 8_333_333_i64;
    for picture in 0..432_000_i64 {
        let refresh_us = 1_000_000 + picture * period_ns / 1000;
        let wobble_us = [0, 40, -40, 15][(picture % 4) as usize];
        let issued_us = (refresh_us + 1_000) as u64;
        assert_eq!(one.turn(issued_us, HOLD), Turn::Now, "picture {picture}");
        // Reported a little longer than it is.
        one.presented(issued_us, (refresh_us + wobble_us, period_ns + 400), None);
    }
}

/// How the client presents.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Presents {
    /// Behind up to two others, as Metal queues them. The phase lock aims at the refresh.
    Queued,
    /// `OneWaiting`, the phase lock aimed at the refresh.
    OneAtRefresh,
    /// `OneWaiting`, the phase lock aimed at the deadline before the refresh.
    One,
}

#[derive(Clone, Copy, Debug)]
struct Setup {
    hz: f64,
    fps: f64,
    /// Whether a picture starts a pass of the loop, or waits for the display link's next one, as
    /// it did on iOS and tvOS.
    woken: bool,
    presents: Presents,
    /// How long before a refresh a present really has to go out.
    lead_us: u64,
    /// Whole refreshes the display adds before a picture is on the screen.
    late: u64,
    /// Whether the display tells when it showed a picture.
    tells: bool,
    /// Median and sigma of the lognormal delay on the way, ms: a cable's or Wi-Fi's.
    jitter: (f64, f64),
}

const CABLE: (f64, f64) = (0.8, 0.5);
const WIFI: (f64, f64) = (2.0, 0.6);
/// From the picture's wake-up to its present.
const DRAW_US: u64 = 700;
/// Refresh times are whole microseconds here and in `OneWaiting`, so a picture may go out this
/// little before the refresh that shows the last one.
const ROUNDING_US: u64 = 2;
/// From a refresh to the display link's call.
const TICK_US: u64 = 300;
/// From a refresh to Metal's call that tells about it.
const TOLD_US: u64 = 3_000;
/// When the one stall of 50 ms ends. The lock has long settled by then.
const STALL_END_US: u64 = 30_000_000;
const END_US: u64 = 60_000_000;

struct Random(u64);

impl Random {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let (a, b) = (self.unit().max(1e-12), self.unit());
        (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
    }
}

/// The PC: captures at its own rate, or as the phase lock asks once it has a report.
struct Pc {
    lock: PhaseLock,
    random: Random,
    setup: Setup,
    capture_ns: f64,
    last_ready_us: u64,
}

impl Pc {
    fn next_ready_us(&mut self) -> u64 {
        let nominal_ns = 1e9 / self.setup.fps;
        let refresh_ns = 1e9 / self.setup.hz;
        let spare = (self.setup.hz / self.setup.fps).round() - 1.0;
        let interval_ns = if self.lock.locked() {
            self.lock.next_interval_ns(nominal_ns as i64) as f64 + spare * refresh_ns
        } else {
            nominal_ns
        };
        // Its clock runs 40 ppm slow against the display's.
        self.capture_ns += interval_ns * 1.000_04;
        let (median, sigma) = self.setup.jitter;
        let late_ms = 5.0 + median * (sigma * self.random.normal()).exp();
        let mut ready_us = (self.capture_ns / 1e3 + late_ms * 1e3) as u64;
        if (STALL_END_US - 50_000..STALL_END_US).contains(&ready_us) {
            ready_us = STALL_END_US;
        }
        // What queued up comes 1.5 ms apart.
        self.last_ready_us = ready_us.max(self.last_ready_us + 1_500);
        self.last_ready_us
    }
}

#[derive(Clone, Copy, Debug)]
struct Shown {
    ready_us: u64,
    shown_us: u64,
}

#[derive(Debug, Default)]
struct Outcome {
    shown: Vec<Shown>,
    /// The most pictures in front of the display at once, the one just presented included.
    waiting: usize,
    /// The most of them once the first two seconds were over.
    waiting_later: usize,
    /// The reserve at the end, and when a second picture was first let wait.
    reserve: Reserve,
    second_picture_us: Option<u64>,
    /// When a new way to the screen was learned.
    learned_us: Vec<u64>,
}

impl Outcome {
    fn part(&self, from_us: u64, to_us: u64) -> &[Shown] {
        let at = |us| self.shown.partition_point(|s| s.ready_us < us);
        &self.shown[at(from_us)..at(to_us)]
    }

    /// Mean time from decoded to on the screen, ms.
    fn delay_ms(&self, from_us: u64, to_us: u64) -> f64 {
        let part = self.part(from_us, to_us);
        let total: u64 = part.iter().map(|s| s.shown_us - s.ready_us).sum();
        total as f64 / part.len() as f64 / 1e3
    }

    /// Pictures not held for as many refreshes as the stream's rate asks for, in percent.
    fn uneven(&self, setup: Setup, from_us: u64, to_us: u64) -> f64 {
        let part = self.part(from_us, to_us);
        let per = (setup.hz / setup.fps).round();
        let uneven = part
            .windows(2)
            .filter(|pair| {
                let held_us = (pair[1].shown_us - pair[0].shown_us) as f64;
                (held_us * setup.hz / 1e6).round() != per
            })
            .count();
        uneven as f64 * 100.0 / (part.len() - 1) as f64
    }
}

#[derive(Clone, Copy)]
struct Picture {
    ready_us: u64,
    sampled: bool,
}

/// The render loop: a picture wakes it, or the display link does, and it takes the newest one.
fn simulate(setup: Setup) -> Outcome {
    simulate_then(setup, None)
}

/// The display is another one from a time on: its `lead_us` and `late`.
fn simulate_then(setup: Setup, change: Option<(u64, u64, u64)>) -> Outcome {
    let display = |now_us: u64| match change {
        Some((from_us, lead_us, late)) if now_us >= from_us => (lead_us, late),
        _ => (setup.lead_us, setup.late),
    };
    let period_ns = (1e9 / setup.hz).round() as i64;
    let refresh_us = period_ns as u64 / 1000;
    let frame_us = (1e6 / setup.fps) as u64;
    let hz = setup.hz as f32;
    let refresh = |index: u64| index * period_ns as u64 / 1000;
    let refresh_from = |at_us: u64| (at_us * 1000).div_ceil(period_ns as u64);
    let one_waits = setup.presents != Presents::Queued;
    let skips = one_waits
        && skips_instead_of_waiting(PacingMode::Vsync, FramePacing::Latency, frame_us, hz);

    let mut pc = Pc {
        lock: PhaseLock::default(),
        random: Random(0x9E37_79B9_7F4A_7C15),
        setup,
        capture_ns: 3.1e6,
        last_ready_us: 0,
    };
    let mut phase = Phase::default();
    let mut skipped = SkippedPicture::new(REFUSED_HOLD);
    let mut one = OneWaiting::default();
    // What the display told, some milliseconds after the refresh as Metal does, and to be read then.
    let mut told: std::collections::VecDeque<(u64, u64, i64)> = Default::default();
    let mut kept = None;
    let mut next_us = pc.next_ready_us();
    let mut now_us = 0;
    let mut on_glass: Vec<u64> = Vec::new();
    let mut outcome = Outcome::default();
    loop {
        now_us = skipped
            .due_us()
            .map_or(next_us, |due| due.min(next_us))
            .max(now_us);
        if !setup.woken {
            now_us = refresh(refresh_from(now_us)) + TICK_US;
        }
        if now_us >= END_US {
            return outcome;
        }
        let mut newest = None;
        while next_us <= now_us {
            newest = Some(Picture {
                ready_us: next_us,
                sampled: false,
            });
            next_us = pc.next_ready_us();
        }
        let overdue = skipped.take_due(now_us);
        let (Some(mut picture), _) = take_over_kept(newest, &mut kept, overdue) else {
            continue;
        };
        let latch = (refresh(refresh_from(now_us) - 1) as i64, period_ns);
        if !std::mem::replace(&mut picture.sampled, true) {
            let aim_us = match setup.presents {
                Presents::Queued | Presents::OneAtRefresh => 0,
                Presents::One => {
                    let deadline_us = one.deadline_us(deadline_before_refresh(hz), hz);
                    phase_lock_aim_us(false, skips && !skipped.waits(), false, deadline_us)
                }
            };
            let timing = aimed(Some(latch), aim_us);
            if let Some(report) = phase.sample(picture.ready_us, now_us, timing, 0) {
                pc.lock.on_report(&report);
            }
        }
        let presented = on_glass.len();
        if !one_waits && presented >= 3 {
            // `nextDrawable` blocks until the last picture but one replaces the one before it.
            now_us = now_us.max(refresh(on_glass[presented - 2]));
        }
        if one_waits {
            while told.front().is_some_and(|&(at_us, ..)| at_us <= now_us) {
                let (_, serial, glass_us) = told.pop_front().expect("just seen");
                if one.shown(serial, Some(glass_us)).is_some() {
                    outcome.learned_us.push(now_us);
                }
            }
            let hold = (skips && !skipped.must_wait()).then(|| skipped.hold());
            let skipped_draw = one.skip_draw(now_us, hold, None);
            if !skipped_draw {
                one.draw_us = DRAW_US;
                now_us += DRAW_US;
            }
            match one.turn(now_us, hold) {
                Turn::Now => {}
                Turn::At(at_us) => now_us = at_us + 100,
                Turn::NextPicture => {
                    kept = Some(picture);
                    let refused = if skipped_draw {
                        one.refused_at_us(now_us)
                    } else {
                        now_us
                    };
                    skipped.skipped(refused, frame_us, refresh_us);
                    one.depth.picture(refused, true);
                    continue;
                }
            }
            one.presented(now_us, latch, setup.tells.then_some(presented as u64));
            if skips {
                one.depth.picture(now_us, false);
            }
            skipped.shown();
        } else {
            now_us += DRAW_US;
        }
        let last = on_glass.last().map_or(0, |last| last + 1);
        let (lead_us, late) = display(now_us);
        on_glass.push(refresh_from(now_us + lead_us).max(last));
        let glass_us = refresh(on_glass[presented] + late);
        if setup.tells {
            told.push_back((glass_us + TOLD_US, presented as u64, glass_us as i64));
        }
        // What the display has taken, or `OneWaiting` counts as taken, waits no more.
        let taken_us = lead_us.max(PRESENT_LEAD_US as u64) + ROUNDING_US;
        let waiting = on_glass
            .iter()
            .rev()
            .take_while(|&&index| refresh(index) > now_us + taken_us)
            .count();
        outcome.waiting = outcome.waiting.max(waiting);
        if now_us > 2_000_000 {
            outcome.waiting_later = outcome.waiting_later.max(waiting);
        }
        outcome.reserve = one.depth.reserve();
        if outcome.reserve == Reserve::Picture {
            outcome.second_picture_us.get_or_insert(now_us);
        }
        outcome.shown.push(Shown {
            ready_us: picture.ready_us,
            shown_us: glass_us,
        });
    }
}

/// A stream at the display's rate had no refresh to spare for the pictures a stall queued up, so
/// each picture after it waited behind two others for good.
#[test]
fn after_a_stall_the_delay_is_back_under_a_refresh_within_a_second() {
    let after_us = (STALL_END_US + 1_000_000, STALL_END_US + 6_000_000);
    for hz in [60.0, 120.0] {
        let refresh_ms = 1e3 / hz;
        for lead_us in [1_000, 2_000, 3_000] {
            let setup = Setup {
                hz,
                fps: hz,
                woken: true,
                presents: Presents::One,
                lead_us,
                late: 0,
                tells: true,
                jitter: CABLE,
            };
            let after = simulate(setup);
            let before = simulate(Setup {
                presents: Presents::Queued,
                ..setup
            });
            let (now_ms, before_ms) = (
                after.delay_ms(after_us.0, after_us.1),
                before.delay_ms(after_us.0, after_us.1),
            );
            println!(
                "{hz} on {hz} Hz, lead {lead_us} us: {before_ms:.1} ms queued ({} waiting), {now_ms:.1} ms ({} waiting), uneven {:.2}%",
                before.waiting,
                after.waiting,
                after.uneven(setup, 10_000_000, END_US),
            );
            assert!(now_ms < refresh_ms, "{setup:?}: {now_ms} ms");
            assert_eq!(after.waiting, 1, "{setup:?}");
            assert!(before_ms > 2.0 * refresh_ms, "{setup:?}: {before_ms} ms");
            assert!(
                after.uneven(setup, after_us.0, END_US) < 0.5,
                "{setup:?}: the queue hid the jitter, its place in the refresh has to"
            );
        }
        let wifi = Setup {
            hz,
            fps: hz,
            woken: true,
            presents: Presents::One,
            lead_us: 3_000,
            late: 0,
            tells: true,
            jitter: WIFI,
        };
        let after = simulate(wifi);
        let before_us = (STALL_END_US - 6_000_000, STALL_END_US - 1_000_000);
        let (was_ms, now_ms) = (
            after.delay_ms(before_us.0, before_us.1),
            after.delay_ms(after_us.0, after_us.1),
        );
        println!(
            "{hz} on {hz} Hz, Wi-Fi: {was_ms:.1} ms before the stall, {now_ms:.1} ms after it, uneven {:.2}%, {} waiting, reserve {:?}",
            after.uneven(wifi, 10_000_000, END_US),
            after.waiting,
            after.reserve,
        );
        // Wi-Fi's own unevenness fills a second picture's place (`Reserve::Picture`), with or without
        // a stall. The stall may add nothing to it.
        assert!(after.waiting <= 2, "{wifi:?}: {}", after.waiting);
        assert!(now_ms < was_ms + 1.0, "{wifi:?}: {now_ms} ms, {was_ms} ms");
        assert!(after.uneven(wifi, after_us.0, END_US) < 5.0, "{wifi:?}");
    }
}

/// With a refresh to spare no queue builds up, but aimed at the refresh itself half of the pictures
/// came just before the display's deadline and half just after it.
#[test]
fn sixty_on_120_hz_is_even_whatever_the_deadline_before_the_refresh() {
    let mut worst_before = 0.0_f64;
    for lead_us in [1_000, 2_000, 3_000, 4_000, 5_000] {
        let setup = Setup {
            hz: 120.0,
            fps: 60.0,
            woken: true,
            presents: Presents::One,
            lead_us,
            late: 0,
            tells: true,
            jitter: CABLE,
        };
        let uneven = |presents| {
            let setup = Setup { presents, ..setup };
            simulate(setup).uneven(setup, 10_000_000, END_US)
        };
        let (before, after) = (uneven(Presents::OneAtRefresh), uneven(Presents::One));
        println!(
            "60 on 120 Hz, lead {lead_us} us: uneven {before:.1}% aimed at the refresh, {after:.1}% at the deadline"
        );
        worst_before = worst_before.max(before);
        assert!(after < 5.0, "{setup:?}: {after}%");
    }
    assert!(worst_before > 20.0, "the fault this fixes: {worst_before}%");
}

/// On iOS and tvOS a picture used to wait for the display link's next pass, and then for the refresh
/// after it.
#[test]
fn a_picture_that_starts_its_own_pass_shows_sooner_than_one_that_waits_for_the_next() {
    let after_us = (STALL_END_US + 1_000_000, END_US);
    for (fps, hz) in [(60.0, 60.0), (120.0, 120.0), (60.0, 120.0)] {
        let woken = Setup {
            hz,
            fps,
            woken: true,
            presents: Presents::One,
            lead_us: 3_000,
            late: 0,
            tells: true,
            jitter: CABLE,
        };
        let before = Setup {
            woken: false,
            presents: Presents::OneAtRefresh,
            ..woken
        };
        let (now, was) = (simulate(woken), simulate(before));
        let (now_ms, was_ms) = (
            now.delay_ms(after_us.0, after_us.1),
            was.delay_ms(after_us.0, after_us.1),
        );
        println!(
            "{fps} on {hz} Hz, iOS: {was_ms:.1} ms with the display link's passes, {now_ms:.1} ms woken, uneven {:.2}% and {:.2}%",
            was.uneven(before, 10_000_000, END_US),
            now.uneven(woken, 10_000_000, END_US),
        );
        assert!(now_ms + 2.0 < was_ms, "{woken:?}: {now_ms} ms, {was_ms} ms");
        assert!(now_ms < 1e3 / hz, "{woken:?}: {now_ms} ms");
        assert_eq!(now.waiting, 1, "{woken:?}");
        assert!(now.uneven(woken, after_us.0, END_US) < 0.5, "{woken:?}");
    }
}

/// Apple documents neither how early a display needs a picture nor whether it adds a refresh. The
/// guess is right for few of these; what the display tells makes it right for all.
#[test]
fn a_display_unlike_the_guess_is_learned_within_two_seconds() {
    for (hz, leads_us) in [
        (60.0, [1_000, 3_000, 6_000, 9_000]),
        (120.0, [500, 3_000, 5_000, 6_000]),
    ] {
        for late in 0..=2 {
            for lead_us in leads_us {
                let setup = Setup {
                    hz,
                    fps: hz,
                    woken: true,
                    presents: Presents::One,
                    lead_us,
                    late,
                    tells: true,
                    jitter: CABLE,
                };
                let after = simulate(setup);
                let part_us = (3_000_000, STALL_END_US - 1_000_000);
                let (ms, uneven) = (
                    after.delay_ms(part_us.0, part_us.1),
                    after.uneven(setup, part_us.0, part_us.1),
                );
                println!(
                    "{hz} Hz, lead {lead_us} us, {late} refreshes late: {ms:.1} ms, uneven {uneven:.2}%, {} waiting, reserve {:?}",
                    after.waiting_later, after.reserve
                );
                assert!(ms < (late as f64 + 1.35) * 1e3 / hz, "{setup:?}: {ms} ms");
                assert!(uneven < 0.6, "{setup:?}: {uneven}%");
                assert!(after.waiting_later <= 2, "{setup:?}");
            }
        }
    }
}

/// On uneven Wi-Fi, pictures that waited for each other were taken for a new way to the screen, up to
/// thirteen times a second for the rest of the stream.
#[test]
fn a_display_that_was_learned_stays_learned_on_uneven_wifi() {
    for (hz, lead_us, late) in [(120.0, 6_000, 0), (120.0, 3_000, 1), (144.0, 4_500, 0)] {
        let setup = Setup {
            hz,
            fps: hz,
            woken: true,
            presents: Presents::One,
            lead_us,
            late,
            tells: true,
            jitter: (4.0, 0.6),
        };
        let learned_us = simulate(setup).learned_us;
        let later = learned_us.iter().filter(|&&us| us > 5_000_000).count();
        println!(
            "{hz} Hz, lead {lead_us} us, {late} late: learned {} times, {later} after 5 s",
            learned_us.len()
        );
        assert!(later <= 3, "{setup:?}: {later} times in 55 s");
    }
}

/// A display that changes in the middle of a stream, as one does when its window goes fullscreen.
#[test]
fn a_change_of_the_display_is_learned_within_two_seconds() {
    const CHANGE_US: u64 = 10_000_000;
    for (hz, before, after) in [
        (120.0, (6_000, 1), (6_000, 0)),
        (120.0, (6_000, 2), (3_000, 0)),
        (120.0, (6_000, 0), (6_000, 1)),
        (120.0, (3_000, 0), (6_000, 0)),
        (60.0, (3_000, 0), (9_000, 1)),
        (60.0, (9_000, 1), (3_000, 0)),
    ] {
        let setup = Setup {
            hz,
            fps: hz,
            woken: true,
            presents: Presents::One,
            lead_us: before.0,
            late: before.1,
            tells: true,
            jitter: CABLE,
        };
        let outcome = simulate_then(setup, Some((CHANGE_US, after.0, after.1)));
        let part_us = (CHANGE_US + 2_000_000, STALL_END_US - 1_000_000);
        let last_us = outcome
            .learned_us
            .iter()
            .filter(|&&us| us > CHANGE_US && us < part_us.1)
            .max()
            .copied();
        let ms = outcome.delay_ms(part_us.0, part_us.1);
        println!("{hz} Hz, {before:?} to {after:?}: learned until {last_us:?} us, {ms:.1} ms then");
        assert!(
            last_us.is_some_and(|us| us < part_us.0),
            "{before:?} to {after:?}: {last_us:?}"
        );
        assert!(
            ms < (after.1 as f64 + 1.35) * 1e3 / hz,
            "{before:?} to {after:?}: {ms} ms"
        );
    }
}

/// The reserve for a connection with uneven arrival: as smooth as Metal's queue, and never slower.
#[test]
fn on_wifi_the_reserve_makes_it_as_even_as_metals_queue() {
    for hz in [60.0, 120.0] {
        let setup = Setup {
            hz,
            fps: hz,
            woken: true,
            presents: Presents::One,
            lead_us: 3_000,
            late: 0,
            tells: true,
            jitter: WIFI,
        };
        let queued = Setup {
            presents: Presents::Queued,
            ..setup
        };
        let (now, was) = (simulate(setup), simulate(queued));
        let part_us = (STALL_END_US + 1_000_000, END_US);
        let of = |outcome: &Outcome, setup| {
            (
                outcome.delay_ms(part_us.0, part_us.1),
                outcome.uneven(setup, part_us.0, part_us.1),
            )
        };
        let ((now_ms, now_uneven), (was_ms, was_uneven)) = (of(&now, setup), of(&was, queued));
        println!(
            "{hz} Hz, Wi-Fi: {was_ms:.1} ms, uneven {was_uneven:.2}% queued; {now_ms:.1} ms, uneven {now_uneven:.2}% now, reserve {:?}",
            now.reserve
        );
        assert!(now_uneven <= was_uneven + 0.3, "{hz} Hz: {now_uneven}%");
        assert!(now_ms < was_ms, "{hz} Hz: {now_ms} ms, {was_ms} ms");
        assert_ne!(now.reserve, Reserve::None, "{hz} Hz");
    }
}

/// 60 Hz: refreshes at whole multiples of this.
const PERIOD_US: i64 = 16_666;

#[test]
fn a_picture_that_misses_its_refresh_alone_twice_makes_the_way_longer() {
    let mut lead = Lead::new(None);
    let mut told = Vec::new();
    for n in 0..4_i64 {
        // Every second refresh gets a picture, 5 ms before the one it is meant for; it shows at the next.
        let taken = n * 2 * PERIOD_US;
        lead.sent(n as u64, taken - 5_000, taken, PERIOD_US);
        told.push(lead.shown(n as u64, Some(taken + PERIOD_US)));
    }
    // The first has nothing before it to judge by. The third miss is expected already.
    assert_eq!(told[0], Told::Nothing);
    assert_eq!(told[1], Told::Nothing, "one is a hiccup");
    assert_eq!(told[2], Told::Learned(5_250));
    assert_eq!((lead.refreshes(), lead.lead_us()), (0, 5_250));
}

#[test]
fn a_way_near_a_whole_refresh_is_taken_for_one_once() {
    let mut lead = Lead::new(None);
    let miss = |lead: &mut Lead, first: u64, early_us: i64| {
        let mut told = Told::Nothing;
        for n in first..first + 3 {
            let taken = n as i64 * 2 * PERIOD_US;
            lead.sent(n, taken - early_us, taken, PERIOD_US);
            told = lead.shown(n, Some(taken + PERIOD_US));
        }
        told
    };
    assert_eq!(
        miss(&mut lead, 0, 14_000),
        Told::Learned(PERIOD_US + PRESENT_LEAD_US)
    );
    assert_eq!(
        (lead.refreshes(), lead.lead_us()),
        (1, PRESENT_LEAD_US),
        "a refresh more, with the usual time before it"
    );
    // It was the time after all: pictures 15 ms early are shown at the next refresh.
    for n in 10..16_i64 {
        let refresh = n * PERIOD_US;
        lead.sent(n as u64, refresh - 15_000, refresh, PERIOD_US);
        lead.shown(n as u64, Some(refresh));
    }
    assert_eq!((lead.refreshes(), lead.lead_us()), (0, 15_000));
    assert_eq!(
        miss(&mut lead, 20, 15_500),
        Told::Learned(15_750),
        "not supposed again"
    );
}

/// 6 ms at 120 Hz with the room for it: 75 % of a refresh, which phase lock can still ask for.
#[test]
fn a_way_the_phase_lock_can_ask_for_is_learned_as_it_is() {
    const PERIOD_US: i64 = 8_333;
    let mut lead = Lead::new(None);
    for n in 0..3_i64 {
        let taken = n * 2 * PERIOD_US;
        lead.sent(n as u64, taken - 6_000, taken, PERIOD_US);
        lead.shown(n as u64, Some(taken + PERIOD_US));
    }
    assert_eq!((lead.refreshes(), lead.lead_us()), (0, 6_250));
}

#[test]
fn pictures_that_waited_for_each_other_teach_no_other_way() {
    let mut lead = Lead::new(None);
    for n in 0..60_i64 {
        // Shown a refresh sooner than expected, though presented 10 ms before: the queue was shorter.
        let refresh = n * PERIOD_US;
        lead.sent(n as u64, refresh - 10_000, refresh + PERIOD_US, PERIOD_US);
        assert_eq!(lead.shown(n as u64, Some(refresh)), Told::Nothing);
    }
    assert_eq!((lead.refreshes(), lead.lead_us()), (0, PRESENT_LEAD_US));
}

/// From one display to another with another rate, each with its own way to the screen.
#[test]
fn another_refresh_rate_is_learned_within_a_second() {
    const FAST_US: i64 = 8_333;
    for (from, to) in [
        ((PERIOD_US, PERIOD_US + 3_000), (FAST_US, 6_000)),
        ((PERIOD_US, 9_000), (FAST_US, FAST_US + 3_000)),
        ((FAST_US, FAST_US + 6_000), (PERIOD_US, 3_000)),
        ((FAST_US, 2 * FAST_US + 3_000), (PERIOD_US, 9_000)),
        ((FAST_US, 2 * FAST_US + 6_000), (PERIOD_US, 3_000)),
    ] {
        let mut one = OneWaiting::default();
        let (mut now_us, mut shown_us, mut serial) = (1_000_000_i64, 0_i64, 0_u64);
        for (period_us, way_us) in [from, to] {
            one.new_display();
            let mut told: VecDeque<(u64, i64)> = VecDeque::new();
            let hz = 1e6 / period_us as f32;
            let start_us = (now_us / period_us + 4) * period_us;
            for n in 1..2_000_000 / period_us {
                // A picture for each refresh, by the phase lock's aim and a bit uneven.
                let early_us = one.deadline_us(deadline_before_refresh(hz), hz);
                let comes_us = start_us + n * period_us - early_us - 1_000 - n * 7 % 5 * 300;
                now_us = comes_us.max(now_us + 1);
                while let Some(&(told_serial, glass_us)) = told.front()
                    && glass_us + TOLD_US as i64 <= now_us
                {
                    told.pop_front();
                    one.shown(told_serial, Some(glass_us));
                }
                let settled = n * period_us > 1_000_000;
                match one.turn(now_us as u64, Some(REFUSED_HOLD)) {
                    Turn::Now => {}
                    Turn::At(at_us) => now_us = at_us as i64 + 100,
                    Turn::NextPicture => {
                        assert!(!settled, "{from:?} to {to:?}: one gave way");
                        continue;
                    }
                }
                let refresh = (now_us.div_euclid(period_us) * period_us, period_us * 1_000);
                one.presented(now_us as u64, refresh, Some(serial));
                let soonest = |way_us: i64| -(-now_us - way_us).div_euclid(period_us) * period_us;
                shown_us = soonest(way_us).max(shown_us + period_us);
                // Pictures that come close to the display's own time do not all make the sooner
                // refresh, and those behind follow one by one: none waits longer than is known.
                let known_us = one.lead.refreshes() * period_us + one.lead.lead_us();
                assert!(
                    !settled || shown_us <= soonest(way_us.max(known_us)),
                    "{from:?} to {to:?}: one waits and nobody knows"
                );
                told.push_back((serial, shown_us));
                serial += 1;
            }
            let known_us = one.lead.refreshes() * period_us + one.lead.lead_us();
            assert!(
                (known_us - way_us).abs() < period_us,
                "{from:?} to {to:?}: {known_us} us known, {way_us} needed"
            );
        }
    }
}

#[test]
fn pictures_that_were_faster_than_the_way_known_make_it_shorter_after_six() {
    let mut lead = Lead::new(None);
    for n in 0..6_i64 {
        // Presented 2 ms before a refresh, so expected at the one after it, and shown at it.
        let refresh = n * PERIOD_US;
        lead.sent(
            n as u64,
            refresh - 2_000 - n,
            refresh + PERIOD_US,
            PERIOD_US,
        );
        let told = lead.shown(n as u64, Some(refresh));
        assert_eq!(told == Told::Learned(2_005), n == 5, "{n}: {told:?}");
    }
}

#[test]
fn a_queue_nobody_knew_of_is_told_after_three_and_a_dropped_picture_teaches_nothing() {
    let mut lead = Lead::new(None);
    let mut told = Told::Nothing;
    for n in 0..4_i64 {
        assert_eq!(told, Told::Nothing);
        let taken = n * PERIOD_US;
        lead.sent(n as u64, taken - 4_000, taken, PERIOD_US);
        if n > 0 {
            // Each a refresh late, right behind the last, with one more on its way.
            told = lead.shown(n as u64 - 1, Some(taken));
        }
    }
    assert_eq!(told, Told::Queued(4 * PERIOD_US));
    lead.sent(9, 0, 3_000, PERIOD_US);
    assert_eq!(lead.shown(9, None), Told::Nothing);
    assert_eq!(
        lead.shown(77, Some(1)),
        Told::Nothing,
        "a present of another kind"
    );
    assert_eq!(lead.lead_us(), PRESENT_LEAD_US);
}

#[test]
fn a_measurement_runs_own_lead_stays() {
    let mut lead = Lead::new(Some(7_000));
    for n in 0..20_i64 {
        let refresh = n * PERIOD_US;
        lead.sent(n as u64, refresh - 2_000, refresh + PERIOD_US, PERIOD_US);
        assert_eq!(lead.shown(n as u64, Some(refresh)), Told::Nothing);
    }
    assert_eq!((lead.lead_us(), lead.told()), (7_000, 20));
}

#[test]
fn the_phase_lock_asks_earlier_only_where_the_display_needs_it() {
    let usual = OneWaiting::default();
    assert_eq!(usual.deadline_us(5_000, 120.0), 5_000);
    let slow = OneWaiting::new(Some(6_000));
    assert_eq!(slow.deadline_us(7_166, 60.0), 7_500);
    assert_eq!(
        slow.deadline_us(5_000, 120.0),
        7_499,
        "at most 9/10 of a refresh"
    );
}

/// Until a display's need is known, pictures give way for the guess, not for the network.
#[test]
fn what_a_wrong_guess_caused_is_taken_back_and_real_unevenness_counts_as_fast_as_ever() {
    let second = |s: u64| s * 1_000_000 + 1;
    let mut depth = Depth::default();
    for s in [100, 101] {
        assert!(!depth.picture(second(s), true));
    }
    assert!(!depth.learned(second(101) + 1), "nothing to take back yet");
    for s in [101, 102] {
        assert!(!depth.picture(second(s) + 2, true), "counted anew");
    }
    assert!(depth.picture(second(103), true));
    assert_eq!(depth.reserve(), Reserve::Earlier);
    assert!(depth.learned(second(104)));
    assert_eq!(depth.reserve(), Reserve::None, "at once");
    // The network's own unevenness from here on: the same steps as in a stream that begins here.
    let mut fresh = Depth::default();
    for s in 104..110 {
        assert_eq!(
            depth.picture(second(s) + 1, true),
            fresh.picture(second(s) + 1, true),
            "{s}"
        );
        assert_eq!(depth.reserve(), fresh.reserve(), "{s}");
    }
    assert_eq!(depth.reserve(), Reserve::Picture);
}

/// Some displays are learned back and forth for as long as a stream runs.
#[test]
fn a_display_learned_again_and_again_still_gets_its_reserve() {
    let mut depth = Depth::default();
    for tenth in 0..1_200_u64 {
        let now_us = tenth * 100_000;
        depth.picture(now_us, tenth % 5 == 0);
        depth.learned(now_us + 50_000);
        if tenth >= 110 {
            assert_eq!(depth.reserve(), Reserve::Picture, "{tenth} tenths");
        }
    }
}

#[test]
fn another_display_takes_back_only_what_its_own_first_seconds_caused() {
    let second = |s: u64| s * 1_000_000 + 1;
    let mut depth = Depth::default();
    for s in 100..103 {
        depth.picture(second(s), true);
    }
    for s in 103..120 {
        depth.picture(second(s), false);
    }
    assert_eq!(depth.reserve(), Reserve::Earlier);
    depth.new_display();
    for s in 120..123 {
        depth.picture(second(s), true);
    }
    assert_eq!(depth.reserve(), Reserve::Picture);
    assert!(depth.learned(second(123)));
    assert_eq!(
        depth.reserve(),
        Reserve::Earlier,
        "the network's part stays"
    );
}

/// A display unlike the guess on uneven Wi-Fi: learning it must not keep the second picture away.
#[test]
fn uneven_wifi_gets_its_second_picture_soon_after_the_display_is_learned() {
    for (hz, lead_us, jitter) in [(60.0, 9_000, (4.0, 0.6)), (120.0, 6_000, WIFI)] {
        let setup = Setup {
            hz,
            fps: hz,
            woken: true,
            presents: Presents::One,
            lead_us,
            late: 0,
            tells: true,
            jitter,
        };
        let outcome = simulate(setup);
        println!(
            "{hz} Hz, lead {lead_us} us, Wi-Fi: a second picture from {:?} us",
            outcome.second_picture_us
        );
        assert!(
            outcome.second_picture_us.is_some_and(|us| us < 10_000_000),
            "{setup:?}: {:?}",
            outcome.second_picture_us
        );
    }
}

#[test]
fn the_reserve_grows_while_pictures_give_way_and_shrinks_when_they_stopped() {
    let second = |s: u64| s * 1_000_000 + 1;
    let mut depth = Depth::default();
    // Many at once are one stall, and few far apart are nothing.
    for n in 0..20 {
        assert!(!depth.picture(second(100) + n, true));
    }
    assert!(!depth.picture(second(108), true));
    assert!(!depth.picture(second(116), true));
    assert_eq!(depth.reserve(), Reserve::None);
    assert!(
        depth.picture(second(117), true),
        "three seconds of the last ten"
    );
    assert_eq!(depth.reserve(), Reserve::Earlier);
    // Asked for earlier they still come late.
    assert!(!depth.picture(second(118), true));
    assert!(!depth.picture(second(119), true));
    assert!(depth.picture(second(120), true));
    assert_eq!(depth.reserve(), Reserve::Picture);
    assert!(!depth.picture(second(149), false));
    assert!(depth.picture(second(150), false), "thirty even seconds");
    assert_eq!(depth.reserve(), Reserve::Earlier);
    // Too early: it stays twice as long.
    for s in [151, 152] {
        assert!(!depth.picture(second(s), true));
    }
    assert!(depth.picture(second(153), true));
    assert_eq!(depth.reserve(), Reserve::Picture);
    assert!(!depth.picture(second(212), false));
    assert!(depth.picture(second(213), false));
    assert!(!depth.picture(second(272), false));
    assert!(depth.picture(second(273), false));
    assert_eq!(depth.reserve(), Reserve::None);
    // Balanced keeps it.
    depth.set_whole(true);
    for s in 300..900 {
        assert!(!depth.picture(second(s), false));
        assert_eq!(depth.reserve(), Reserve::Picture);
    }
}

#[test]
fn refresh_times_that_starve_the_display_are_noticed_and_a_fast_stream_is_not_mistaken_for_it() {
    let run = |fps: u64, shown_of_ten: u64, hz: f64| {
        let mut watch = Watch::default();
        (0..fps * 30).any(|n| watch.picture(n * 1_000_000 / fps, n % 10 >= shown_of_ten, hz))
    };
    assert!(!run(60, 10, 60.0));
    assert!(!run(60, 9, 60.0), "an uneven connection");
    assert!(run(60, 5, 60.0), "every second picture");
    assert!(!run(120, 5, 60.0), "120 fps on 60 Hz");
    assert!(run(120, 3, 60.0));
}

/// A made-up Mac display and the stream it shows by Real VRR (us).
#[derive(Clone, Copy)]
struct Shows {
    /// The shortest and longest time between two refreshes.
    shortest: i64,
    longest: i64,
    /// How long it waits for a picture before it shows the last one again, where that is not `longest`.
    repeats: Option<i64>,
    /// It refreshes on its own, once each `shortest`; else at any moment from then on.
    alone: bool,
    /// Between two pictures of the stream, and how much later than that one may come.
    frame: f64,
    uneven: i64,
    /// From a present to the screen, and how much longer it may take.
    way: i64,
    noise: i64,
    /// How much longer still while the GPU is busy, every other 240 pictures.
    busy: i64,
}

impl Shows {
    /// What came of `pictures`.
    fn after(self, pictures: i64) -> Followed {
        let mut follows = Follows::default();
        follows.asked(Some((self.shortest, self.longest)), false);
        let mut state = 1_u32;
        let mut random = |most: i64| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
            i64::from(state >> 8) % most
        };
        let comes = |picture: i64| 1_000_000 + (picture as f64 * self.frame) as i64;
        let mut told: VecDeque<(u64, i64)> = VecDeque::new();
        let (mut picture, mut serial, mut issued, mut shown) = (1, 0_u64, 0, 0);
        let (mut waited, mut counted, mut held, mut skipped) = (0_i64, 0_i64, 0, 0);
        while picture <= pictures {
            // The newest picture due goes, as the pacer takes it.
            while picture < pictures && comes(picture + 1) <= issued {
                picture += 1;
            }
            let ready = (comes(picture) + random(self.uneven)).max(issued);
            while told.front().is_some_and(|(_, at)| *at + 1_000 < ready) {
                let (serial, at) = told.pop_front().unwrap();
                follows.shown(serial, Some(at));
            }
            serial += 1;
            issued = follows.free_at(ready as u64) as i64;
            assert!((ready..=ready + 2 * self.shortest).contains(&issued));
            follows.presented(issued as u64, Some(serial));
            let busy = if serial / 240 % 2 == 1 { self.busy } else { 0 };
            let way = self.way + random(self.noise + 1) + busy;
            let before = shown;
            shown = (issued + way).max(shown + self.shortest);
            if !self.alone && serial > 1 {
                // It repeats a picture by itself, and the next one waits until that is drawn.
                let mut refreshed = before;
                let waits = self.repeats.unwrap_or(self.longest);
                while shown > refreshed + waits {
                    refreshed += waits;
                    shown = shown.max(refreshed + self.shortest);
                }
            }
            if self.alone {
                shown = (shown + self.shortest - 1).div_euclid(self.shortest) * self.shortest;
            }
            told.push_back((serial, shown));
            held += i64::from(issued > ready);
            skipped += i64::from(serial > 1 && shown - before > self.shortest * 3 / 2);
            if picture > pictures / 2 {
                waited += shown - ready - way;
                counted += 1;
            }
            picture += 1;
        }
        Followed {
            fixed: follows.fixed(),
            waited_us: waited / counted,
            held,
            skipped,
        }
    }
}

struct Followed {
    fixed: Option<Fixed>,
    /// How long the later half of the pictures waited beyond their way to the screen, on average.
    waited_us: i64,
    /// Pictures that went later than they were ready.
    held: i64,
    /// Pictures that came more than half a refresh late after the one before.
    skipped: i64,
}

const FOLLOWS_120: Shows = Shows {
    shortest: 8_333,
    longest: 25_000,
    repeats: None,
    alone: false,
    frame: 16_667.0,
    uneven: 800,
    way: 2_500,
    noise: 1_200,
    busy: 0,
};
const ALONE_120: Shows = Shows {
    alone: true,
    noise: 600,
    ..FOLLOWS_120
};

#[test]
fn real_vrr_stays_on_a_mac_display_that_follows() {
    for shortest in [16_667, 8_333, 6_944, 4_167] {
        // 60, 90, 116, 120, 143 and 240 pictures a second.
        for frame in [16_667.0, 11_111.0, 8_621.0, 8_333.0, 6_993.0, 4_167.0] {
            for way in [1_000, 2_500, 5_000, 7_500] {
                if frame < shortest as f64 {
                    continue;
                }
                let outcome = Shows {
                    shortest,
                    frame,
                    way,
                    ..FOLLOWS_120
                }
                .after(3_000);
                assert_eq!(outcome.fixed, None, "{shortest} {frame} {way}");
            }
        }
    }
    // A GPU that is busy at times makes the way longer, on a display that follows all the same.
    for frame in [16_667.0, 11_111.0, 8_621.0] {
        let busy = 4_000;
        let outcome = Shows {
            frame,
            busy,
            ..FOLLOWS_120
        }
        .after(3_000);
        assert_eq!(outcome.fixed, None, "busy, {frame}");
    }
}

#[test]
fn real_vrr_stays_on_a_mac_display_whose_way_differs_by_more_than_half_a_refresh() {
    // A 48-180 Hz display on an M4 Max: most pictures came 3.5 to 4 ms after their present, others 5.5
    // to 7.5 ms, whether the stream ran at 60, 90 or 120 pictures a second.
    for frame in [16_667.0, 11_111.0, 8_333.0] {
        for noise in [3_600, 4_500] {
            let display = Shows {
                shortest: 5_556,
                longest: 20_833,
                frame,
                uneven: 1_200,
                way: 3_300,
                noise,
                ..FOLLOWS_120
            };
            assert_eq!(display.after(6_000).fixed, None, "{frame} {noise}");
            // One that refreshes on its own is found out with the same noise.
            let alone = Shows {
                alone: true,
                ..display
            };
            assert!(alone.after(6_000).fixed.is_some(), "{frame} {noise} alone");
        }
    }
}

#[test]
fn real_vrr_ends_on_a_mac_display_that_refreshes_on_its_own() {
    // 75 fps, 60 fps, and 59.94 fps, which crosses a refresh only every 17 s.
    for (shortest, frame, within) in [
        (8_333, 13_333.0, 300),
        (6_944, 16_667.0, 150),
        (8_333, 16_683.0, 1_200),
        (4_167, 16_667.0 * 1.001, 1_200),
    ] {
        let outcome = Shows {
            shortest,
            frame,
            ..ALONE_120
        }
        .after(within);
        assert!(
            matches!(outcome.fixed, Some(Fixed::Rounds(_))),
            "{shortest} {frame}"
        );
    }
}

#[test]
fn real_vrr_ends_there_at_the_displays_top_rate_too() {
    for shortest in [8_333, 6_944, 4_167] {
        // The display's own rate, a clock that differs by 30 in a million, 97 % and half of it.
        for (refreshes, seconds) in [(1.0, 10), (1.000_03, 10), (1.03, 10), (2.0, 20)] {
            for way in [1_000, 2_500, 5_000] {
                let frame = shortest as f64 * refreshes;
                let outcome = Shows {
                    shortest,
                    frame,
                    way,
                    ..ALONE_120
                }
                .after((seconds as f64 * 1e6 / frame) as i64);
                assert!(
                    matches!(outcome.fixed, Some(Fixed::Rounds(_))),
                    "{shortest} {refreshes} {way}"
                );
            }
        }
    }
}

#[test]
fn a_long_way_to_the_screen_is_learned_near_the_top_rate_too() {
    // 116 fps on 120 Hz.
    for way in [2_500, 5_000] {
        let waited_us = Shows {
            frame: 8_621.0,
            way,
            noise: 300,
            ..FOLLOWS_120
        }
        .after(3_000)
        .waited_us;
        assert!(waited_us < 500, "{way}: {waited_us} us");
    }
}

#[test]
fn below_the_displays_lowest_rate_no_picture_goes_later_on_purpose() {
    // 24 and 30 fps, a minute on 48 to 120 and 48 to 144 Hz: the display repeats each picture.
    for shortest in [8_333, 6_944] {
        for frame in [41_667.0, 33_333.0] {
            for noise in [0, 200, 1_200] {
                let outcome = Shows {
                    shortest,
                    longest: 20_833,
                    frame,
                    noise,
                    ..FOLLOWS_120
                }
                .after((60e6 / frame) as i64);
                assert_eq!(outcome.fixed, None, "{shortest} {frame} {noise}");
                assert_eq!(outcome.held, 0, "{shortest} {frame} {noise}");
            }
        }
    }
}

#[test]
fn a_game_below_the_displays_lowest_rate_keeps_real_vrr_when_the_way_differs() {
    // The 48-180 Hz display again. At 40 fps it repeated a picture 16.5 ms after showing it, and the next
    // was shown 22 ms after that one: four refreshes, as on a display that refreshes on its own. The
    // others, 23 to 31 ms apart, show that it follows.
    for frame in [33_333.0, 25_000.0, 22_727.0] {
        for noise in [3_600, 4_500] {
            let display = Shows {
                shortest: 5_556,
                longest: 20_833,
                frame,
                uneven: 1_200,
                way: 3_300,
                noise,
                repeats: Some(16_500),
                ..FOLLOWS_120
            };
            assert_eq!(display.after(6_000).fixed, None, "{frame} {noise}");
        }
    }
}

#[test]
fn a_game_at_the_displays_lowest_rate_keeps_real_vrr() {
    for (shortest, longest) in [
        (8_333, 25_000),
        (6_944, 20_833),
        (4_167, 20_833),
        (16_667, 20_833),
    ] {
        for of_the_lowest in [0.97, 0.999, 1.0, 1.001, 1.03] {
            // The second one: a clean connection, where every picture lies near the longest refresh.
            for (uneven, way, noise) in [
                (800, 1_000, 0),
                (100, 2_500, 200),
                (800, 2_500, 200),
                (800, 5_000, 1_200),
            ] {
                let outcome = Shows {
                    shortest,
                    longest,
                    frame: longest as f64 / of_the_lowest,
                    uneven,
                    way,
                    noise,
                    ..FOLLOWS_120
                }
                .after(3_000);
                assert_eq!(
                    outcome.fixed, None,
                    "{shortest} {longest} {of_the_lowest} {uneven} {way}"
                );
                // On 48 to 60 Hz a picture also waits while the display draws the last one again.
                assert!(
                    outcome.held <= 6 || shortest * 2 > longest,
                    "{} held on purpose",
                    outcome.held
                );
            }
        }
    }
}

#[test]
fn a_display_that_shows_nothing_either_way_is_left_alone_after_six_pictures() {
    // 60 fps on 60 Hz, three minutes. Found or not, at most six pictures on purpose, and the few that
    // the stream loses by itself.
    for way in [1_000, 2_500, 5_000, 7_500] {
        let outcome = Shows {
            shortest: 16_667,
            longest: 20_833,
            frame: 16_667.0,
            way,
            ..ALONE_120
        }
        .after(10_800);
        assert!(outcome.skipped <= 8, "{way}: {} skipped", outcome.skipped);
    }
}

#[test]
fn pictures_nobody_saw_do_not_end_real_vrr() {
    let mut follows = Follows::default();
    follows.asked(Some((8_333, 25_000)), false);
    let mut picture = 0;
    let mut stream = |follows: &mut Follows, seen: bool, pictures: u64| {
        for _ in 0..pictures {
            picture += 1;
            let now = 1_000_000 + picture * 16_667;
            follows.seen(seen);
            follows.presented(now, Some(picture));
            // Metal tells of a covered window's pictures that they were never shown.
            follows.shown(picture, seen.then_some(now as i64 + 2_500));
        }
        follows.follows()
    };
    assert_eq!(stream(&mut follows, true, 300), Some(true));
    // A minute in another Space, and back.
    assert_eq!(stream(&mut follows, false, 3_600), Some(true));
    assert_eq!(stream(&mut follows, true, 1_200), Some(true));
    // Covered for a moment each time, it still ends where the display tells nothing.
    follows.seen(false);
    follows.seen(true);
    for silent in 1..=600 {
        assert_eq!(follows.fixed(), None, "{silent}");
        follows.presented(100_000_000 + silent * 16_667, None);
    }
    assert_eq!(follows.fixed(), Some(Fixed::Untold));
}

#[test]
fn real_vrr_needs_a_display_that_tells_and_can() {
    let mut follows = Follows::default();
    assert_eq!(follows.follows(), None, "not asked yet");
    follows.asked(None, false);
    assert_eq!(follows.fixed(), Some(Fixed::Steps));
    // Another display, which never says when it shows a picture.
    follows.asked(Some((6_944, 20_833)), false);
    for picture in 1..600 {
        follows.presented(picture * 16_667, Some(picture));
    }
    assert_eq!(follows.follows(), Some(true));
    follows.presented(600 * 16_667, Some(600));
    assert_eq!(follows.fixed(), Some(Fixed::Untold));
    // Asked for by hand, nothing is judged.
    follows.asked(Some((6_944, 20_833)), true);
    for picture in 1..1_000 {
        follows.presented(picture * 16_667, None);
    }
    assert_eq!(follows.follows(), Some(true));
}

#[test]
fn at_the_displays_top_rate_no_picture_waits_in_metals_queue() {
    let mut follows = Follows::default();
    follows.asked(Some((8_333, 25_000)), false);
    // A stall ends: three pictures at once. Each is presented when the last one was drawn.
    let mut now = 1_000_000;
    follows.presented(now, None);
    for _ in 0..2 {
        let free = follows.free_at(now);
        assert_eq!(free - now, 8_333);
        now = free;
        follows.presented(now, None);
    }
    assert_eq!(follows.free_at(now + 9_000), now + 9_000, "free again");
}

#[test]
fn a_hitch_gets_one_real_vrr_retry_but_a_fixed_display_does_not_flap() {
    use crate::stream::present::{RECHECK_FIRST_US, VrrPacing, VrrSync, told_vrr_verdict};
    let mut follows = Follows::default();
    follows.asked(Some((8_333, 25_000)), false);
    let mut mode = PacingMode::HostTimes;
    let mut pacing = VrrPacing::new(true, PacingMode::Vsync, VrrSync::Off, mode);
    let mut serial = 0_u64;
    let mut pictures = |follows: &mut Follows, count: u64, hitch: bool| {
        for _ in 0..count {
            serial += 1;
            let issued = serial * 16_667;
            // Two pictures in a row come one whole refresh late, as on a display that goes by its own.
            let delay = if hitch && serial % 4 < 2 {
                2_500 + 8_333
            } else {
                2_500
            };
            follows.presented(issued, Some(serial));
            follows.shown(serial, Some(issued as i64 + delay));
        }
    };
    let verdict = |f: &Follows| told_vrr_verdict(true, f.follows().unwrap());
    pictures(&mut follows, 242, true);
    assert!(matches!(follows.fixed(), Some(Fixed::Rounds(_))));
    pacing.step(&mut mode, Some(&verdict(&follows)), 0);
    pacing.step(&mut mode, Some(&verdict(&follows)), 0);
    assert_eq!(mode, PacingMode::Vsync);
    assert!(!pacing.recheck_due(RECHECK_FIRST_US - 1));
    assert!(pacing.recheck_due(RECHECK_FIRST_US));
    follows.recheck();
    pacing.step(&mut mode, Some(&verdict(&follows)), RECHECK_FIRST_US);
    assert_eq!(mode, PacingMode::HostTimes);
    pictures(&mut follows, 600, false);
    assert_eq!(follows.fixed(), None);
    pictures(&mut follows, 240, true);
    assert!(matches!(follows.fixed(), Some(Fixed::Rounds(_))));
    pacing.step(&mut mode, Some(&verdict(&follows)), 30_000_000);
    pacing.step(&mut mode, Some(&verdict(&follows)), 30_000_001);
    assert_eq!(mode, PacingMode::Vsync);
    assert!(!pacing.recheck_due(u64::MAX));
    for _ in 0..5 {
        assert_eq!(follows.follows_verdict(true, || true), None);
        assert_eq!(follows.follows_verdict(false, || true), Some(false));
        assert!(matches!(follows.fixed(), Some(Fixed::Rounds(_))));
    }
    assert_eq!(follows.follows_verdict(true, || false), None);
    assert_eq!(follows.follows_verdict(false, || true), Some(true));
    pacing.step(&mut mode, Some(&verdict(&follows)), 31_000_000);
    assert_eq!(mode, PacingMode::HostTimes);
    pictures(&mut follows, 242, true);
    pacing.step(&mut mode, Some(&verdict(&follows)), 33_000_000);
    pacing.step(&mut mode, Some(&verdict(&follows)), 33_000_001);
    assert_eq!(mode, PacingMode::Vsync);
    assert!(
        !pacing.recheck_due(u64::MAX),
        "the second failure is remembered"
    );
}

/// When a 180 Hz display shows a present: after its way, or at its own next refresh.
fn shows_at_180(issued: i64, serial: u64, alone: bool) -> i64 {
    // Real refreshes are a little longer than the 5,555 us macOS tells.
    const REFRESH: i64 = 5_565;
    let ready = issued + 2_500 + (serial * 7_919 % 400) as i64;
    if alone {
        // Drawn with the rest of the desktop, for some pictures in a row a refresh later still.
        let more = (serial / 8 % 2) as i64 * REFRESH;
        (ready + more + REFRESH - 1).div_euclid(REFRESH) * REFRESH
    } else {
        ready
    }
}

#[test]
fn a_second_or_two_on_its_own_refreshes_does_not_end_real_vrr() {
    // 61 fps comes within 0.3 ms of every third refresh of 180 Hz. Another app came to the front, and
    // macOS drew the stream with the desktop for a moment.
    let mut follows = Follows::default();
    follows.asked(Some((5_555, 20_833)), false);
    for serial in 1..=3_000_u64 {
        let issued = serial as i64 * 16_393;
        follows.presented(issued as u64, Some(serial));
        let alone = (1_000..1_120).contains(&serial);
        follows.shown(serial, Some(shows_at_180(issued, serial, alone)));
        assert_eq!(follows.fixed(), None, "{serial}");
    }
}

#[test]
fn a_display_that_follows_again_gets_real_vrr_back() {
    let mut follows = Follows::default();
    follows.asked(Some((5_555, 20_833)), false);
    let mut serial = 0_u64;
    let mut needed = Vec::new();
    for _ in 0..3 {
        // Mission Control, and the display refreshes on its own.
        while follows.fixed().is_none() {
            serial += 1;
            let issued = serial as i64 * 16_393;
            follows.presented(issued as u64, Some(serial));
            follows.shown(serial, Some(shows_at_180(issued, serial, true)));
            assert!(serial < 10_000);
        }
        assert!(matches!(follows.fixed(), Some(Fixed::Rounds(_))));
        // However long that lasts, nothing says that it follows.
        for _ in 0..4_000 {
            serial += 1;
            let shown = shows_at_180(serial as i64 * 16_393, serial, true);
            assert!(!follows.shown_by_vsync(serial, Some(shown)));
        }
        let before = serial;
        loop {
            serial += 1;
            let shown = shows_at_180(serial as i64 * 16_393, serial, false);
            if follows.shown_by_vsync(serial, Some(shown)) {
                break;
            }
            assert!(serial < before + 4_000);
        }
        assert_eq!(follows.follows(), Some(true));
        needed.push(serial - before);
    }
    // Two rounds of pictures at most, the first ones partly from before, and later returns take longer.
    assert!(needed[0] <= 240 && needed[2] > needed[0], "{needed:?}");
    // A display with fixed refreshes only never gets it, whatever its pictures look like.
    follows.asked(None, false);
    assert!((1..2_000).all(|n| !follows.shown_by_vsync(n, Some(n as i64 * 16_393))));
}

#[test]
fn fullscreen_retries_missing_metal_times_but_never_a_fixed_rate_screen() {
    let mut follows = Follows::default();
    follows.asked(Some((8_333, 25_000)), false);
    for serial in 1..=600 {
        follows.presented(serial * 16_667, None);
    }
    assert_eq!(follows.fixed(), Some(Fixed::Untold));
    assert_eq!(follows.follows_verdict(true, || false), None);
    follows.recheck();
    assert_eq!(follows.fixed(), Some(Fixed::Untold));
    let _ = follows.follows_verdict(false, || true);
    assert_eq!(follows.follows(), Some(true));
    follows.presented(11_000_000, None);
    assert_eq!(follows.fixed(), None);
    follows.asked(None, false);
    assert_eq!(follows.follows_verdict(true, || false), None);
    let _ = follows.follows_verdict(false, || true);
    follows.recheck();
    assert_eq!(follows.fixed(), Some(Fixed::Steps));
}

#[test]
fn only_a_display_that_follows_tells_its_range_for_repeats() {
    let mut follows = Follows::default();
    assert_eq!(follows.panel_us(), None, "not asked yet");
    follows.asked(Some((5_556, 20_833)), false);
    assert_eq!(follows.panel_us(), Some((5_556, 20_833)));
    // Fixed steps, and Real VRR asked for by hand where no range is known.
    for forced in [false, true] {
        follows.asked(None, forced);
        assert_eq!(follows.panel_us(), None, "{forced}");
    }
}
