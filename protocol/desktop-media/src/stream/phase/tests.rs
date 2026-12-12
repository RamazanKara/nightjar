//! Unit and source-invariant tests for `stream::phase`.

use super::*;

#[test]
fn measured_latch_reports_are_bounded_and_reset_after_missing_timing() {
    let mut phase = Phase::default();
    let mut report = None;
    for n in 1..=61 {
        let now = n * 10_000;
        report = phase.sample(now - 2000, now, Some((now as i64, 10_000_000)), 0).or(report);
    }
    let report = report.unwrap();
    assert_eq!(report.lead_ns, 2_000_000);
    assert!(Report::decode(&report.encode()).is_some());
    assert_eq!(phase.sample(700_000, 700_000, None, 0), None);
    assert_eq!(phase.lead_us, None);
    assert_eq!(phase.sample(800_000, 800_000, Some((800_000, 10_000_000)), 0), None);
    assert_eq!(phase.sample(800_000, 1_100_000, Some((1_100_000, 10_000_000)), 0), None);
}

fn at(lead_ns: i32) -> Report {
    Report { frames: 60, period_ns: 8_333_333, lead_ns, spread_ns: 1_300_000 }
}

fn settled() -> SteadyReports {
    let mut steady = SteadyReports::default();
    for _ in 0..=STEADY_AFTER { steady.report(at(2_000_000), STEADY_WINDOWS); }
    steady
}

/// Reports of real runs: frames a picture early for two windows, then back.
#[test]
fn a_passing_change_of_place_never_reaches_the_host() {
    let mut steady = settled();
    for lead in [-2_640_000, -1_840_000] {
        assert_eq!(steady.report(at(lead), STEADY_WINDOWS).lead_ns, 2_000_000);
    }
    assert_eq!(steady.report(at(2_490_000), STEADY_WINDOWS).lead_ns, 2_490_000, "near the last place: as it is");
}

#[test]
fn a_window_across_a_change_of_place_keeps_the_last_spread_too() {
    let mut steady = settled();
    let across = steady.report(Report { spread_ns: 4_900_000, ..at(2_100_000) }, STEADY_WINDOWS);
    assert_eq!((across.lead_ns, across.spread_ns), (2_000_000, 1_300_000));
}

#[test]
fn a_new_place_that_lasts_reaches_the_host() {
    let mut steady = settled();
    for _ in 1..STEADY_WINDOWS {
        assert_eq!(steady.report(at(-2_500_000), STEADY_WINDOWS).lead_ns, 2_000_000);
    }
    assert_eq!(steady.report(at(-2_500_000), STEADY_WINDOWS).lead_ns, -2_500_000);
    assert_eq!(steady.report(at(-2_400_000), STEADY_WINDOWS).lead_ns, -2_400_000, "the new place is the place now");
}

#[test]
fn a_missed_refresh_goes_through_at_once() {
    let mut steady = settled();
    steady.missed();
    assert_eq!(steady.report(at(-1_000_000), STEADY_WINDOWS).lead_ns, -1_000_000);
    assert_eq!(steady.report(at(2_000_000), STEADY_WINDOWS).lead_ns, -1_000_000, "the miss counts once");
}

#[test]
fn a_new_lock_finds_its_place_unheld() {
    let mut steady = SteadyReports::default();
    for lead in [-1_530_000, 3_020_000, -210_000, -3_850_000, 2_130_000, -2_000_000] {
        assert_eq!(steady.report(at(lead), STEADY_WINDOWS).lead_ns, lead);
    }
}

#[test]
fn across_the_wrap_of_a_refresh_is_no_change_of_place() {
    let mut steady = settled();
    assert_eq!(steady.report(at(3_600_000), STEADY_WINDOWS).lead_ns, 3_600_000);
    assert_eq!(steady.report(at(4_100_000), STEADY_WINDOWS).lead_ns, 4_100_000);
    assert_eq!(steady.report(at(-4_166_000), STEADY_WINDOWS).lead_ns, -4_166_000);
}

#[test]
fn a_stream_with_refreshes_to_spare_sends_every_window_as_it_is() {
    let mut phase = Phase::default();
    let mut leads = Vec::new();
    for n in 1..=400u64 {
        let now = n * 10_000;
        // Frames move a quarter of a refresh every second.
        let ready = now - if n < 200 { 2000 } else { 4500 };
        if let Some(report) = phase.sample(ready, now, Some((now as i64, 10_000_000)), 0) { leads.push(report.lead_ns); }
    }
    assert_eq!(leads.last(), Some(&4_500_000));
}

#[test]
fn a_stream_that_skips_again_finds_its_place_unheld() {
    let mut phase = Phase::default();
    let mut leads = Vec::new();
    for n in 1..=700u64 {
        let now = n * 10_000;
        // Settled while skipping, then 2 s with refreshes to spare, then skipping a quarter of a
        // refresh later.
        let (ready, windows) = match n {
            ..=400 => (now - 2000, STEADY_WINDOWS),
            401..=600 => (now - 2000, 0),
            _ => (now - 4500, STEADY_WINDOWS),
        };
        if let Some(report) = phase.sample(ready, now, Some((now as i64, 10_000_000)), windows) { leads.push(report.lead_ns); }
    }
    assert_eq!(leads.last(), Some(&4_500_000));
}

#[test]
fn slack_is_reported_to_the_point_the_lock_aims_at() {
    let mut phase = Phase::default();
    let mut report = None;
    for n in 1..=61 {
        let now = n * 10_000;
        report = phase.sample(now - 7000, now, aimed(Some((now as i64, 10_000_000)), 5_000), 0).or(report);
    }
    assert_eq!(report.unwrap().lead_ns, 2_000_000, "ready 7 ms before the refresh is 2 ms before a deadline 5 ms ahead of it");
}

#[test]
fn a_held_picture_latches_on_the_refresh_its_hold_ends_on() {
    // Shown at refresh 100, held for 2: the grid is 100, 102, 104...
    assert_eq!(held_latch(10_000, 105, Some(100), 2, 1000), (9_000, 2000), "latest refresh 105: the grid's 104");
    assert_eq!(held_latch(10_000, 104, Some(100), 2, 1000), (10_000, 2000));
    assert_eq!(held_latch(10_000, 107, Some(100), 3, 1000), (9_000, 3000), "held 3: 106");
    assert_eq!(held_latch(10_000, 100, Some(100), 4, 1000), (10_000, 4000), "the refresh it was shown at");
    assert_eq!(held_latch(10_000, 1, Some(u32::MAX), 2, 1000), (10_000, 2000), "across the counter's wrap");
    assert_eq!(held_latch(10_000, 2, Some(u32::MAX), 3, 1000), (10_000, 3000), "held 3 across the counter's wrap");
}

#[test]
fn a_last_picture_still_waiting_latches_on_its_grids_refresh_before() {
    // The last picture waits for 101, the latest refresh is 100: held 3, its grid is 95, 98, 101.
    assert_eq!(held_latch(10_000, 100, Some(101), 3, 1000), (8_000, 3000), "98, not 100");
    assert_eq!(held_latch(10_000, 100, Some(101), 2, 1000), (9_000, 2000), "held 2: 99");
    assert_eq!(held_latch(10_000, 100, Some(102), 4, 1000), (8_000, 4000), "held 4: 98");
}

#[test]
fn without_a_hold_or_a_known_refresh_the_latch_is_the_refresh() {
    assert_eq!(held_latch(10_000, 105, Some(100), 1, 1000), (10_000, 1000));
    assert_eq!(held_latch(10_000, 105, None, 2, 1000), (10_000, 1000), "no picture shown yet");
}

#[test]
fn a_held_stream_reports_its_slack_over_the_held_period() {
    let mut phase = Phase::default();
    let mut report = None;
    for n in 1..=61 {
        let now = n * 16_667;
        // Latched every 16.7 ms (60 fps held 2 refreshes on 120 Hz), ready 3 ms before.
        report = phase.sample(now - 3000, now, Some((now as i64, 16_666_666)), 0).or(report);
    }
    let report = report.unwrap();
    assert_eq!((report.period_ns, report.lead_ns), (16_666_666, 3_000_000));
    assert!(Report::decode(&report.encode()).is_some(), "the host takes a period of a stream frame");
}

