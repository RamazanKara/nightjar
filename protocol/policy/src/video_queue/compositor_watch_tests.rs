//! Unit tests for `CompositorWatch` (Trigger 1 dead-callback probe/lock/give-up, Trigger 2
//! two-stage pulse and keep-on recovery, upstream jitter suppression, and window resets).

use super::*;

const FRAME_60_NS: u64 = 16_666_667;
const FRAME_120_NS: u64 = 8_333_333;
const SEC_NS: u64 = 1_000_000_000;

/// The refresh interval of a 60 Hz mode.
const HZ_60: u64 = SEC_NS / 60;

fn feed_second(
    watch: &mut CompositorWatch,
    start_ns: u64,
    fps: u32,
    rel_gap_fn: impl Fn(u32) -> u64,
    ren_gap_fn: impl Fn(u32) -> Option<u64>,
) {
    let mut rel_t = start_ns;
    let mut ren_t = start_ns;
    for i in 0..fps {
        rel_t += rel_gap_fn(i);
        watch.on_released(rel_t, true);
        if let Some(rg) = ren_gap_fn(i) {
            ren_t += rg;
            watch.on_rendered(rel_t, ren_t, rel_t);
        }
    }
}

#[test]
fn untimed_callbacks_prove_liveness_without_fabricating_frame_intervals() {
    let mut watch = CompositorWatch::new();
    let mut now = 10 * SEC_NS;
    for _ in 0..15 {
        for i in 1..=120 {
            let release = now + i * FRAME_120_NS;
            watch.on_released(release, true);
            watch.on_untimed_callback(release);
        }
        assert!(watch.bucket.rendered >= 120);
        assert!(watch.bucket.render_gaps_ns.is_empty());
        now += SEC_NS;
        assert_eq!(watch.poll(now, false, false), CompositorAction::None);
    }
    assert!(watch.take_event().is_none());
}

#[test]
fn healthy_60_and_120_fps_stay_dormant() {
    for fps in [60u32, 120u32] {
        let gap = if fps == 60 { FRAME_60_NS } else { FRAME_120_NS };
        let mut w = CompositorWatch::new();
        let mut now = 10 * SEC_NS;
        for _ in 0..20 {
            feed_second(&mut w, now, fps, |_| gap, |_| Some(gap));
            now += SEC_NS;
            assert_eq!(w.poll(now, false, false), CompositorAction::None);
        }
        assert!(!w.is_locked_on());
        assert!(w.take_event().is_none());
    }
}

#[test]
fn trigger1_dead_callbacks_probe_and_lock_when_recovered() {
    let mut w = CompositorWatch::new();
    let mut now = 100 * SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);

    // First 2 poll ticks after start (< 3 s warmup) stay dormant even with zero callbacks.
    for _ in 0..2 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }

    // Next 3 s with dead callbacks trigger KeepOn probe.
    for i in 0..3 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        let expected = if i == 2 {
            CompositorAction::KeepOn
        } else {
            CompositorAction::None
        };
        assert_eq!(w.poll(now, false, false), expected);
    }
    assert!(w.take_event().is_some());

    // Second later, keepalive restores callbacks (>90%) -> LockedOn!
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    assert!(w.is_locked_on());
    assert!(w.is_callback_recovery_locked());
    assert!(w.take_event().is_some());
}

#[test]
fn remembered_probe_requires_fresh_callback_evidence() {
    let mut w = CompositorWatch::new();
    let now = 10 * SEC_NS;
    feed_second(
        &mut w,
        now - SEC_NS,
        60,
        |_| FRAME_60_NS,
        |_| Some(FRAME_60_NS),
    );
    assert!(w.start_remembered_probe(now));
    assert!(!w.start_remembered_probe(now));
    assert!(!w.is_locked_on());

    // A late release notification from before attachment cannot count as the 15th release.
    w.on_released(now - 1, true);
    feed_second(&mut w, now, 14, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    assert_eq!(w.poll(now + SEC_NS, false, false), CompositorAction::None);
    assert!(!w.is_callback_recovery_locked());
    feed_second(
        &mut w,
        now + SEC_NS,
        60,
        |_| FRAME_60_NS,
        |i| (i % 2 == 0).then_some(FRAME_60_NS),
    );
    assert_eq!(
        w.poll(now + 2 * SEC_NS, false, false),
        CompositorAction::None
    );
    assert!(w.is_callback_recovery_locked());
    assert!(!w.start_remembered_probe(now + 2 * SEC_NS));
    w.reset_window();
    assert!(w.is_callback_recovery_locked());
}

#[test]
fn remembered_probe_ignores_batched_callbacks_for_earlier_frames() {
    let start = 10 * SEC_NS;
    let old = start - SEC_NS;
    // A frame handed off before the probe can even reach the display after it starts.
    for (handoff, render) in [(old, old), (old, start), (0, old)] {
        let mut w = CompositorWatch::new();
        assert!(w.start_remembered_probe(start));
        feed_second(&mut w, start, 15, |_| FRAME_60_NS, |_| None);
        for i in 0..8 {
            let gap = i * FRAME_60_NS;
            let handoff_ns = if handoff == 0 { 0 } else { handoff + gap };
            w.on_rendered(handoff_ns, render + gap, start + SEC_NS);
        }
        assert_eq!(w.poll(start + SEC_NS, false, false), CompositorAction::None);
        assert!(!w.is_locked_on(), "handoff={handoff}, render={render}");
        assert_eq!(
            w.poll(start + TRIGGER1_PROBE_NS, false, false),
            CompositorAction::Stop
        );
    }
}

#[test]
fn remembered_probe_accepts_fresh_renders_without_handoff_timestamps() {
    let start = 10 * SEC_NS;
    let mut w = CompositorWatch::new();
    assert!(w.start_remembered_probe(start));
    for i in 0..15 {
        let timestamp = start + i * FRAME_60_NS;
        w.on_released(timestamp, true);
        w.on_rendered(0, timestamp, timestamp);
    }
    assert_eq!(w.poll(start + SEC_NS, false, false), CompositorAction::None);
    assert!(w.is_callback_recovery_locked());
}

#[test]
fn remembered_probe_expires_without_samples_and_leaves_normal_detection_armed() {
    let mut w = CompositorWatch::new();
    let deadline = SEC_NS + TRIGGER1_PROBE_NS;
    assert!(w.start_remembered_probe(SEC_NS));
    assert_eq!(w.poll(deadline - 1, false, false), CompositorAction::None);
    assert!(!w.start_remembered_probe(deadline - 1));
    assert_eq!(w.poll(deadline, false, false), CompositorAction::Stop);
    assert!(!w.is_locked_on());
    assert!(!w.start_remembered_probe(deadline));
    assert_eq!(w.trigger1_failures, 0);

    let mut now = deadline;
    for i in 1..=TRIGGER1_DEAD_STREAK_SECS {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        let expected = if i == TRIGGER1_DEAD_STREAK_SECS {
            CompositorAction::KeepOn
        } else {
            CompositorAction::None
        };
        assert_eq!(w.poll(now, false, false), expected);
    }
}

#[test]
fn remembered_probe_stops_once_on_suppression_or_reset() {
    for (overlay, manual) in [(true, false), (false, true), (false, false)] {
        let mut w = CompositorWatch::new();
        assert!(w.start_remembered_probe(SEC_NS));
        feed_second(&mut w, SEC_NS, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        if !overlay && !manual {
            w.reset_window();
        }
        assert_eq!(w.poll(2 * SEC_NS, overlay, manual), CompositorAction::Stop);
        assert!(!w.is_callback_recovery_locked());
        assert!(!w.remembered_probe_failed(), "cut short, not failed");
        assert!(!w.start_remembered_probe(2 * SEC_NS));
        assert_eq!(w.poll(3 * SEC_NS, false, false), CompositorAction::None);
    }
}

#[test]
fn above_refresh_real_callbacks_with_skips_do_not_start_a_repair() {
    // One second of Android tablet callback arrivals (120 fps, Ultra, frames 601–720).
    // Replay every other callback to model 60 Hz, with one missing and one late.
    const ARRIVALS_US: [u64; 60] = [
        0, 19183, 33899, 56196, 70805, 87777, 104511, 121798, 142422, 153190, 172968, 189133,
        204153, 221069, 238930, 255605, 271213, 288962, 302700, 321193, 340698, 353251, 372738,
        387936, 408726, 422520, 440329, 454515, 496112, 503242, 512589, 528784, 548480, 563021,
        579929, 603648, 622226, 628752, 645732, 663433, 681314, 697574, 714005, 730238, 744747,
        762671, 780867, 797755, 813969, 829499, 847833, 864187, 880231, 897186, 910413, 927389,
        948520, 961289, 982586, 997840,
    ];
    let mut watch = CompositorWatch::new();
    watch.poll_for_refresh(SEC_NS, false, false, Some(HZ_60));
    for second in 1..=30 {
        let start = second * SEC_NS;
        for i in 0..120 {
            watch.on_released(start + i * FRAME_120_NS, true);
        }
        for (i, us) in ARRIVALS_US.iter().enumerate() {
            if i != 20 {
                let t = start + us * 1000 + if i == 30 { 12_000_000 } else { 0 };
                watch.on_rendered(t, t, t);
            }
        }
        assert_eq!(
            watch.poll_for_refresh(start + SEC_NS, false, false, Some(HZ_60)),
            CompositorAction::None
        );
    }
    assert!(watch.take_event().is_none());
}

#[test]
fn above_refresh_only_missing_reports_trigger_two_bounded_attempts() {
    const FRAME: u64 = SEC_NS / 90;
    let mut watch = CompositorWatch::new();
    let mut now = SEC_NS;
    watch.poll_for_refresh(now, false, false, Some(HZ_60));
    let mut actions = Vec::new();
    for second in 1..=60 {
        // Even extreme judder or one report a second is different from silence.
        feed_second(
            &mut watch,
            now,
            90,
            |_| FRAME,
            |i| {
                (second <= 6 || (second <= 12 && i == 0)).then_some(if i % 2 == 0 {
                    100_000
                } else {
                    2 * FRAME
                })
            },
        );
        now += SEC_NS;
        let action = watch.poll_for_refresh(now, false, false, Some(HZ_60));
        if action != CompositorAction::None {
            actions.push((second, action));
        }
    }
    use CompositorAction::{KeepOn, Stop};
    assert_eq!(
        actions,
        [(15, KeepOn), (20, Stop), (23, KeepOn), (28, Stop)]
    );
    assert!(!watch.is_locked_on());

    // Back in range the same uneven callbacks can still trigger the ordinary pulse.
    for i in 1..=4 {
        feed_second(
            &mut watch,
            now,
            90,
            |_| FRAME,
            |n| Some(if n % 2 == 0 { 100_000 } else { 2 * FRAME }),
        );
        now += SEC_NS;
        assert_eq!(
            watch.poll(now, false, false),
            if i == 4 {
                CompositorAction::Pulse
            } else {
                CompositorAction::None
            }
        );
    }
}

/// Runs a remembered or an ordinary probe above the refresh rate to its end, polled every
/// `bucket_secs`: whether the callbacks count as recovered, and whether a remembered one failed.
fn probe_above_refresh(
    remembered: bool,
    hz: u64,
    fps: u32,
    shown: u32,
    bucket_secs: u64,
) -> (bool, bool) {
    let interval = Some(SEC_NS / hz);
    let mut w = CompositorWatch::new();
    let mut now = 10 * SEC_NS;
    if remembered {
        assert!(w.start_remembered_probe(now));
    } else {
        for _ in 0..7 {
            feed_second(&mut w, now, fps, |_| SEC_NS / u64::from(fps), |_| None);
            now += SEC_NS;
            if w.poll_for_refresh(now, false, false, interval) == CompositorAction::KeepOn {
                break;
            }
        }
        assert!(matches!(w.state, State::ProbingTrigger1 { .. }));
    }
    let mut stopped = false;
    while matches!(w.state, State::ProbingTrigger1 { .. }) {
        for i in 0..fps * bucket_secs as u32 {
            let t = now + u64::from(i) * SEC_NS / u64::from(fps);
            w.on_released(t, true);
            if i * shown / fps != (i + 1) * shown / fps {
                w.on_rendered(t, t, t);
            }
        }
        now += bucket_secs * SEC_NS;
        stopped = w.poll_for_refresh(now, false, false, interval) == CompositorAction::Stop;
    }
    let kept = w.is_callback_recovery_locked();
    assert_eq!(
        stopped, !kept,
        "{shown} of {fps} at {hz} Hz, every {bucket_secs} s"
    );
    (kept, w.remembered_probe_failed())
}

/// nightjar#379: a display that leaves out what it has no refresh for is healthy, so the layer
/// stays; one that shows a fraction of its refreshes is not, and the next attempt may follow. A
/// late poll gathers more pictures, and they must not pass for a higher rate.
#[test]
fn a_probe_above_refresh_asks_for_what_the_screen_can_show() {
    // The mode's refresh rate, streamed fps, callbacks a second, kept.
    for (hz, fps, shown, kept) in [
        (60u64, 90u32, 90u32, true),
        (60, 90, 52, true),
        (60, 120, 59, true),
        (60, 240, 60, true),
        (60, 90, 31, false),
        (60, 90, 12, false),
        (60, 240, 40, false),
        (60, 90, 0, false),
        (30, 90, 30, true),
        (30, 120, 29, true),
        (30, 120, 12, false),
        (25, 60, 25, true),
        (24, 60, 24, true),
        (24, 60, 10, false),
        (120, 240, 60, true),
    ] {
        for bucket_secs in [1, 3] {
            for remembered in [false, true] {
                assert_eq!(
                    probe_above_refresh(remembered, hz, fps, shown, bucket_secs),
                    (kept, remembered && !kept),
                    "{shown} of {fps} at {hz} Hz, every {bucket_secs} s, remembered: {remembered}"
                );
            }
        }
    }
}

/// A PC that shows a still picture sends too little to judge the display by.
#[test]
fn a_quiet_start_is_no_failure_of_the_remembered_probe() {
    for shown in [0, 10] {
        assert_eq!(probe_above_refresh(true, 60, 10, shown, 1), (false, false));
    }
}

#[test]
fn trigger1_gives_up_if_hal_never_delivers_callbacks() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..2 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    // Two Trigger 1 attempts (initial SurfaceControl + one escalated VIEW_ALPHA retry) each expire -> Stop.
    for attempt in 0..2 {
        for i in 0..3 {
            feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
            now += SEC_NS;
            let act = w.poll(now, false, false);
            if i == 2 {
                assert_eq!(
                    act,
                    CompositorAction::KeepOn,
                    "attempt {attempt} should start KeepOn"
                );
            } else {
                assert_eq!(act, CompositorAction::None);
            }
        }
        let mut stopped = false;
        for _ in 0..5 {
            feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
            now += SEC_NS;
            if w.poll(now, false, false) == CompositorAction::Stop {
                stopped = true;
            }
        }
        assert!(stopped, "attempt {attempt} should emit Stop after 5 s");
        assert!(!w.is_locked_on());
    }
    // After the second failure, Trigger 1 gives up for the rest of the stream.
    for _ in 0..10 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
}

#[test]
fn trigger1_retries_once_for_escalated_keepalive_and_locks_on_recovery() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..2 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    // Attempt 1 enters KeepOn and times out with Stop.
    for i in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        let expected = if i == 2 {
            CompositorAction::KeepOn
        } else {
            CompositorAction::None
        };
        assert_eq!(w.poll(now, false, false), expected);
    }
    let mut stopped = false;
    for _ in 0..5 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::Stop {
            stopped = true;
        }
    }
    assert!(stopped);
    assert!(!w.is_locked_on());

    // Dead callbacks persist -> Trigger 1 re-enters once for the escalated keepalive path.
    for i in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        let expected = if i == 2 {
            CompositorAction::KeepOn
        } else {
            CompositorAction::None
        };
        assert_eq!(w.poll(now, false, false), expected);
    }
    // Escalated keepalive restores render callbacks -> LockedOn.
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    assert!(w.is_locked_on());
}