/// `HeldAnchor::hold` of a fresh anchor, which never moves the turns earlier: a guard of 50
/// ticks into the refresh before the turn.
fn held_wait(now: u64, sync_ticks: u64, sync_refresh: u32, last: Option<u32>, held: u32, period: u64, margin: u64) -> u64 {
    HeldAnchor::default().hold(now, sync_ticks, sync_refresh, last, held, period, margin, 50, u64::MAX, 0)
}

#[test]
fn a_held_picture_waits_for_its_turn_and_a_late_one_goes_at_once() {
    // Refresh 100 at tick 10_000, 1000 ticks a refresh, margin 300; last picture shown at 100.
    assert_eq!(held_wait(10_100, 10_000, 100, Some(100), 2, 1000, 300), 950, "turn 102: after refresh 101 at 11_000");
    assert_eq!(held_wait(10_100, 10_000, 101, Some(100), 2, 1000, 300), 0, "the refresh before the turn has come: at once");
    assert_eq!(held_wait(10_100, 10_000, 100, Some(100), 3, 1000, 300), 1_950, "held 3");
    assert_eq!(held_wait(10_800, 10_000, 102, Some(100), 2, 1000, 300), 0, "past its turn: at once");
    assert_eq!(held_wait(10_100, 10_000, 100, Some(101), 2, 1000, 300), 1_950, "the last one still waits for 101");
    assert_eq!(held_wait(10_100, 10_000, 0, Some(u32::MAX), 2, 1000, 300), 0, "across the counter's wrap: refresh 1 at 11_000");
}

/// The present goes out just after the refresh that opens the turn, not at the desktop's
/// deadline: the swap chain then has all but the guard of the refresh to latch the flip into the
/// turn.
#[test]
fn a_held_pictures_present_goes_out_after_the_refresh_that_opens_its_turn() {
    // 120 Hz in µs: refresh 100 at 833_300, 8_333 a refresh, the deadline 5_000 before a
    // refresh, the guard 400. The last picture was shown at refresh 100, so the turn is 102.
    let (sync, ticks) = (100, 833_300);
    let (period, margin) = (8_333, 5_000);
    let hold = |now| HeldAnchor::default().hold(now, ticks, sync, Some(100), 2, period, margin, 400, u64::MAX, 0);
    assert_eq!(hold(835_300), period + 400 - 2_000, "the present goes out 400 µs after refresh 101, 7.9 ms before the turn");
    // Ready inside the refresh that opens its turn: at once, which latches the turn.
    assert_eq!(hold(842_500), 0);
    // Later than the turn's deadline: the first turn it still makes, and at once.
    let mut anchor = HeldAnchor::default();
    assert_eq!(anchor.hold(849_000, ticks, sync, Some(100), 2, period, margin, 400, u64::MAX, 0), 0);
    assert_eq!(anchor.pending, Some(103), "past 102's deadline: 103");
}

#[test]
fn without_a_hold_or_a_known_last_picture_nothing_waits() {
    assert_eq!(held_wait(10_100, 10_000, 100, Some(100), 1, 1000, 300), 0);
    assert_eq!(held_wait(10_100, 10_000, 100, None, 2, 1000, 300), 0);
    assert_eq!(held_wait(0, 50_000, 100, Some(100), 2, 1000, 0), 3_000, "never more than the hold and one refresh");
}

/// The guard is the constant unless a measurement sets one (`NIGHTJAR_HELD_GUARD_US`), and the
/// aim moves with it, so a device run can A/B where the present lands in its turn.
#[test]
fn the_guard_is_the_constant_unless_a_measurement_sets_one() {
    assert_eq!(held_guard_us(None), HELD_LATCH_GUARD_US);
    assert_eq!(held_guard_us(Some(0)), 0);
    assert_eq!(held_guard_us(Some(1_000)), 1_000);
    assert_eq!(held_present_lead_us(8_333, held_guard_us(Some(1_000))), 7_333);
}

/// A guard at or past the period would aim the present at the turn itself, with nothing of the
/// refresh left to latch it: the clamp keeps the lead at half a refresh, in the report and in the
/// hold alike.
#[test]
fn a_guard_at_or_past_the_period_is_clamped_to_half_a_refresh() {
    assert_eq!(held_present_lead_us(8_334, 8_334), 4_167, "a guard of the whole period");
    assert_eq!(held_present_lead_us(8_334, 8_334 * 2), 4_167, "past it");
    assert_eq!(held_present_lead_us(8_334, u64::MAX), 4_167, "a typo's");
    assert_eq!(held_present_lead_us(8_334, 4_167), 4_167, "half is the most");
    assert_eq!(held_present_lead_us(8_334, 400), 7_934, "the default is well below it");
    // 120 Hz: refresh 100 at 833_300, the turn 102 at 849_966; half a refresh of guard puts the
    // present at 845_799, and the picture arrived at 834_000 waits for it.
    let mut anchor = HeldAnchor::default();
    let wait = anchor.hold(834_000, 833_300, 100, Some(100), 2, 8_333, 5_000, u64::MAX, u64::MAX, 0);
    assert_eq!(wait, 11_799, "half a refresh after the refresh that opens the turn, less the arrival");
    assert_eq!(anchor.pending, Some(102));
}

/// The phase lock and the hold are one: the aim the report sends is the hold's own target
/// (`held_present_lead_us`), so a steering host delivers the picture before the present and the
/// hold waits the lock's margin. Aimed at the deadline the turn must make instead, the lock
/// delivered after the present target and the hold clamped to nothing.
#[test]
fn a_steering_lock_delivers_at_the_present_lead_and_the_hold_waits() {
    use rubylight_protocol::phase_lock::PhaseLock;
    // 120 Hz: refresh 100 at 833_300 (the last picture's), 101 at 841_633, the turn 102 at
    // 849_966; the deadline 5_000 before a refresh, the report's period 2 refreshes.
    let (period, guard, margin, laps) = (8_333u64, HELD_LATCH_GUARD_US, 5_000u64, 16_666u64);
    let lead = held_present_lead_us(period, guard);
    assert_eq!(lead, period - guard);
    // The lock puts the early edge `DEFAULT_MARGIN_NS` past the reported aim, µs.
    let lock_us = PhaseLock::DEFAULT_MARGIN_NS / 1_000;
    let (turn, latch) = (849_966i64, 833_300i64);
    let ready = turn - lead as i64 - lock_us;
    let (aimed_latch, report_period_ns) = aimed(Some((latch, (laps * 1_000) as i64)), lead as i64).unwrap();
    assert_eq!(aimed_latch - ready + report_period_ns / 1_000, lock_us, "the lock reads its own margin, one report period on");
    let mut anchor = HeldAnchor::default();
    let wait = anchor.hold(ready as u64, latch as u64, 100, Some(100), 2, period, margin, guard, u64::MAX, 0);
    assert_eq!(wait as i64, lock_us, "delivered before its present: the hold waits");
    assert_eq!(ready + wait as i64, turn - lead as i64, "just after the refresh that opens the turn");
    assert_eq!(anchor.pending, Some(102));
    // Aimed at the deadline instead: ready after the present target, and nothing waits.
    let late_ready = turn - margin as i64 - lock_us;
    let late_wait = HeldAnchor::default().hold(late_ready as u64, 841_633, 101, Some(100), 2, period, margin, guard, u64::MAX, 0);
    assert_eq!(late_wait, 0, "the present goes out on the draw's completion, after the refresh that opens the turn");
    assert!(late_ready > turn - lead as i64, "after the present target");
}

#[test]
fn the_anchor_is_the_last_pictures_refresh_not_a_redraws() {
    let mut anchor = HeldAnchor::default();
    assert_eq!(anchor.last_refresh(5, 100, 100, false), None, "no picture yet");
    anchor.presented(7);
    assert_eq!(anchor.last_refresh(6, 100, 101, false), Some(102), "still waiting: the next refresh");
    assert_eq!(anchor.last_refresh(7, 102, 102, false), Some(102), "shown");
    // A redraw (present 8) shown at 103 leaves the turns counting from 102.
    assert_eq!(anchor.last_refresh(8, 103, 103, false), Some(102));
    anchor.presented(10);
    assert_eq!(anchor.last_refresh(9, 104, 104, false), Some(105), "the next picture waits");
    assert_eq!(anchor.last_refresh(11, 106, 106, false), None, "passed by a redraw unseen: not known");
    anchor.presented(1);
    assert_eq!(anchor.last_refresh(u32::MAX, 106, 106, false), Some(107), "waiting across the counter's wrap");
}