#[test]
fn trigger2_stage1_pulse_clears_and_resets_cooldown() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }
    // 4 s of clean upstream + bunched post-handoff render gaps (0ms / 33ms) -> Pulse
    for i in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        let expected = if i == 3 {
            CompositorAction::Pulse
        } else {
            CompositorAction::None
        };
        assert_eq!(w.poll(now, false, false), expected);
    }
    // Settle 2 s + 3 s smooth -> returns to Watching without KeepOn lock
    for _ in 0..6 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    assert!(!w.is_locked_on());
}

#[test]
fn trigger2_persistent_judder_escalates_to_stage2_and_locks() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }
    // Judder -> Stage 1 Pulse
    for i in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        let act = w.poll(now, false, false);
        if i == 3 {
            assert_eq!(act, CompositorAction::Pulse);
        }
    }
    // 2 s settle + 3 s still juddering -> KeepOn
    let mut escalated = false;
    for _ in 0..6 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::KeepOn {
            escalated = true;
        }
    }
    assert!(escalated);

    // Keepalive stabilizes render gaps for 3 s -> LockedOn
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    assert!(w.is_locked_on());
    assert!(!w.is_callback_recovery_locked());
}

#[test]
fn trigger2_repeated_relapses_skip_stage1_pulse() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }

    // Two pulses within 15 min that briefly recover
    for _ in 0..2 {
        for i in 0..4 {
            feed_second(
                &mut w,
                now,
                60,
                |_| FRAME_60_NS,
                |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
            );
            now += SEC_NS;
            let act = w.poll(now, false, false);
            if i == 3 {
                assert_eq!(act, CompositorAction::Pulse);
            }
        }
        for _ in 0..6 {
            feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
            now += SEC_NS;
            w.poll(now, false, false);
        }
        now += 31 * SEC_NS;
        w.poll(now, false, false);
    }

    // Third relapse within 15 min goes directly to KeepOn!
    let mut direct_keep_on = false;
    for _ in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::KeepOn {
            direct_keep_on = true;
        }
    }
    assert!(direct_keep_on);
}