/// Another display or stream rate: the next picture counts from the first one shown after it,
/// not from the old grid's aim or lateness. The rate the turns count on is compared: the same
/// rate keeps them, which is every present of a stream that did not change.
#[test]
fn a_rate_change_starts_the_turns_over() {
    let mut anchor = HeldAnchor::default();
    anchor.presented(7);
    assert_eq!(anchor.last_refresh(7, 100, 100, false), Some(100));
    anchor.hold(100_500, 100_000, 100, Some(100), 2, 1000, 300, 50, u64::MAX, 0);
    anchor.presented(8);
    assert_eq!(anchor.last_refresh(7, 100, 101, false), Some(102), "the old grid's aim");
    assert!(!anchor.restart_on_rate_change(2, 2), "the same rate keeps the turns");
    assert_eq!(anchor.last_refresh(7, 100, 101, false), Some(102), "nothing started over");
    assert!(anchor.restart_on_rate_change(2, 3), "a new rate starts them over");
    assert_eq!(anchor.last_refresh(7, 100, 101, false), None, "nothing known of a picture after the change");
    assert_eq!(anchor.pending, None);
    assert_eq!(anchor.hold(101_500, 101_000, 101, None, 3, 1000, 300, 50, u64::MAX, 0), 0, "nothing held yet");
    anchor.presented(9);
    assert_eq!(anchor.last_refresh(8, 102, 102, false), Some(103), "an unaimed picture shows at the next refresh");
}

#[test]
fn a_held_picture_counts_from_the_refresh_its_hold_aimed_it_at_until_it_is_seen() {
    let mut anchor = HeldAnchor::default();
    // Last picture shown at 100 (present 7); the next one's turn is 102.
    anchor.presented(7);
    assert_eq!(anchor.last_refresh(7, 100, 100, false), Some(100));
    assert_eq!(anchor.hold(10_100, 10_000, 100, Some(100), 2, 1000, 300, 50, u64::MAX, 0), 950);
    anchor.presented(8);
    // The statistics still name present 7 at the latest refresh 101: its turn, not 102.
    assert_eq!(anchor.last_refresh(7, 100, 101, false), Some(102), "aimed at 102");
    assert_eq!(anchor.last_refresh(7, 100, 100, false), Some(102), "even read a refresh behind");
    assert_eq!(anchor.last_refresh(7, 100, 102, false), Some(103), "102 is covered and the presents leave it out: it missed");
    assert_eq!(anchor.last_refresh(7, 100, 102, true), Some(102), "read a refresh stale: it may be showing at its aim");
    assert_eq!(anchor.last_refresh(7, 100, 103, false), Some(104), "103 came and it is still unseen: 104 at the earliest");
    // A redraw (present 9) passed it unseen: still its aimed refresh, not unknown.
    assert_eq!(anchor.last_refresh(9, 103, 103, false), Some(102));
    // Seen a refresh late: the refresh it was shown at.
    anchor.presented(10);
    assert_eq!(anchor.last_refresh(10, 105, 105, false), Some(105), "the statistics win");
}

/// A display whose composition lands a picture a refresh after the refresh its hold aimed it at
/// shows it there; while the statistics lag, the turns must count from that refresh too. Counting
/// a picture from its aim and the next one from the display gave holds of 3 and 1 in turn.
#[test]
fn a_picture_the_statistics_have_not_named_yet_counts_from_where_the_display_shows_it() {
    let mut anchor = HeldAnchor::default();
    anchor.presented(1);
    // Picture 2's hold aims it at 102; the display shows it at 103, a refresh after the aim.
    assert_eq!(anchor.hold(100_500, 100_000, 100, Some(100), 2, 1000, 300, 50, u64::MAX, 0), 550);
    anchor.presented(2);
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(103), "seen a refresh after its aim");
    // Picture 3 is aimed at 105, and the display will show it at 106. While the statistics still
    // name picture 2, its turn counts from 106, not from the aim 105.
    assert_eq!(anchor.hold(103_500, 103_000, 103, Some(103), 2, 1000, 300, 50, u64::MAX, 0), 550);
    anchor.presented(3);
    assert_eq!(anchor.last_refresh(2, 103, 104, false), Some(106));
    // A display that shows pictures where they were aimed counts from the aim.
    let mut on_time = HeldAnchor::default();
    on_time.presented(1);
    assert_eq!(on_time.hold(100_500, 100_000, 100, Some(100), 2, 1000, 300, 50, u64::MAX, 0), 550);
    on_time.presented(2);
    assert_eq!(on_time.last_refresh(2, 102, 102, false), Some(102));
    assert_eq!(on_time.hold(102_500, 102_000, 102, Some(102), 2, 1000, 300, 50, u64::MAX, 0), 550);
    on_time.presented(3);
    assert_eq!(on_time.last_refresh(2, 102, 103, false), Some(104), "the aim");
}

#[test]
fn a_late_picture_is_aimed_at_the_first_refresh_whose_deadline_it_makes() {
    let mut anchor = HeldAnchor::default();
    // Turn 102 at 12_000 passed (now 12_900, margin 300), and 103's deadline (12_700) too: 104.
    assert_eq!(anchor.hold(12_900, 12_000, 102, Some(100), 2, 1000, 300, 50, u64::MAX, 0), 0);
    anchor.presented(5);
    assert_eq!(anchor.last_refresh(4, 101, 102, false), Some(104));
}

/// A stream faster than the held rate must not shorten a hold: a picture takes its own turn,
/// `held` refreshes after the last one, and the pacer drops the picture it replaces instead
/// (`Pacer::take_due`).
#[test]
fn a_stream_faster_than_the_held_rate_still_takes_a_whole_hold() {
    let mut anchor = HeldAnchor::default();
    // 120 Hz and 60 fps in µs: refresh 100 at 833_300, the last picture shown there.
    let (period, margin) = (8_333, 5_000);
    // A picture ready right after the refresh, where a faster source's next picture would come:
    // its turn is 102, two refreshes after 100, and it waits for that turn's open.
    assert_eq!(anchor.hold(834_000, 833_300, 100, Some(100), 2, period, margin, 400, EARLY_SPARE_US, EARLY_FOR_US), period + 400 - 700);
    assert_eq!(anchor.pending, Some(102));
    // Ready just after the last picture's own turn: still two refreshes after it, not one.
    anchor.presented(2);
    assert_eq!(anchor.hold(850_500, 849_966, 102, Some(102), 2, period, margin, 400, EARLY_SPARE_US, EARLY_FOR_US), period + 400 - 534);
    assert_eq!(anchor.pending, Some(104));
}

/// Every picture takes a refresh of the same phase on the display's grid (`held` after the one
/// before), whatever phase of a refresh it comes in at, so the holds all come out equal.
#[test]
fn the_turns_keep_one_phase_on_the_refresh_grid() {
    // 40 fps on 120 Hz: a picture every 3 refreshes of 1000 ticks, margin 300, guard 50.
    let mut anchor = HeldAnchor::default();
    anchor.presented(1);
    let mut shown = vec![100u32];
    for (sync, offset) in [(100u32, 500u64), (103, 600), (106, 400), (109, 900)] {
        let last = anchor.last_refresh(shown.len() as u32, *shown.last().unwrap(), sync, false);
        let wait = anchor.hold(sync as u64 * 1000 + offset, u64::from(sync) * 1000, sync, last, 3, 1000, 300, 50, u64::MAX, 0);
        assert_eq!(wait + offset, 2_050, "waits for the refresh that opens its turn, whatever its arrival");
        let aim = anchor.pending.unwrap();
        assert_eq!(aim, last.unwrap() + 3, "aimed on the grid");
        anchor.presented(shown.len() as u32 + 1);
        shown.push(aim);
    }
    assert_eq!(shown, [100, 103, 106, 109, 112]);
}