#[test]
fn upstream_jitter_and_overlay_suppress_triggers() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }

    // Unsteady upstream (50% 8ms/25ms release gaps AND matching render gaps) never triggers Trigger 2.
    for _ in 0..10 {
        feed_second(
            &mut w,
            now,
            60,
            |f| if f % 2 == 0 { FRAME_120_NS } else { 25_000_000 },
            |f| Some(if f % 2 == 0 { FRAME_120_NS } else { 25_000_000 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }

    // Dead callbacks while overlay visible stay ignored.
    for _ in 0..6 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        assert_eq!(w.poll(now, true, false), CompositorAction::None);
    }
}

/// A TV that has the layer from the start (nightjar#379): the watch says what it saw, once, goes on
/// looking after a decoder restart, and never asks for the layer to go or to come.
#[test]
fn a_layer_from_the_start_is_reported_and_never_changed() {
    for above_refresh in [None, Some(HZ_60)] {
        for alive in [true, false] {
            let mut w = CompositorWatch::new();
            w.keep_from_start();
            let mut now = 10 * SEC_NS;
            let mut events = Vec::new();
            for second in 0..20 {
                if second == 10 {
                    w.reset_window();
                }
                feed_second(
                    &mut w,
                    now,
                    60,
                    |_| FRAME_60_NS,
                    |_| alive.then_some(FRAME_60_NS),
                );
                now += SEC_NS;
                assert_eq!(
                    w.poll_for_refresh(now, false, false, above_refresh),
                    CompositorAction::None
                );
                events.extend(std::iter::from_fn(|| w.take_event()));
            }
            assert!(w.is_locked_on());
            assert!(!w.is_callback_recovery_locked());
            let first = if alive { "60/60" } else { "0/60" };
            assert!(
                events[0].contains(&format!("on from the start (rendered={first}")),
                "{events:?}"
            );
            assert_eq!(events.len(), if alive { 1 } else { 2 }, "{events:?}");
        }
    }
}

#[test]
fn reset_window_preserves_locked_on() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    for _ in 0..3 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    w.poll(now, false, false);
    assert!(w.is_locked_on());

    w.reset_window();
    assert!(w.is_locked_on());
    assert_eq!(w.poll(now + SEC_NS, true, false), CompositorAction::None);
    assert!(w.is_locked_on());
}