#[test]
fn a_clocked_hold_counts_its_turns_from_the_last_pictures_time() {
    let mut clock = HeldClock::default();
    assert_eq!(clock.hold(10_000, 2, 8_333, 5_000, HELD_LATCH_GUARD_US), 0, "no picture yet");
    assert_eq!(clock.timing(10_000, 2, 8_333), None);
    // Shown at 100_000; the next one's turn 116_666, opened by the refresh at 108_333.
    clock.presented(1);
    clock.shown(1, 100_000);
    clock.shown(9, 105_000);
    assert_eq!(clock.hold(103_000, 2, 8_333, 5_000, HELD_LATCH_GUARD_US), 5_733, "after the refresh that opens the turn at 108_333");
    assert_eq!(clock.timing(103_000, 2, 8_333), Some((100_000, 16_666_000)));
    assert_eq!(clock.timing(130_000, 2, 8_333), Some((116_666, 16_666_000)));
    // Until its feedback comes, the next counts from the refresh the hold aimed this one at.
    clock.presented(2);
    assert_eq!(clock.hold(118_000, 2, 8_333, 5_000, HELD_LATCH_GUARD_US), 7_399, "from 116_666: turn 133_332, opened at 124_999");
    assert_eq!(clock.timing(118_000, 2, 8_333), Some((116_666, 16_666_000)));
    // The feedback says it was a refresh late: from there.
    clock.shown(2, 124_999);
    assert_eq!(clock.hold(126_000, 2, 8_333, 5_000, HELD_LATCH_GUARD_US), 7_732);
    // A late picture aims at the first refresh whose deadline it makes, and counts on from it.
    let mut clock = HeldClock::default();
    clock.presented(1);
    clock.shown(1, 100_000);
    assert_eq!(clock.hold(113_000, 2, 8_333, 5_000, HELD_LATCH_GUARD_US), 0);
    clock.presented(2);
    assert_eq!(clock.timing(130_000, 2, 8_333), Some((124_999, 16_666_000)), "aimed at 124_999");
}

/// Wayland in the order the renderer runs: the hold, the present, and the poll of the answers,
/// which comes before the next picture's hold.
#[test]
fn a_clocked_hold_engages_in_the_renderers_order() {
    const P: u64 = 8_333;
    let mut clock = HeldClock::default();
    // Picture 1 at 100_000 (nothing known: at once), shown at the refresh 108_333.
    assert_eq!(clock.hold(100_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 0);
    clock.presented(1);
    // Picture 2, 16.7 ms on: the poll before its hold brings 1's answer.
    clock.shown(1, 108_333);
    assert_eq!(clock.hold(116_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 116_666 + 400 - 116_000, "after the refresh that opens the turn 108_333 + 2 refreshes");
    assert_eq!(clock.timing(116_000, 2, P), Some((108_333, 16_666_000)), "the report has a grid");
    clock.presented(2);
    // Picture 3 before 2's answer came: from the refresh 2 was aimed at.
    assert_eq!(clock.hold(132_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 133_332 + 400 - 132_000);
    clock.presented(3);
    assert!(clock.timing(140_000, 2, P).is_some());
}

/// Answers that come only after the next picture went out (the old order, or a compositor that
/// answers late) still start the turns: the last picture shows a hold after the one answered.
#[test]
fn a_late_answer_for_the_picture_before_starts_the_turns() {
    const P: u64 = 8_333;
    let mut clock = HeldClock::default();
    assert_eq!(clock.hold(100_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 0);
    clock.presented(1);
    assert_eq!(clock.hold(116_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 0, "nothing known yet");
    clock.presented(2);
    clock.shown(1, 108_333);
    // 2 counts as shown at 108_333 + 2 refreshes = 124_999: 3's turn 141_665, opened at 133_332.
    assert_eq!(clock.hold(132_000, 2, P, 5_000, HELD_LATCH_GUARD_US), 133_332 + 400 - 132_000);
    assert_eq!(clock.timing(132_000, 2, P), Some((124_999, 16_666_000)));
    // An answer for an older picture, or one the last picture already has, changes nothing.
    clock.presented(3);
    clock.shown(1, 200_000);
    clock.shown(2, 124_999);
    assert_eq!(clock.timing(145_000, 2, P), Some((141_665, 16_666_000)));
}

#[test]
fn the_feedback_is_unknown_until_an_answer_was_due() {
    assert_eq!(glass_times(None, None, None, 5_000_000), HeldTimes::Unknown, "no picture yet");
    assert_eq!(glass_times(Some(true), Some(1_000_000), None, 1_500_000), HeldTimes::Unknown, "the first answer not due yet");
    assert_eq!(glass_times(Some(true), Some(1_000_000), None, 2_000_000), HeldTimes::Untold, "due and absent");
    assert_eq!(glass_times(Some(true), Some(1_000_000), Some(1_020_000), 1_500_000), HeldTimes::Told);
    assert_eq!(glass_times(Some(true), Some(1_000_000), Some(1_020_000), 2_100_000), HeldTimes::Untold, "answers stopped");
    assert_eq!(glass_times(Some(false), Some(1_000_000), None, 1_000_000), HeldTimes::Untold, "not offered, or untimed");
}

#[test]
fn a_window_composed_at_60_hz_cannot_count_four_refreshes_per_60_fps_frame() {
    // A window on a 240 Hz display. DXGI reports one refresh per 16.67 ms,
    // including repeated reads and occasional skips, instead of four.
    let mut stats = StatsWatch::default();
    let period = 4_167;
    for (frame, refresh) in [0, 1, 1, 3, 4, 5, 6, 8, 9].into_iter().enumerate() {
        let valid = stats.refresh_matches(1_000 + u64::from(refresh) * 16_667, 81 + refresh, period);
        stats.read(valid, frame as u64 * 16_667);
    }
    assert_eq!(stats.times(150_000), HeldTimes::Untold);
    // After the retry interval, a correct display clock is usable again.
    let retry = STATS_RETRY_US + 150_000;
    assert_eq!(stats.times(retry), HeldTimes::Told);
    assert!(stats.refresh_matches(151_003 + 480 * period, 90 + 480, period));
    stats.read(true, retry);
    assert_eq!(stats.times(retry + 1), HeldTimes::Told);
}

#[test]
fn one_slow_refresh_sample_cannot_disable_fractional_vsync() {
    let mut stats = StatsWatch::default();
    assert!(stats.refresh_matches(1_000, 20, 4_167));
    // One long gap, followed by a normal clock. Re-reading the same sample
    // between pictures must not count as another bad measurement.
    for _ in 0..4 {
        assert!(stats.refresh_matches(101_000, 26, 4_167));
    }
    assert!(stats.refresh_matches(151_000, 38, 4_167));
    assert!(stats.refresh_matches(251_000, 44, 4_167));
    assert!(stats.refresh_matches(301_000, 56, 4_167));
}

#[test]
fn refresh_check_accepts_skipped_samples_jitter_wrap_and_a_mode_change() {
    let mut stats = StatsWatch::default();
    let start = u32::MAX - 6;
    for n in [0u32, 4, 4, 8, 12, 24, 28, 40] {
        let ticks = 1_000 + u64::from(n) * 4_167 + if n == 8 { 950 } else { 0 };
        assert!(stats.refresh_matches(ticks, start.wrapping_add(n), 4_167));
    }
    assert!(stats.refresh_matches(200_000, 1, 8_333));
    assert!(stats.refresh_matches(300_000, 13, 8_333));
}

#[test]
fn statistics_that_keep_failing_hold_nothing_for_a_while() {
    let mut stats = StatsWatch::default();
    assert_eq!(stats.times(0), HeldTimes::Told);
    stats.read(false, 1_000);
    assert_eq!(stats.times(2_000), HeldTimes::Told, "a single failure passes");
    stats.read(true, 3_000);
    stats.read(false, 4_000);
    assert_eq!(stats.times(5_000), HeldTimes::Told, "failures not in a row");
    stats.read(false, 6_000);
    assert_eq!(stats.times(7_000), HeldTimes::Untold);
    assert_eq!(stats.times(4_000 + STATS_RETRY_US), HeldTimes::Told, "tried again");
    stats.read(false, 4_000 + STATS_RETRY_US);
    assert_eq!(stats.times(5_000 + STATS_RETRY_US), HeldTimes::Untold, "still failing: another wait");
    stats.read(true, 6_000 + STATS_RETRY_US);
    stats.read(false, 7_000 + STATS_RETRY_US);
    assert_eq!(stats.times(8_000 + STATS_RETRY_US), HeldTimes::Told);
}

/// The span of `source` from `from` to the next `fn ` at the same indent.
fn function<'a>(source: &'a str, from: &str) -> &'a str {
    let start = source.find(from).unwrap_or_else(|| panic!("{from}"));
    let rest = &source[start + from.len()..];
    &rest[..rest.find("\n    pub fn ").or_else(|| rest.find("\n    fn ")).unwrap_or(rest.len())]
}

#[test]
fn the_answers_are_polled_before_the_hold_and_the_present() {
    let present = function(include_str!("../render.rs"), "pub fn present(");
    let poll = present.find("self.glass.poll(").expect("present polls the answers");
    assert!(poll < present.find("self.hold_for_turn_lending(").unwrap(), "before the hold with Frame Warp");
    assert!(poll < present.find("self.kms_flip(").unwrap(), "before the present and its hold");
    assert!(present.find("self.held_clock.presented(").unwrap() > present.find("self.kms_flip(").unwrap());
}

#[test]
fn with_frame_warp_the_hold_comes_before_its_shift() {
    let render = include_str!("../render.rs");
    let present = function(render, "pub fn present(");
    assert!(present.find("self.hold_for_turn_lending(").unwrap() < present.find("warp.draw()").unwrap());
    // Held once: the presents themselves hold only without Frame Warp (KMS's commit lends the input with Frame Warp too, but holds only without it).
    for flip in ["fn render_flip(", "fn kms_flip(&mut self, window"] {
        let body = function(render, flip);
        for (at, _) in body.match_indices("self.hold_for_turn(") {
            let line = body[..at].rsplit('\n').next().unwrap();
            assert!(line.contains("self.frame_warp.is_none()"), "{flip}");
        }
    }
}

/// Keys, clicks and controllers leave from their own threads while a hold waits (`direct_motion`),
/// also where the present has not lent them yet: Frame Warp's hold before its draw, and KMS's.
#[test]
fn input_is_lent_while_a_hold_waits() {
    let render = include_str!("../render.rs");
    let lending = function(render, "fn hold_for_turn_lending(");
    let lent = lending.find("self.direct_motion.presenting(Some(").expect("lends the input");
    let hold = lending.find("self.hold_for_turn(").unwrap();
    assert!(lent < hold && hold < lending.find("self.direct_motion.presenting(None)").unwrap());
    let kms = function(render, "fn kms_flip(&mut self, window");
    let lent = kms.find("self.direct_motion.presenting(Some(").expect("KMS lends the input");
    let hold = kms.find("self.hold_for_turn(").unwrap();
    let commit = kms.find("Scanout::commit").unwrap();
    let back = kms.find("self.direct_motion.presenting(None)").unwrap();
    assert!(lent < hold && hold < commit && commit < back, "lent from the hold until the commit returns");
    assert!(back < kms.find("if committed.is_err()").unwrap(), "given back on the failed commit's path too");
    // With Frame Warp too: its hold before the shift gave the input back (never nested), and the
    // commit still waits for the turn's refresh.
    assert!(kms.contains("let holds = picture && self.vrr.held(") && kms.contains("let lends = holds || "), "lent whether or not Frame Warp held before");
    let lend_line = kms[..lent].rsplit('\n').next().unwrap();
    assert!(lend_line.contains("if lends {"), "{lend_line}");
    let back_line = kms[..back].rsplit('\n').next().unwrap();
    assert!(back_line.contains("if lends {"), "given back on the same condition: {back_line}");
    // Without Frame Warp the renderer's present lends it before its own hold.
    let flip = function(render, "fn render_flip(");
    assert!(flip.find("self.direct_motion.presenting(Some(").unwrap() < flip.find("self.hold_for_turn(").unwrap());
}

#[test]
fn a_display_change_starts_the_held_turns_over() {
    let changed = function(include_str!("../mod.rs"), "pub fn display_changed(");
    assert!(changed.contains("(self.held_anchor, self.held_clock, self.held_stats) = Default::default();"));
}

/// The condition reaches the turns through `sync_vrr`, which reads the rate the pacer holds and
/// sets the new one after it: a restart moved outside that comparison would reset the anchor
/// every present and stop all holding.
#[test]
fn the_rate_change_reaches_the_turns_before_the_new_rate_holds() {
    let sync = function(include_str!("../render.rs"), "fn sync_vrr(");
    let restarted = sync.find("restart_on_rate_change(self.vrr.refreshes, refreshes)").expect("looks at the rate");
    assert!(restarted < sync.find("self.vrr.set_refreshes(refreshes)").unwrap(), "before the new rate holds");
}

#[test]
fn pictures_a_refresh_early_for_long_enough_move_the_turns_a_refresh_earlier() {
    let mut anchor = HeldAnchor::default();
    // 40 fps held 3 refreshes of 1000 ticks, margin 300, guard 50: the last picture at 100 (tick
    // 10_000), turn 103 at 13_000, opened by refresh 102 at 12_000. A picture ready at 10_000 is
    // early enough for 102's open too, with 1_050 to spare.
    let hold = |anchor: &mut HeldAnchor, now| anchor.hold(now, 10_000, 100, Some(100), 3, 1000, 300, 50, 1_000, 5_000);
    assert_eq!(hold(&mut anchor, 10_000), 2_050, "the turn, 103");
    assert_eq!(hold(&mut anchor, 14_000), 0, "a late one: the run starts over");
    assert_eq!(hold(&mut anchor, 10_000), 2_050, "early since 10_000");
    assert_eq!(hold(&mut anchor, 15_400), 0, "4900 later and late");
    assert_eq!(hold(&mut anchor, 10_000), 2_050);
    // Early all the way from 10_000 to 15_000: one move, to 102.
    let mut anchor = HeldAnchor::default();
    assert_eq!(anchor.hold(10_000, 10_000, 100, Some(100), 3, 1000, 300, 50, 1_000, 5_000), 2_050);
    assert_eq!(anchor.hold(15_000, 15_000, 105, Some(105), 3, 1000, 300, 50, 1_000, 5_000), 1_050, "moved: 107 for 108");
    anchor.presented(9);
    assert_eq!(anchor.last_refresh(8, 105, 105, false), Some(107));
    assert_eq!(anchor.hold(15_000, 15_000, 105, Some(105), 3, 1000, 300, 50, 1_000, 5_000), 2_050, "the run starts over");
    // Too little to spare (250 of 1000) never moves them.
    let mut anchor = HeldAnchor::default();
    for now in [10_600, 13_000, 20_000] {
        assert_eq!(anchor.hold(now, now - 800, 100, Some(100), 3, 1000, 300, 50, 1_000, 5_000), 1_250);
    }
}

#[test]
fn latch_time_accepts_past_and_upcoming_qpc_anchors_within_100ms() {
    let freq = 10_000_000u64; // 10 MHz QPC = 10 ticks/us
    let now_us = 5_000_000u64;
    let period_ns = 8_333_333i64;
    // Past anchor (4 ms ago)
    assert_eq!(latch_time_us(now_us, 1_000_000, 960_000, freq, period_ns), Some((4_996_000, period_ns)));
    // Upcoming DWM qpcVBlank (4 ms in the future: latch > counter)
    assert_eq!(latch_time_us(now_us, 1_000_000, 1_040_000, freq, period_ns), Some((5_004_000, period_ns)));
    // More than 100 ms in the past or future is rejected
    assert_eq!(latch_time_us(now_us, 2_000_000, 999_990, freq, period_ns), None);
    assert_eq!(latch_time_us(now_us, 1_000_000, 2_000_010, freq, period_ns), None);
    assert_eq!(latch_time_us(now_us, 1_000_000, 1_000_000, 0, period_ns), None);
}

#[test]
fn persistent_compositor_offset_keeps_the_held_cadence_and_recovers() {
    // 60 fps held for 2 refreshes on a 120 Hz display (8_333 us period, 5_000 us margin, 400 us guard)
    // under windowed DWM where every presented frame lands 1 refresh after its aimed refresh.
    const P: u64 = 8_333;
    const M: u64 = 5_000;
    const G: u64 = 400;
    let lead = held_present_lead_us(P, G);
    let mut anchor = HeldAnchor::default();
    anchor.presented(1);

    // Picture 2 is aimed at 102, shown by DWM at 103 (first +1 observation).
    // Calling last_refresh twice for the same picture (as timing() + held_wait_us() do)
    // must keep the single-late behavior and not promote compose_offset prematurely.
    assert_eq!(anchor.hold(100 * P + 1_000, 100 * P, 100, Some(100), 2, P, M, G, u64::MAX, 0), P + G - 1_000);
    anchor.presented(2);
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(103));
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(103));

    // Picture 3 is aimed at 105; DWM shows it at 106 (second consecutive +1 observation).
    // compose_offset engages at 1, so last_refresh returns 105 (aim grid) instead of 106.
    assert_eq!(anchor.hold(103 * P + 1_000, 103 * P, 103, Some(103), 2, P, M, G, u64::MAX, 0), P + G - 1_000);
    anchor.presented(3);
    assert_eq!(anchor.last_refresh(3, 106, 106, false), Some(105));

    // Pictures 4..=8: steady +2 aim cadence (107, 109, 111, 113, 115) while DWM displays at aim + 1
    // (108, 110, 112, 114, 116) — zero 3-refresh stalls and wait <= 1 refresh + guard.
    let mut aims = Vec::new();
    let mut shown = vec![103u32, 106];
    let mut last = Some(105u32);
    for idx in 4..=8u32 {
        let sync = *shown.last().unwrap();
        let wait = anchor.hold(u64::from(sync) * P + 100, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
        assert_eq!(wait, G - 100, "wait stays under one refresh, never ~25 ms");
        let aim = anchor.pending.unwrap();
        aims.push(aim);
        anchor.presented(idx);
        let dwm_shown = aim + 1;
        shown.push(dwm_shown);
        last = anchor.last_refresh(idx, dwm_shown, dwm_shown, false);
        assert_eq!(last, Some(aim));
    }
    assert_eq!(aims, [107, 109, 111, 113, 115]);
    assert!(shown[1..].windows(2).all(|w| w[1] - w[0] == 2), "steady 60 fps display cadence after offset locks: {shown:?}");

    // Recovery: once DWM begins showing pictures at their aimed refresh (raw_diff == 0),
    // compose_offset and prev_late reset.
    let sync = *shown.last().unwrap();
    let _ = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
    let aim = anchor.pending.unwrap();
    anchor.presented(9);
    assert_eq!(anchor.last_refresh(9, aim, aim, false), Some(aim), "resumed on-time display clears offset");

    // A single late picture after recovery is treated as single-late again (returns raw present_refresh),
    // not persistent compose_offset.
    let _ = anchor.hold(u64::from(aim) * P + 1_000, u64::from(aim) * P, aim, Some(aim), 2, P, M, G, u64::MAX, 0);
    let next_aim = anchor.pending.unwrap();
    assert_eq!(next_aim, aim + 2);
    anchor.presented(10);
    assert_eq!(anchor.last_refresh(10, next_aim + 1, next_aim + 1, false), Some(next_aim + 1));
    assert_eq!(lead, P - G);
}

#[test]
fn persistent_compositor_offset_after_a_frame_gap_and_rate_change_reset() {
    const P: u64 = 8_333;
    const M: u64 = 5_000;
    const G: u64 = 400;
    let mut anchor = HeldAnchor::default();
    anchor.presented(1);

    // Steady state while statistics lag behind (present_count < self.picture).
    for idx in 2..=5u32 {
        let sync = 100 + (idx - 2) * 2;
        let last = anchor.last_refresh(idx - 2, sync - 2, sync, false);
        let _ = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
        anchor.presented(idx);
    }

    // Gap: picture 6 arrives 10 refreshes later, and statistics catch up to present_count == 6
    // showing at aimed + 1.
    let last_before_gap = anchor.last_refresh(5, 108, 118, false);
    assert_eq!(anchor.hold(118 * P + 1_000, 118 * P, 118, last_before_gap, 2, P, M, G, u64::MAX, 0), 0);
    let aim6 = anchor.pending.unwrap();
    anchor.presented(6);
    assert_eq!(anchor.last_refresh(6, aim6 + 1, aim6 + 1, false), Some(aim6 + 1), "first +1 after gap");

    // Picture 7 also lands at aimed + 1: persistent offset activates and restores +2 cadence.
    let sync7 = aim6 + 1;
    let _ = anchor.hold(u64::from(sync7) * P + 1_000, u64::from(sync7) * P, sync7, Some(aim6 + 1), 2, P, M, G, u64::MAX, 0);
    let aim7 = anchor.pending.unwrap();
    anchor.presented(7);
    assert_eq!(anchor.last_refresh(7, aim7 + 1, aim7 + 1, false), Some(aim7));

    // Picture 8 aims +2 from aim7, not +3.
    let sync8 = aim7 + 1;
    let _ = anchor.hold(u64::from(sync8) * P + 1_000, u64::from(sync8) * P, sync8, Some(aim7), 2, P, M, G, u64::MAX, 0);
    assert_eq!(anchor.pending, Some(aim7 + 2));

    // Rate change resets compose_offset and prev_late cleanly.
    assert!(anchor.restart_on_rate_change(2, 3));
    assert_eq!(anchor.compose_offset, 0);
    assert!(!anchor.prev_late);
    assert_eq!(anchor.recent_len, 0);
}

#[test]
fn windowed_dwm_lagged_stats_never_deadlock_across_steady_or_gap_frames() {
    // 60 fps held for 2 refreshes on 120 Hz (8_333 us period, 5_000 us margin, 400 us guard)
    // under Windowed DWM where stats.PresentCount always lags 1-2 pictures behind self.picture
    // because P_{k-1} completes during P_k's hold sleep, and DWM displays at aimed + 1.
    const P: u64 = 8_333;
    const M: u64 = 5_000;
    const G: u64 = 400;

    // 1. Steady lagged startup: compose_offset locks at 1 (late == 0) within 2 observed frames
    //    even though present_count < self.picture on every call.
    let mut anchor = HeldAnchor::default();
    anchor.presented(105);
    let mut aims = Vec::new();
    let mut sync = 13_461_933u32;

    // Picture 106: stats still name 105 (unaimed).
    let last = anchor.last_refresh(105, 13_461_933, sync, false);
    assert_eq!(last, Some(13_461_933));
    let _ = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
    let aim_106 = anchor.pending.unwrap();
    assert_eq!(aim_106, 13_461_935);
    aims.push(aim_106);
    anchor.presented(106);

    // Picture 107: queued before aim_106 (sync = 13_461_934), stats still name 105 (lagging by 2).
    sync = 13_461_934;
    let last = anchor.last_refresh(105, 13_461_933, sync, false);
    assert_eq!(last, Some(aim_106));
    let _ = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
    let aim_107 = anchor.pending.unwrap();
    assert_eq!(aim_107, 13_461_937);
    aims.push(aim_107);
    anchor.presented(107);

    // Picture 108: stats now report 106 at aim_106 + 1 (1st +1 observation, 106 < self.picture 107).
    sync = aim_106 + 1;
    let last = anchor.last_refresh(106, aim_106 + 1, sync, false);
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, true, 1));
    let _ = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
    let aim_108 = anchor.pending.unwrap();
    aims.push(aim_108);
    anchor.presented(108);

    // Picture 109: runs after 108 presented at (aim_108 - 1) + G; stats still lag at 107
    // (aim_107 + 1, 2nd +1 observation while 107 < self.picture 108).
    // compose_offset must lock at 1 and late reset to 0 immediately.
    sync = aim_108 - 1;
    let last = anchor.last_refresh(107, aim_107 + 1, sync, false);
    assert_eq!((anchor.compose_offset, anchor.late), (1, 0));
    let wait_109 = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
    assert!(wait_109 <= 2 * P + G, "wait stayed within healthy held=2 window: {wait_109}");
    let aim_109 = anchor.pending.unwrap();
    aims.push(aim_109);
    anchor.presented(109);

    // Pictures 110..=121: steady lagged stats, double last_refresh calls (timing + held_wait_us),
    // wait <= 2 * P + G (~16 ms max, never ~24 ms) and aims advance strictly by +2.
    let mut steady_aims = vec![aim_109];
    for idx in 110..=121u32 {
        let prev_aim = *steady_aims.last().unwrap();
        let reported_pc = idx - 2;
        let reported_aim = aims[aims.len() - 2];
        let sync = reported_aim + 1;
        let last_timing = anchor.last_refresh(reported_pc, reported_aim + 1, sync, false);
        let last_hold = anchor.last_refresh(reported_pc, reported_aim + 1, sync, false);
        assert_eq!(last_timing, last_hold);
        assert_eq!(last_hold, Some(prev_aim));
        let wait = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last_hold, 2, P, M, G, u64::MAX, 0);
        assert!(wait <= 2 * P + G, "frame {idx} wait {wait} must stay within healthy held=2 window");
        let aim = anchor.pending.unwrap();
        assert_eq!(aim, prev_aim + 2, "frame {idx} must keep +2 grid");
        aims.push(aim);
        steady_aims.push(aim);
        anchor.presented(idx);
    }

    // 2. HOMEPC fn=98..110 mid-stream ~83 ms (10-refresh) gap: stats catch up to self.picture == 121
    //    at aim_121 + 1, followed by lagged stats on 122..=130. Must remain at +2 cadence (never +3 / 24 ms).
    let aim_121 = *aims.last().unwrap();
    let gap_sync = aim_121 + 10;
    let last_121 = anchor.last_refresh(121, aim_121 + 1, gap_sync, false);
    assert_eq!(last_121, Some(aim_121));
    assert_eq!((anchor.compose_offset, anchor.late), (1, 0));
    let _ = anchor.hold(u64::from(gap_sync) * P + 1_000, u64::from(gap_sync) * P, gap_sync, last_121, 2, P, M, G, u64::MAX, 0);
    let aim_122 = anchor.pending.unwrap();
    assert_eq!(aim_122, gap_sync + 1);
    anchor.presented(122);

    let mut post_gap_aims = vec![aim_122];
    // Next frame 123 sees stale 121 at aim_121 + 1 while self.picture == 122 (arriving before aim_122).
    let sync_123 = aim_122 - 1;
    let last_123 = anchor.last_refresh(121, aim_121 + 1, sync_123, false);
    assert_eq!(last_123, Some(aim_122));
    let wait_123 = anchor.hold(u64::from(sync_123) * P + 1_000, u64::from(sync_123) * P, sync_123, last_123, 2, P, M, G, u64::MAX, 0);
    assert!(wait_123 <= 2 * P + G, "post-gap frame 123 wait {wait_123}");
    let aim_123 = anchor.pending.unwrap();
    assert_eq!(aim_123, aim_122 + 2);
    post_gap_aims.push(aim_123);
    anchor.presented(123);

    for idx in 124..=130u32 {
        let prev_aim = *post_gap_aims.last().unwrap();
        let reported_pc = idx - 2;
        let reported_aim = post_gap_aims[post_gap_aims.len() - 2];
        let sync = reported_aim + 1;
        let last = anchor.last_refresh(reported_pc, reported_aim + 1, sync, false);
        assert_eq!(last, Some(prev_aim));
        let wait = anchor.hold(u64::from(sync) * P + 1_000, u64::from(sync) * P, sync, last, 2, P, M, G, u64::MAX, 0);
        assert!(wait <= 2 * P + G, "post-gap frame {idx} wait {wait} must not deadlock to ~24 ms");
        let aim = anchor.pending.unwrap();
        assert_eq!(aim, prev_aim + 2);
        post_gap_aims.push(aim);
        anchor.presented(idx);
    }

    // 3. Even if a gap catches up to self.picture == 121 BEFORE compose_offset locked (1st +1
    //    observed at the gap), the very next lagged observation (122 < 123) breaks out of late=1
    //    instead of deadlocking into +3 / 24 ms holds.
    let mut uncalibrated = HeldAnchor { pending: Some(13_461_968), ..Default::default() };
    uncalibrated.presented(121);
    let last = uncalibrated.last_refresh(121, 13_461_969, 13_461_977, false);
    assert_eq!(last, Some(13_461_969));
    assert_eq!((uncalibrated.compose_offset, uncalibrated.prev_late, uncalibrated.late), (0, true, 1));
    let _ = uncalibrated.hold(13_461_977 * P + 3_000, 13_461_977 * P, 13_461_977, last, 2, P, M, G, u64::MAX, 0);
    let aim_122 = uncalibrated.pending.unwrap();
    assert_eq!(aim_122, 13_461_978);
    uncalibrated.presented(122);

    // 123 starts with stats still at 121; late == 1 shifts aim by +1 once.
    let last = uncalibrated.last_refresh(121, 13_461_969, 13_461_978, false);
    assert_eq!(last, Some(13_461_979));
    let _ = uncalibrated.hold(13_461_978 * P + 3_000, 13_461_978 * P, 13_461_978, last, 2, P, M, G, u64::MAX, 0);
    let aim_123 = uncalibrated.pending.unwrap();
    assert_eq!(aim_123, 13_461_981);
    uncalibrated.presented(123);

    // 124 starts right after 123 presented (sync = aim_123 - 1 = 13_461_980) with stats lagging
    // at 122 (< self.picture 123), shown at aim_122 + 1:
    // compose_offset engages at 1 and late resets to 0 immediately.
    let sync_124 = aim_123 - 1;
    let last = uncalibrated.last_refresh(122, aim_122 + 1, sync_124, false);
    assert_eq!((uncalibrated.compose_offset, uncalibrated.late), (1, 0));
    assert_eq!(last, Some(aim_123));
    let wait_124 = uncalibrated.hold(u64::from(sync_124) * P + 1_000, u64::from(sync_124) * P, sync_124, last, 2, P, M, G, u64::MAX, 0);
    assert!(wait_124 <= 2 * P + G, "wait {wait_124} must recover within healthy held=2 window");
    assert_eq!(uncalibrated.pending, Some(aim_123 + 2), "must resume +2 grid, not +3");
}