#[test]
fn stage1_watch_requires_three_dead_buckets_before_trigger1() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }
    for i in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        let act = w.poll(now, false, false);
        if i == 3 {
            assert_eq!(act, CompositorAction::Pulse);
        }
    }
    // Settle 2 s
    for _ in 0..2 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    // Single dead-callback batching stall bucket during Stage1Watching must NOT trigger ProbingTrigger1.
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    assert!(!w.is_locked_on());
}

#[test]
fn bogus_render_timestamp_does_not_poison_watch() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }
    // Inject sentinel INT64_MAX and wild far-future timestamp
    w.on_rendered(now, i64::MAX as u64, now);
    w.on_rendered(now, now + 60 * SEC_NS, now);

    // Trigger 2 still detects clean judder afterward without prev_render_ns getting wedged.
    let mut pulsed = false;
    for _ in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::Pulse {
            pulsed = true;
        }
    }
    assert!(pulsed);
}

#[test]
fn reset_window_during_probe_emits_stop_on_next_poll() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    for i in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| None);
        now += SEC_NS;
        let act = w.poll(now, false, false);
        assert_eq!(
            act,
            if i == 2 {
                CompositorAction::KeepOn
            } else {
                CompositorAction::None
            }
        );
    }
    w.reset_window();
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::Stop);
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
}