#[test]
fn lagged_last_refresh_is_idempotent_across_double_calls() {
    let mut anchor = HeldAnchor { pending: Some(100), ..Default::default() };
    anchor.presented(1);
    anchor.pending = Some(102);
    anchor.presented(2);
    anchor.pending = Some(104);
    anchor.presented(3);

    // Calling last_refresh twice for lagged present 2 (as timing() + held_wait_us() do) while
    // self.picture == 3 must calibrate from 2 only once and not promote compose_offset prematurely.
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(105));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, true, 1));
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(105));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, true, 1));

    // Observing the next lagged picture (3 at 105) promotes compose_offset to 1 and resets late.
    anchor.pending = Some(106);
    anchor.presented(4);
    assert_eq!(anchor.last_refresh(3, 105, 105, false), Some(106));
    assert_eq!((anchor.compose_offset, anchor.late), (1, 0));
}

#[test]
fn interleaved_non_picture_redraw_does_not_corrupt_calibration_and_prunes_older_entries() {
    let mut anchor = HeldAnchor { pending: Some(100), ..Default::default() };
    anchor.presented(1);
    anchor.pending = Some(102);
    anchor.presented(2);
    anchor.pending = Some(104);
    anchor.presented(3);
    // Present 4 is an unrecorded redraw (menu/overlay), then picture 5 is presented aimed at 108.
    anchor.pending = Some(108);
    anchor.presented(5);

    // Statistics report redraw 4 at refresh 106 (aim3 + 2) while self.picture == 5:
    // must not alter calibration state and must prune older entries (1, 2, 3), leaving only 5.
    assert_eq!(anchor.last_refresh(4, 106, 106, false), Some(108));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, false, 0));
    assert_eq!(anchor.recent_len, 1);
    assert_eq!(anchor.recent[0], (5, Some(108)));

    // Picture 5 itself is later observed at 108 (on-time): calibrates cleanly.
    assert_eq!(anchor.last_refresh(5, 108, 108, false), Some(108));
    assert_eq!(anchor.recent_len, 0);
}

#[test]
fn lagged_raw_diff_zero_resets_compose_offset_and_pruning_handles_u32_wrap_and_capacity() {
    let mut anchor = HeldAnchor { pending: Some(100), ..Default::default() };
    anchor.presented(1);
    anchor.pending = Some(102);
    anchor.presented(2);
    anchor.pending = Some(104);
    anchor.presented(3);
    assert_eq!(anchor.last_refresh(1, 101, 101, false), Some(105));
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(104));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (1, true, 0));

    // Lagged picture 3 observed at its exact aim (raw_diff == 0) while self.picture == 4 resets
    // compose_offset, prev_late, and late.
    anchor.pending = Some(106);
    anchor.presented(4);
    assert_eq!(anchor.last_refresh(3, 104, 104, false), Some(106));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, false, 0));

    // Capacity bound: pushing >8 presents without last_refresh keeps the 8 newest, and duplicate
    // consecutive counts are ignored.
    let mut cap = HeldAnchor::default();
    for c in 10..=20u32 {
        cap.pending = Some(c * 2);
        cap.presented(c);
        cap.presented(c); // duplicate consecutive count ignored
    }
    assert_eq!(cap.recent_len, 8);
    assert_eq!(cap.recent[0].0, 13);
    assert_eq!(cap.recent[7].0, 20);

    // u32::MAX -> 0 -> 1 wrap-around pruning and calibration.
    let mut wrap = HeldAnchor { pending: Some(200), ..Default::default() };
    wrap.presented(u32::MAX - 1);
    wrap.pending = Some(202);
    wrap.presented(u32::MAX);
    wrap.pending = Some(204);
    wrap.presented(1);
    wrap.pending = Some(206);
    wrap.presented(2);

    assert_eq!(wrap.last_refresh(u32::MAX, 203, 203, false), Some(207));
    assert_eq!((wrap.prev_late, wrap.late, wrap.recent_len), (true, 1, 2));
    assert_eq!(wrap.recent[..2], [(1, Some(204)), (2, Some(206))]);

    // Unrecorded wrap count 0 does not corrupt calibration and keeps 1 and 2.
    assert_eq!(wrap.last_refresh(0, 204, 204, false), Some(207));
    assert_eq!((wrap.compose_offset, wrap.late, wrap.recent_len), (0, 1, 2));

    // Lagged count 1 calibrates compose_offset = 1, late = 0, leaving only 2.
    assert_eq!(wrap.last_refresh(1, 205, 205, false), Some(206));
    assert_eq!((wrap.compose_offset, wrap.late, wrap.recent_len), (1, 0, 1));
    assert_eq!(wrap.recent[0], (2, Some(206)));
}