#[test]
fn sentinel_render_timestamps_do_not_count_as_delivered_callbacks() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    for i in 0..3 {
        for f in 0..60 {
            let ts = now + f * FRAME_60_NS;
            w.on_released(ts, true);
            w.on_rendered(ts, i64::MAX as u64, ts);
        }
        now += SEC_NS;
        assert_eq!(
            w.poll(now, false, false),
            if i == 2 {
                CompositorAction::KeepOn
            } else {
                CompositorAction::None
            }
        );
    }
    for f in 0..60 {
        let ts = now + f * FRAME_60_NS;
        w.on_released(ts, true);
        w.on_rendered(ts, i64::MAX as u64, ts);
    }
    assert_eq!(w.poll(now + SEC_NS, false, false), CompositorAction::None);
    assert!(!w.is_locked_on());
}

#[test]
fn trigger2_retries_immediately_without_pulse_for_escalated_keepalive_and_locks() {
    let mut w = CompositorWatch::new();
    let mut now = SEC_NS;
    w.poll(now, false, false);
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        w.poll(now, false, false);
    }

    // 4 s of judder -> Stage 1 Pulse
    for i in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        let act = w.poll(now, false, false);
        assert_eq!(
            act,
            if i == 3 {
                CompositorAction::Pulse
            } else {
                CompositorAction::None
            }
        );
    }

    // 2 s settle + 3 s continued judder -> Stage 2 Attempt 1 (KeepOn)
    let mut attempt1_started = false;
    for _ in 0..6 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::KeepOn {
            attempt1_started = true;
            break;
        }
    }
    assert!(attempt1_started);

    // Attempt 1 (SurfaceControl) fails to clear judder within 8 s -> Stop
    let mut stopped = false;
    for _ in 0..8 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        if w.poll(now, false, false) == CompositorAction::Stop {
            stopped = true;
            break;
        }
    }
    assert!(stopped, "Attempt 1 must emit Stop after 8 s");
    assert!(!w.is_locked_on());

    // Continued judder retries immediately (no 5 min cooldown, no redundant Pulse) -> KeepOn (Attempt 2)
    for i in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        let act = w.poll(now, false, false);
        assert_ne!(
            act,
            CompositorAction::Pulse,
            "Attempt 2 must skip redundant Stage 1 Pulse"
        );
        assert_eq!(
            act,
            if i == 3 {
                CompositorAction::KeepOn
            } else {
                CompositorAction::None
            }
        );
    }

    // Escalated opaque View keepalive clears judder for 3 s -> LockedOn
    for _ in 0..3 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    assert!(w.is_locked_on());
}

#[test]
fn locked_callback_recovery_keeps_measuring_and_logs_persistent_post_lock_judder() {
    let mut w = CompositorWatch::new();
    let mut now = 100 * SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);

    // Warmup (2 s) + 3 dead-callback seconds -> KeepOn probe
    for _ in 0..5 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    while w.take_event().is_some() {}

    // Callbacks recover -> LockedOn { trigger: 1 }
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    assert!(w.is_callback_recovery_locked());
    assert!(w.take_event().is_some());

    // Healthy post-lock buckets emit no diagnostic events.
    for _ in 0..5 {
        feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    assert!(w.take_event().is_none());

    // 4 consecutive seconds of steady upstream with 50% bad render gaps while LockedOn
    // emits one post-lock judder diagnostic event without dropping lock or flapping keepalive.
    let mut logged = None;
    for _ in 0..4 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
        if let Some(ev) = w.take_event() {
            logged = Some(ev);
        }
    }
    assert!(w.is_callback_recovery_locked());
    let msg = logged.expect("expected post-lock judder diagnostic event");
    assert!(msg.contains("post-lock judder persists"), "got {msg}");
    assert!(msg.contains("trigger=1"), "got {msg}");

    // Additional bad seconds within 60 s are throttled.
    for _ in 0..5 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
        assert!(w.take_event().is_none());
    }
}

#[test]
fn post_lock_judder_streak_resets_across_overlay_or_missing_samples() {
    let mut w = CompositorWatch::new();
    let mut now = 100 * SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);
    for _ in 0..5 {
        feed_second(&mut w, now, 30, |_| 33_333_333, |_| None);
        now += SEC_NS;
        w.poll(now, false, false);
    }
    feed_second(&mut w, now, 60, |_| FRAME_60_NS, |_| Some(FRAME_60_NS));
    now += SEC_NS;
    w.poll(now, false, false);
    assert!(w.is_callback_recovery_locked());
    while w.take_event().is_some() {}

    // 2 bad seconds, then an overlay-visible second -> streak resets.
    for _ in 0..2 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    now += SEC_NS;
    assert_eq!(w.poll(now, true, false), CompositorAction::None);

    // 2 more bad seconds, then a sparse/missing-stats second -> streak resets again.
    for _ in 0..2 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    now += SEC_NS;
    assert_eq!(w.poll(now, false, false), CompositorAction::None);

    // 2 more bad seconds must still not emit the 4-consecutive-second persistent-judder warning.
    for _ in 0..2 {
        feed_second(
            &mut w,
            now,
            60,
            |_| FRAME_60_NS,
            |f| Some(if f % 2 == 0 { 100_000 } else { FRAME_60_NS * 2 }),
        );
        now += SEC_NS;
        assert_eq!(w.poll(now, false, false), CompositorAction::None);
    }
    assert!(w.take_event().is_none());
}