#[test]
fn waiting_frame_with_compose_offset_keeps_aim_grid_coordinates_at_sync_eq_aimed() {
    // Regression for nightjar#275: under windowed DWM (compose_offset == 1) at 60 fps / 120 Hz,
    // picture P_k is aimed at 107 (displayed at 108). When P_{k+1} arrives right after refresh 107
    // (`sync_refresh == self.aimed == 107`) while stats still report P_{k-1}, P_k is still waiting
    // for display refresh 108 and has NOT missed. `last_refresh` must return 107 (aim-grid space)
    // so `ahead = 107 + 2 - 107 = 2` (~8.3 ms wait), NOT 108 (`ahead = 3`, +8.33 ms stall).
    const P: u64 = 8_333;
    const M: u64 = 5_000;
    const G: u64 = 400;

    let mut anchor = HeldAnchor { pending: Some(103), ..Default::default() };
    anchor.presented(1);
    anchor.pending = Some(105);
    anchor.presented(2);
    anchor.pending = Some(107);
    anchor.presented(3);

    // Lock compose_offset = 1 via two consecutive +1 observations (1 at 104, 2 at 106).
    assert_eq!(anchor.last_refresh(1, 104, 104, false), Some(108));
    assert_eq!(anchor.last_refresh(2, 106, 106, false), Some(107));
    assert_eq!((anchor.compose_offset, anchor.late), (1, 0));

    // Now sync_refresh advances to 107 (== self.aimed) while stats still name present 2 at 106.
    let last = anchor.last_refresh(2, 106, 107, false);
    assert_eq!(last, Some(107), "P3 is due at display refresh 108 > sync_refresh 107");
    let wait = anchor.hold(107 * P + 1_000, 107 * P, 107, last, 2, P, M, G, u64::MAX, 0);
    assert_eq!(wait, P + G - 1_000, "ahead must stay 2 (~7.7 ms), never jump to 3 (+8.33 ms stall)");
    assert_eq!(anchor.pending, Some(109), "next picture aims at 109 (displayed at 110 = 108 + 2)");

    // If P3 genuinely misses display refresh 108 (`sync_refresh == 108`, `!stale`), its earliest
    // display refresh is 109, which in aim-grid space is 109 - compose_offset = 108 (and 107 if stale).
    assert_eq!(anchor.last_refresh(2, 106, 108, false), Some(108));
    assert_eq!(anchor.last_refresh(2, 106, 108, true), Some(107));
    assert_eq!(anchor.last_refresh(2, 106, 109, false), Some(109));
    assert_eq!(anchor.last_refresh(2, 106, 109, true), Some(108));
}

#[test]
fn slightly_late_margin_shifted_frame_and_unaimed_entry_do_not_wipe_compose_offset() {
    // Regression for nightjar#275: once compose_offset == 1 is locked under windowed DWM, neither
    // (a) a slightly late frame whose conservative `margin` pushed `first > ahead` and therefore
    // observed `present_refresh == aimed` (`raw_diff == 0`), nor (b) an unaimed `recent` entry
    // (`None`) may wipe `compose_offset` back to 0.
    const P: u64 = 8_333;
    const M: u64 = 5_000;
    const G: u64 = 400;

    let mut anchor = HeldAnchor { pending: Some(100), ..Default::default() };
    anchor.presented(1);
    anchor.pending = Some(102);
    anchor.presented(2);
    anchor.pending = Some(104);
    anchor.presented(3);
    assert_eq!(anchor.last_refresh(1, 101, 101, false), Some(105));
    assert_eq!(anchor.last_refresh(2, 103, 103, false), Some(104));
    assert_eq!((anchor.compose_offset, anchor.late), (1, 0));

    // (a) Picture 4 arrives at sync 105 + 3_500 us (past P - M = 3_333 us): `ahead = 104 + 2 - 105 = 1`,
    // `first = 2 > ahead`, so `pending` is margin-shifted to 107 and goes out immediately.
    let wait4 = anchor.hold(105 * P + 3_500, 105 * P, 105, Some(104), 2, P, M, G, u64::MAX, 0);
    assert_eq!(wait4, 0);
    assert_eq!(anchor.pending, Some(107));
    assert!(anchor.pending_late);
    anchor.presented(4);

    // DWM displays picture 4 at refresh 107 (`raw_diff == 0` only because `margin` shifted aimed +1).
    // `compose_offset` must remain 1, and `last_refresh` returns `107 - 1 = 106` in aim-grid space.
    assert_eq!(anchor.last_refresh(4, 107, 107, false), Some(106));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (1, true, 0));

    // (b) An unaimed picture (present 5, e.g. after a transient unheld call) observed later must
    // also preserve `compose_offset == 1`.
    assert_eq!(anchor.hold(108 * P + 500, 108 * P, 108, None, 2, P, M, G, u64::MAX, 0), 0);
    assert_eq!(anchor.pending, None);
    anchor.presented(5);
    assert_eq!(anchor.last_refresh(5, 109, 109, false), Some(108));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (1, true, 0));

    // (c) A genuine on-time held frame (`first <= ahead`) showing at its exact aim STILL clears
    // `compose_offset` back to 0 (e.g. DWM promoted the window to DirectFlip / Independent Flip).
    let wait6 = anchor.hold(109 * P + 1_000, 109 * P, 109, Some(108), 2, P, M, G, u64::MAX, 0);
    assert_eq!(wait6, 0);
    assert_eq!(anchor.pending, Some(110));
    assert!(!anchor.pending_late);
    anchor.presented(6);
    assert_eq!(anchor.last_refresh(6, 110, 110, false), Some(110));
    assert_eq!((anchor.compose_offset, anchor.prev_late, anchor.late), (0, false, 0));
}
