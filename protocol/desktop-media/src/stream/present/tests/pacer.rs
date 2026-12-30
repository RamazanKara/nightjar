//! `Pacer` queue, host-time scheduling, refresh grid, FPS cap, and steered-hold tests.

use super::super::*;
use super::decoded;

#[test]
fn moving_a_window_does_not_leave_a_backlog_or_a_late_slot() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 8_333).with_frame_pacing(FramePacing::CapFps, 120);
    pacer.accept(decoded(100));
    let mut skipped = pacer.take_due(100).0;
    assert!(skipped.is_some());
    for at in 101..=105 {
        pacer.accept(decoded(at));
    }
    assert_eq!(pacer.resume_after_move(&mut skipped), 5);
    assert!(skipped.is_none());
    let latest = pacer.take_due(105).0.unwrap();
    assert_eq!(latest.decoded.ready_us, 105);
    assert_eq!(latest.hold_us, 0);
    assert_eq!(pacer.next_due(), None);
    pacer.accept(decoded(106));
    assert_eq!(pacer.next_due(), Some(106));
    let mut kept = pacer.take_due(106).0;
    assert_eq!(pacer.resume_after_move(&mut kept), 0);
    assert_eq!(pacer.next_due(), Some(106));
}

#[test]
fn bursts_release_discarded_surfaces_in_order_after_unlocking_the_decoder_queue() {
    for (mode, pacing, kms, due) in [
        (PacingMode::Immediate, FramePacing::Latency, false, 5),
        (PacingMode::Vsync, FramePacing::Smoothness, false, 3),
        (PacingMode::Vsync, FramePacing::Latency, true, 2),
        (PacingMode::Vsync, FramePacing::Latency, true, 3),
    ] {
        let mut pacer = Pacer::new(mode, 16_667).with_frame_pacing(pacing, 60);
        let backlog = pacer.pending.clone();
        for ready in 1..=due {
            pacer.accept(decoded(ready));
        }
        pacer.accept(decoded(80_000));
        let mut released = Vec::new();
        let (shown, dropped) = pacer.take_due_releasing(50_000, kms, |old| {
            assert!(
                backlog.try_lock().is_ok(),
                "surface released under the queue lock"
            );
            released.push(old.decoded.ready_us);
            drop(old);
        });
        assert_eq!(released, (1..due).collect::<Vec<_>>());
        assert_eq!(dropped, released.len() as u32);
        assert_eq!(shown.unwrap().decoded.ready_us, due);
        assert_eq!(pacer.next_due(), Some(80_000));
        let (next, dropped) = pacer.take_due_releasing(80_000, kms, |_| panic!("retained surface"));
        assert_eq!(next.unwrap().decoded.ready_us, 80_000);
        assert_eq!(dropped, 0);
    }
}

#[test]
fn immediate_pacing_takes_the_newest_ready_picture_without_holding_it() {
    let mut pacer = Pacer::new(PacingMode::Immediate, 16_667);
    assert!(pacer.next_due().is_none());
    for ready in [10, 20, 30] {
        pacer.accept(decoded(ready));
    }
    let (picture, dropped) = pacer.take_due(25);
    let picture = picture.unwrap();
    assert_eq!(picture.decoded.ready_us, 20);
    assert_eq!(picture.present_us, 20);
    assert_eq!(picture.hold_us, 0);
    assert_eq!(dropped, 1);
    assert_eq!(pacer.next_due(), Some(30));
    let (picture, dropped) = pacer.take_due(30);
    assert_eq!(picture.unwrap().decoded.ready_us, 30);
    assert_eq!(dropped, 0);
    assert!(pacer.next_due().is_none());
}

// On a shaped line Fastest without the steady delay lost 2.0% of the pictures on a VRR monitor, with
// it 0.6%: of two that came close together the first never got a scan.
#[test]
fn variable_refresh_rate_keeps_the_steady_delay_with_both_choices() {
    for vrr_tear_free in [true, false] {
        let settings = crate::config::Settings {
            vrr: true,
            vrr_tear_free,
            ..Default::default()
        };
        let (mode, vrr) = pacing(&settings, true);
        assert!(vrr);
        let mut pacer = Pacer::new(mode, 8_333);
        let mut held = 0;
        for frame in 0..240_u64 {
            // One in ten pictures comes 7 ms late, so the steady delay learns to wait for it.
            let late = if frame % 10 == 9 { 7_000 } else { 0 };
            let mut picture = decoded(1_000_000 + frame * 16_667 + late);
            picture.rtp = (frame * 1_500) as u32;
            pacer.accept(picture);
            let due = crate::stream::pipeline::lock(&pacer.pending)
                .pop_back()
                .unwrap();
            assert_eq!(
                due.present_us as i64 - due.decoded.ready_us as i64,
                due.hold_us
            );
            held = held.max(due.hold_us);
        }
        assert!(held >= 5_000, "tear-free {vrr_tear_free}: held {held} us");
    }
}

// Real VRR's delay follows the link and stays within a ceiling above the typical frame: on Wi-Fi
// the unbounded percentile rule held every frame for the lateness tail (ADAPTIVE_SPREAD_US).
#[test]
fn host_times_bound_the_wait_for_late_frames() {
    let pacer = Pacer::new(PacingMode::HostTimes, 6_944);
    assert_eq!(
        pacer.clock.settings.max_spread_us,
        Some(rubylight_protocol::present_clock::ADAPTIVE_SPREAD_US)
    );
    assert_eq!(pacer.clock.settings.min_interval_us, 6_944);
    assert_eq!(
        pacer.clock.settings.max_hold_us,
        ClockSettings::default().max_hold_us,
        "the backlog bound is unchanged"
    );
}

#[test]
fn presents_that_take_turns_are_not_kept_apart_here_as_well() {
    let hold = |turns, interval_us: u64| {
        let mut pacer = Pacer::new(PacingMode::HostTimes, 8_333);
        pacer.set_turns(turns);
        // A display change keeps to it.
        pacer.set_min_interval_us(8_333);
        let mut held = 0;
        for n in 0..2_000u64 {
            let host_us = n * interval_us;
            let ready_us = 1_000_000 + host_us;
            let mut picture = decoded(ready_us);
            picture.rtp = (host_us * 9 / 100) as u32;
            pacer.accept(picture);
            held = pacer.next_due().unwrap() - ready_us;
            assert!(pacer.take_due(ready_us + 50_000).0.is_some());
        }
        held
    };
    // Outside the clock's half-percent recovery range, spacing adds a whole refresh.
    let spaced = hold(false, 8_200);
    assert!(spaced > 7_000, "{spaced}");
    // Inside that range the clock gives back all but its one-eighth-refresh reserve.
    let recovered = hold(false, 8_300);
    assert!((1_000..1_500).contains(&recovered), "{recovered}");
    for interval in [8_200, 8_300] {
        let turns = hold(true, interval);
        assert!(turns < 1_000, "{interval}: {turns}");
    }
}

#[test]
fn pictures_take_turns_where_they_queue() {
    use FramePacing::{Balanced, CapFps, Latency, Smoothness, Ultra};
    use PacingMode::{HostTimes, Immediate, Vsync};
    // Apple has no Balanced refresh grid and reads a saved Ultra setting as Latency.
    let apple = cfg!(target_vendor = "apple");
    // On a 120 Hz display: turns for pictures as fast as that, and for slower ones.
    for (mode, pacing, fps, fast, slow) in [
        (HostTimes, Latency, 120, true, true),
        (HostTimes, Balanced, 120, true, true),
        (Vsync, Latency, 120, true, false),
        (Vsync, Ultra, 120, true, false),
        (Immediate, Latency, 120, false, false),
        // Shown in turn, or timed to a refresh.
        (Vsync, CapFps, 120, false, false),
        (Vsync, Smoothness, 120, false, false),
        (Vsync, Balanced, 120, apple, false),
        (Vsync, Balanced, 100, true, false),
    ] {
        let pacer = Pacer::new(mode, 8_333).with_frame_pacing(pacing, fps);
        let which = format!("{mode:?} {pacing:?} {fps}");
        assert_eq!(pacer.may_take_turns(true), fast, "{which}");
        assert_eq!(pacer.may_take_turns(false), slow, "{which}, slower");
        // V-Sync can bridge a gap unless Ultra is active.
        let bridges = mode == Vsync && (pacing != Ultra || apple);
        assert_eq!(pacer.bridges_gaps(), bridges, "{which}");
    }
}

// Regression (nightjar#80): PC's frame times held pictures by the lateness a decoder behind
// the stream made, up to the longest hold.
#[test]
fn host_times_show_a_picture_at_once_while_the_decoder_is_behind() {
    let mut pacer = Pacer::new(PacingMode::HostTimes, 0);
    let mut reference = pacer.clock.clone();
    let mut ready = 0;
    let mut accept = |pacer: &mut Pacer, queued: usize| {
        ready += 10_000;
        let rtp = (ready * 9 / 100) as u32;
        let mut picture = decoded(ready);
        picture.rtp = rtp;
        pacer.set_decode_queue(queued);
        pacer.accept(picture);
        let last = crate::stream::pipeline::lock(&pacer.pending)
            .back()
            .map(|p| (p.present_us, p.hold_us));
        (rtp, ready, last.unwrap())
    };
    // Review of nightjar#80: a network burst of three frames leaves the queue non-empty for
    // two of them; they are paced as usual.
    for queued in [2, 1, 0] {
        let (rtp, ready, got) = accept(&mut pacer, queued);
        let s = reference.schedule(rtp, ready);
        assert_eq!(
            got,
            (s.present_us, s.hold_us),
            "burst frame with {queued} queued"
        );
    }
    // A decoder that cannot keep up keeps the queue non-empty: after a few frames each
    // picture is shown as soon as it is ready and its lateness is not learnt.
    for i in 1..=12 {
        let (rtp, ready, got) = accept(&mut pacer, 3);
        let s = if i < rubylight_protocol::present_clock::BEHIND_AFTER_FRAMES {
            reference.schedule(rtp, ready)
        } else {
            reference.schedule_behind(rtp, ready)
        };
        assert_eq!(got, (s.present_us, s.hold_us), "backlog frame {i}");
    }
    // Caught up: scheduled as before.
    let (rtp, ready, got) = accept(&mut pacer, 0);
    let s = reference.schedule(rtp, ready);
    assert_eq!(got, (s.present_us, s.hold_us));
}

#[test]
fn refresh_grid_computes_quarter_lead_and_half_slack() {
    let grid = refresh_grid(1_000, 8_333_333);
    assert_eq!(
        (
            grid.anchor_us,
            grid.interval_us,
            grid.lead_us,
            grid.slack_us
        ),
        (1_000, 8_333, 2_083, 4_166)
    );
}

/// Balanced at the display's own rate: a picture goes out the deadline plus the lead before the
/// refresh the clock picked for it (the clock sees it ready the deadline later), never before it is
/// ready, and every refresh gets one.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn balanced_gives_each_picture_a_refresh_by_the_pcs_clock() {
    let interval = 8_333;
    let deadline = 5_000;
    let mut pacer =
        Pacer::new(PacingMode::Vsync, interval).with_frame_pacing(FramePacing::Balanced, 120);
    assert!(pacer.host_grid());
    let mut reference = pacer.clock.clone();
    let mut refreshes = Vec::new();
    for i in 1..=240u64 {
        // Pictures from the PC every refresh, arriving with up to 3 ms of jitter.
        let host = i * interval as u64;
        let ready = 50_000 + host + (i * 7 % 4) * 1_000;
        let grid = refresh_grid(host as i64, interval * 1000);
        pacer.set_grid(grid, deadline);
        let mut picture = decoded(ready);
        picture.rtp = (host * 9 / 100) as u32;
        let rtp = picture.rtp;
        pacer.accept(picture);
        let p = crate::stream::pipeline::lock(&pacer.pending)
            .pop_back()
            .unwrap();
        let s = reference.schedule_on_grid_queued(rtp, ready + deadline as u64, grid, 0);
        if !reference.on_cadence() {
            assert_eq!(p.present_us, ready, "picture {i}: still learning");
            continue;
        }
        assert_eq!(p.present_us, s.release_us - deadline as u64, "picture {i}");
        assert!(p.present_us >= ready, "never before it is ready");
        if s.release_us > ready + deadline as u64 {
            // Held: it goes out the lead and the deadline before its refresh.
            assert_eq!(
                p.present_us + deadline as u64 + grid.lead_us as u64,
                s.vsync_us,
                "picture {i}"
            );
        }
        if i > 128 {
            refreshes.push(s.vsync_us);
        }
    }
    refreshes.dedup();
    assert_eq!(
        refreshes.len(),
        112,
        "one picture a refresh once the delay is learnt"
    );
    // A picture the display has no room for gives way to the next one.
    assert!(!pacer.keeps_every_picture());
    assert!(pacer.skips_instead_of_waiting(120.0));
}

/// Only Balanced at V-Sync and the display's own rate has the grid, and not under KMS or on Apple's
/// displays, which the tests around this one leave out.
#[test]
fn only_balanced_at_the_displays_own_rate_uses_the_grid() {
    let grid = |mode, interval_us, pacing, fps| {
        Pacer::new(mode, interval_us)
            .with_frame_pacing(pacing, fps)
            .host_grid()
    };
    let balanced = FramePacing::Balanced;
    for (interval_us, fps) in [(16_667, 60), (16_683, 60), (11_125, 90)] {
        assert_eq!(
            grid(PacingMode::Vsync, interval_us, balanced, fps),
            !cfg!(target_vendor = "apple"),
            "{fps} fps on {interval_us} us"
        );
    }
    for (interval_us, fps) in [(16_667, 50), (13_333, 60), (8_333, 60)] {
        assert!(
            !grid(PacingMode::Vsync, interval_us, balanced, fps),
            "{fps} fps on {interval_us} us"
        );
    }
    assert!(
        !grid(PacingMode::Vsync, 0, balanced, 60),
        "a display that tells no refresh rate"
    );
    for mode in [PacingMode::HostTimes, PacingMode::Immediate] {
        assert!(!grid(mode, 16_667, balanced, 60), "{mode:?}");
    }
    for pacing in [
        FramePacing::Latency,
        FramePacing::CapFps,
        FramePacing::Smoothness,
    ] {
        assert!(!grid(PacingMode::Vsync, 16_667, pacing, 60), "{pacing:?}");
    }
    let kms = Pacer::new(PacingMode::Vsync, 16_667)
        .with_frame_pacing(balanced, 60)
        .with_kms(true);
    assert!(!kms.host_grid());
}

/// A display that has told no refresh yet, or none for a second, gets each picture at once, and so
/// does one with no cadence to keep.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn balanced_shows_a_picture_at_once_without_a_refresh_or_a_cadence() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 10_000).with_frame_pacing(FramePacing::Balanced, 100);
    let held_us = |pacer: &mut Pacer, pc_us: u64| {
        let mut picture = decoded(pc_us + 1_000);
        picture.rtp = (pc_us * 9 / 100) as u32;
        pacer.accept(picture);
        let picture = crate::stream::pipeline::lock(&pacer.pending)
            .pop_back()
            .unwrap();
        picture.present_us - picture.decoded.ready_us
    };
    assert_eq!(held_us(&mut pacer, 990_000), 0);
    pacer.set_grid(refresh_grid(1_000_000, 10_000_000), 3_000);
    // The delay is learnt for a quarter of a second.
    for pc_us in (1_000_000..1_250_000).step_by(10_000) {
        assert_eq!(held_us(&mut pacer, pc_us), 0, "{pc_us} us");
    }
    // Then a picture goes out the deadline and the lead, 5.5 ms, before its refresh.
    assert_eq!(held_us(&mut pacer, 1_250_000), 3_500);
    // Half a second later, as after a still screen.
    assert_eq!(held_us(&mut pacer, 1_750_000), 0);
    for pc_us in (1_760_000..2_000_000).step_by(10_000) {
        assert_eq!(held_us(&mut pacer, pc_us), 3_500, "{pc_us} us");
    }
    assert_eq!(
        held_us(&mut pacer, 2_000_000),
        0,
        "a second after the last refresh told"
    );
}

/// A Balanced VRR stream that the display check turns to V-Sync learns its delay on the grid from
/// the start, and learns Real VRR's again when the check brings VRR back.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn balanced_starts_its_delay_again_between_vrr_and_the_grid() {
    let interval = 8_333;
    let grid = refresh_grid(500_000, interval * 1000);
    let mut pacer =
        Pacer::new(PacingMode::HostTimes, interval).with_frame_pacing(FramePacing::Balanced, 120);
    pacer.set_grid(grid, 0);
    let mut i = 0u64;
    let mut next = |pacer: &mut Pacer| {
        i += 1;
        let host = i * interval as u64;
        let mut picture = decoded(50_000 + host + (i * 7 % 4) * 1_000);
        picture.rtp = (host * 9 / 100) as u32;
        let (rtp, ready) = (picture.rtp, picture.ready_us);
        pacer.accept(picture);
        (
            crate::stream::pipeline::lock(&pacer.pending)
                .pop_back()
                .unwrap()
                .present_us,
            rtp,
            ready,
        )
    };
    for _ in 0..60 {
        next(&mut pacer);
    }
    // Fallen back to V-Sync: scheduled as by a clock that saw nothing.
    pacer.mode = PacingMode::Vsync;
    let mut fresh = pacer.clock.clone();
    fresh.reset();
    for _ in 0..60 {
        let (present, rtp, ready) = next(&mut pacer);
        let s = fresh.schedule_on_grid_queued(rtp, ready, grid, 0);
        assert_eq!(
            present,
            if fresh.on_cadence() {
                s.release_us
            } else {
                ready
            }
        );
    }
    assert!(fresh.on_cadence());
    // VRR back: the same again, with Real VRR's schedule.
    pacer.mode = PacingMode::HostTimes;
    let mut fresh = pacer.clock.clone();
    fresh.reset();
    let (present, rtp, ready) = next(&mut pacer);
    assert_eq!(present, fresh.schedule_queued(rtp, ready, 0).present_us);
}

/// The tighter values of a wired link are for VRR.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn balanceds_grid_gives_late_pictures_the_most_room_on_every_link() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 16_667).with_frame_pacing(FramePacing::Balanced, 60);
    for link in [LinkProfile::Lan, LinkProfile::Default, LinkProfile::WanWifi] {
        pacer.mode = PacingMode::Vsync;
        pacer.set_link_profile(link);
        assert_eq!(pacer.link_profile(), LinkProfile::WanWifi);
        pacer.mode = PacingMode::HostTimes;
        pacer.set_link_profile(link);
        assert_eq!(pacer.link_profile(), link);
    }
}

/// A steering PC aims pictures on the grid at the time they go out, not at the deadline.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn the_phase_lock_aims_at_the_time_a_picture_on_the_grid_goes_out() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 16_667).with_frame_pacing(FramePacing::Balanced, 60);
    pacer.set_grid(refresh_grid(0, 16_667_000), 7_166);
    assert_eq!(pacer.grid_aim_us(), Some(7_166 + 4_166));
    assert_eq!(pacer.with_kms(true).grid_aim_us(), None);
    let latency = Pacer::new(PacingMode::Vsync, 16_667).with_frame_pacing(FramePacing::Latency, 60);
    assert_eq!(latency.grid_aim_us(), None);
}

#[test]
fn lowest_and_balanced_pacing_show_the_newest_due_picture() {
    for mode in [FramePacing::Latency, FramePacing::Balanced] {
        let mut pacer = Pacer::new(PacingMode::Vsync, 8_333).with_frame_pacing(mode, 60);
        for ready in [1_000, 9_000, 17_000] {
            pacer.accept(decoded(ready));
        }
        let (picture, dropped) = pacer.take_due(17_000);
        assert_eq!(
            (picture.unwrap().decoded.ready_us, dropped),
            (17_000, 2),
            "{mode:?}"
        );
    }
}

#[test]
fn balanced_under_kms_shows_each_picture_in_turn_at_the_displays_own_rate() {
    let newest = |pacing, fps, kms| {
        let mut pacer = Pacer::new(PacingMode::Vsync, 16_667)
            .with_frame_pacing(pacing, fps)
            .with_kms(kms);
        for ready in [1_000, 9_000, 17_000] {
            pacer.accept(decoded(ready));
        }
        let (picture, dropped) = pacer.take_due(17_000);
        (picture.unwrap().decoded.ready_us, dropped)
    };
    assert_eq!(newest(FramePacing::Balanced, 60, true), (1_000, 0));
    assert_eq!(newest(FramePacing::Balanced, 60, false), (17_000, 2));
    assert_eq!(newest(FramePacing::Balanced, 30, true), (17_000, 2));
    assert_eq!(newest(FramePacing::Latency, 60, true), (17_000, 2));
}

#[test]
fn smoothest_pacing_shows_each_picture_in_turn_and_skips_only_stale_ones() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 8_333).with_frame_pacing(FramePacing::Smoothness, 60);
    for ready in [1_000, 9_000, 17_000] {
        pacer.accept(decoded(ready));
    }
    let (picture, dropped) = pacer.take_due(17_000);
    assert_eq!(
        (picture.unwrap().decoded.ready_us, dropped),
        (1_000, 0),
        "16 ms old: still within a frame"
    );
    let (picture, dropped) = pacer.take_due(26_000);
    assert_eq!(
        (picture.unwrap().decoded.ready_us, dropped),
        (17_000, 1),
        "17 ms old with a newer one due: skipped"
    );
    assert!(pacer.next_due().is_none());
    pacer.accept(decoded(30_000));
    let (picture, dropped) = pacer.take_due(60_000);
    assert_eq!(
        (picture.unwrap().decoded.ready_us, dropped),
        (30_000, 0),
        "a lone late picture still shows"
    );
    let mut vrr =
        Pacer::new(PacingMode::Immediate, 8_333).with_frame_pacing(FramePacing::Smoothness, 60);
    vrr.accept(decoded(1_000));
    vrr.accept(decoded(2_000));
    assert_eq!(
        vrr.take_due(2_000).1,
        1,
        "without V-Sync the setting does not apply"
    );
}

#[test]
fn the_fps_limit_gives_each_picture_its_own_slot_holding_it_at_most_a_frame() {
    let mut pacer = Pacer::new(PacingMode::Vsync, 8_333).with_frame_pacing(FramePacing::CapFps, 60);
    // Two pictures that came 2 ms apart, then one late.
    for ready in [10_000, 12_000, 60_000] {
        pacer.accept(decoded(ready));
    }
    let (picture, dropped) = pacer.take_due(12_000);
    let picture = picture.unwrap();
    assert_eq!(
        (
            picture.decoded.ready_us,
            picture.present_us,
            picture.hold_us,
            dropped
        ),
        (10_000, 10_000, 0, 0)
    );
    assert_eq!(
        pacer.next_due(),
        Some(26_666),
        "the early one waits for the next slot"
    );
    assert!(pacer.take_due(20_000).0.is_none());
    let (picture, dropped) = pacer.take_due(26_666);
    let picture = picture.unwrap();
    assert_eq!(
        (picture.decoded.ready_us, picture.hold_us, dropped),
        (12_000, 14_666, 0)
    );
    assert_eq!(
        pacer.next_due(),
        Some(60_000),
        "a late picture starts the slots again"
    );
    pacer.accept(decoded(60_500));
    pacer.accept(decoded(61_000));
    assert_eq!(
        pacer.take_due(100_000).1,
        2,
        "pictures more than a frame old give way to the newest due one"
    );
}

/// The phase report, the lock and the hold, end to end with the stream loop: the report aims at the
/// present lead (`held_present_lead_us`), the lock puts the picture `DEFAULT_MARGIN_NS` past that
/// aim, the loop takes it (`Pacer::take_due`) and holds it until the refresh that opens its turn.
/// Every present then goes out just after that refresh, one hold apart, and the hold really waits;
/// aimed at the deadline the turn must make, the lock delivered after the present target and the
/// hold never waited.
#[test]
fn a_steered_stream_meets_its_hold_at_the_present_lead() {
    use crate::stream::phase;
    use rubylight_protocol::phase_lock::PhaseLock;
    const REFRESH_US: u64 = 8_333;
    const HELD: u32 = 2;
    const MARGIN_US: u64 = 5_000;
    const GUARD_US: u64 = phase::HELD_LATCH_GUARD_US;
    // Where a steering host puts the early edge past the aim (`PhaseLock::DEFAULT_MARGIN_NS`).
    const LOCK_US: i64 = PhaseLock::DEFAULT_MARGIN_NS / 1_000;
    let lead = phase::held_present_lead_us(REFRESH_US, GUARD_US);
    assert_eq!(lead, REFRESH_US - GUARD_US);
    let mut pacer = Pacer::new(PacingMode::Vsync, i64::from(HELD) * REFRESH_US as i64)
        .with_frame_pacing(FramePacing::Latency, 60);
    let mut anchor = phase::HeldAnchor::default();
    // The last picture was shown at refresh 100 (t = 833_300): the next turn is refresh 102.
    let mut shown = Some(100u32);
    let mut presents = Vec::new();
    for turn in (102..=108).step_by(HELD as usize) {
        let turn_us = u64::from(turn) * REFRESH_US;
        let ready_us = turn_us - lead - LOCK_US as u64;
        pacer.accept(decoded(ready_us));
        let (picture, replaced) = pacer.take_due(ready_us);
        assert!(
            picture.is_some() && replaced == 0,
            "the lock delivers the picture when its turn is due"
        );
        // The report latches on the latest grid refresh at the delivery, and the lock reads its own
        // margin one report period on from the aim.
        let latest = (ready_us / REFRESH_US) as u32;
        let (latch_us, report_period_us) =
            phase::held_latch(latest as u64 * REFRESH_US, latest, shown, HELD, REFRESH_US);
        let (aimed_latch, report_period_ns) = phase::aimed(
            Some((latch_us as i64, (report_period_us * 1_000) as i64)),
            lead as i64,
        )
        .unwrap();
        assert_eq!(
            report_period_ns / 1_000,
            (u64::from(HELD) * REFRESH_US) as i64,
            "the report's period is the hold"
        );
        assert_eq!(
            aimed_latch - ready_us as i64 + report_period_ns / 1_000,
            LOCK_US,
            "the lock's margin, one period on"
        );
        let wait = anchor.hold(
            ready_us,
            latest as u64 * REFRESH_US,
            latest,
            shown,
            HELD,
            REFRESH_US,
            MARGIN_US,
            GUARD_US,
            phase::EARLY_SPARE_US,
            phase::EARLY_FOR_US,
        );
        assert_eq!(
            wait as i64, LOCK_US,
            "the picture is ready before its hold: the hold waits the lock's margin"
        );
        let present = ready_us + wait;
        assert_eq!(
            present,
            turn_us - lead,
            "the present goes out just after the refresh that opens the turn"
        );
        presents.push(present);
        anchor.presented(turn - 100);
        // The display shows it at that turn's refresh, where the next grid counts from.
        shown = Some(present.div_ceil(REFRESH_US) as u32);
        assert_eq!(shown, Some(turn));
    }
    assert!(
        presents
            .windows(2)
            .all(|pair| pair[1] - pair[0] == u64::from(HELD) * REFRESH_US),
        "one hold apart: {presents:?}"
    );
}

/// A stream faster than the held rate, in the renderer's order: the loop sleeps until the oldest
/// waiting picture is due (`Pacer::next_due`), takes the due pictures (`Pacer::take_due`), and holds
/// the one it keeps until the refresh that opens its turn (`HeldAnchor::hold`). One picture a turn,
/// a whole hold apart; the pictures that come during a hold wait for the next turn, where the take
/// drops the ones it replaces. Taking all four at once would show the newest of them; the loop
/// cannot, the hold blocks it, so a turn shows the picture that was newest when the last present
/// went out, up to a hold after it was.
#[test]
fn a_stream_faster_than_the_hold_shows_one_picture_a_turn_in_the_renderers_order() {
    use crate::stream::phase;
    const REFRESH_US: u64 = 8_333;
    const HELD: u32 = 2;
    const MARGIN_US: u64 = 5_000;
    const GUARD_US: u64 = phase::HELD_LATCH_GUARD_US;
    // 240 fps: a picture every 4 167 µs, four to a turn of 16 666.
    const PICTURE_US: u64 = 4_167;
    let lead = phase::held_present_lead_us(REFRESH_US, GUARD_US);
    let mut pacer = Pacer::new(PacingMode::Vsync, i64::from(HELD) * REFRESH_US as i64)
        .with_frame_pacing(FramePacing::Latency, 60);
    let mut anchor = phase::HeldAnchor::default();
    let (mut next_ready, mut now) = (100_000u64, 100_000u64);
    let mut last: Option<u32> = None;
    let (mut accepted, mut count, mut shown, mut dropped, mut presents) =
        (0u32, 0u32, Vec::new(), 0u32, Vec::new());
    for _ in 0..12 {
        // The receive side delivers the pictures whose time has come; the loop then waits for the
        // oldest one it has, or for the next picture when nothing waits.
        while next_ready <= now {
            pacer.accept(decoded(next_ready));
            accepted += 1;
            next_ready += PICTURE_US;
        }
        let Some(due) = pacer.next_due() else {
            now = next_ready;
            continue;
        };
        if due > now {
            now = due;
            continue;
        }
        let (picture, replaced) = pacer.take_due(now);
        dropped += replaced;
        let Some(picture) = picture else { continue };
        let latest = (now / REFRESH_US) as u32;
        let wait = anchor.hold(
            now,
            u64::from(latest) * REFRESH_US,
            latest,
            last,
            HELD,
            REFRESH_US,
            MARGIN_US,
            GUARD_US,
            phase::EARLY_SPARE_US,
            phase::EARLY_FOR_US,
        );
        now += wait;
        count += 1;
        anchor.presented(count);
        shown.push(picture.decoded.ready_us);
        presents.push(now);
        // The swap chain shows it at the next refresh, where the next turn counts from.
        last = Some(now.div_ceil(REFRESH_US) as u32);
        // The draw and the present call take a moment; the next picture is due after this one.
        now += 1;
    }
    assert!(shown.len() >= 6, "a few turns: {shown:?}");
    assert_eq!(
        accepted as usize,
        shown.len() + dropped as usize,
        "every picture shown or dropped: {shown:?} dropped {dropped}"
    );
    assert!(dropped > 0, "the pictures a hold replaces are dropped");
    // Every present after the first startup one goes out just after the refresh that opens a turn,
    // a whole hold after the one before.
    for pair in presents[1..].windows(2) {
        assert_eq!(
            pair[1] - pair[0],
            u64::from(HELD) * REFRESH_US,
            "one turn apart: {presents:?}"
        );
    }
    assert!(
        presents[1..]
            .iter()
            .all(|present| (present + lead).is_multiple_of(REFRESH_US)),
        "at the present lead: {presents:?}"
    );
    // A picture shown at a turn was waiting before the previous turn's present went out: the take
    // after that present keeps the newest picture that came during the hold and drops the older ones,
    // so a turn shows a picture up to a hold after it was the newest.
    for (at, ready) in shown.iter().enumerate().skip(2) {
        assert!(
            *ready < presents[at - 1],
            "a picture waiting from before the previous present took the next turn: {shown:?} at {presents:?}"
        );
    }
}

/// Nightjar #175: Steam Deck OLED runs at 89.89 Hz (11_125 us refresh) while a 90 fps stream has
/// `frame_us(90) == 11_111 us`. In Smoothness mode, a frame waiting one normal V-Sync refresh plus
/// minor scheduling jitter must not be falsely dropped as stale; a genuinely stalled frame still is.
#[test]
fn smoothness_on_fractional_panel_does_not_falsely_drop_one_refresh_old_frames() {
    // 89.89 Hz panel -> min_interval_us = 11_125 us, 90 fps stream -> frame_us = 11_111 us.
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 11_125).with_frame_pacing(FramePacing::Smoothness, 90);
    pacer.accept(decoded(10_000));
    pacer.accept(decoded(21_111));
    // 11_500 us old (> 11_111 us frame_us, <= 11_125 + 2_000 us stale_frame_us): kept in order!
    let (picture, dropped) = pacer.take_due(21_500);
    assert_eq!((picture.unwrap().decoded.ready_us, dropped), (10_000, 0));
    // Genuinely stalled frame (> 13_125 us old) with a newer frame due is still dropped.
    pacer.accept(decoded(32_222));
    let (picture, dropped) = pacer.take_due(35_000);
    assert_eq!((picture.unwrap().decoded.ready_us, dropped), (32_222, 1));
    // 59.94 Hz panel (16_683 us) @ 60 fps (16_666 us): same protection.
    let mut ntsc =
        Pacer::new(PacingMode::Vsync, 16_683).with_frame_pacing(FramePacing::Smoothness, 60);
    ntsc.accept(decoded(1_000));
    ntsc.accept(decoded(17_666));
    let (picture, dropped) = ntsc.take_due(18_200);
    assert_eq!((picture.unwrap().decoded.ready_us, dropped), (1_000, 0));
    // 119.88 Hz panel (8_342 us) @ 60 fps holding 2 refreshes (16_684 us turn): same +2 ms protection.
    let mut doubled =
        Pacer::new(PacingMode::Vsync, 8_342).with_frame_pacing(FramePacing::Smoothness, 60);
    doubled.set_held_refreshes(2);
    doubled.accept(decoded(1_000));
    doubled.accept(decoded(17_666));
    let (picture, dropped) = doubled.take_due(18_200);
    assert_eq!((picture.unwrap().decoded.ready_us, dropped), (1_000, 0));
}

#[test]
fn balanced_does_not_start_a_second_wait_from_a_host_timed_picture() {
    // At 60 fps on 240 Hz the first two pictures have already been assigned a
    // display interval by HostTimes when the display falls back to V-Sync.
    let mut pacer =
        Pacer::new(PacingMode::HostTimes, 4_167).with_frame_pacing(FramePacing::Balanced, 60);
    pacer.accept(decoded(100_000));
    let first = pacer.next_due().unwrap();
    assert_eq!(pacer.take_due(first).0.unwrap().decoded.ready_us, 100_000);
    pacer.accept(decoded(101_430));
    let second = pacer.next_due().unwrap();
    assert!(second > 101_430);
    pacer.mode = PacingMode::Vsync;
    let (shown, dropped) = pacer.take_due(second);
    assert_eq!(shown.unwrap().decoded.ready_us, 101_430);
    assert_eq!(dropped, 0);

    // The third picture would otherwise wait behind the second for a full
    // stream tick, by which point the fourth would replace it.
    pacer.accept(decoded(107_200));
    assert_eq!(pacer.next_due(), Some(107_200));
    assert_eq!(pacer.take_due(107_200).0.unwrap().decoded.ready_us, 107_200);
    pacer.accept(decoded(114_700));
    let next = pacer.next_due().unwrap();
    assert!(next.abs_diff(121_783) <= 1);
    let (shown, dropped) = pacer.take_due(next);
    assert_eq!(shown.unwrap().decoded.ready_us, 114_700);
    assert_eq!(dropped, 0);

    // A second switch must not reuse the previous Balanced deadline.
    pacer.mode = PacingMode::HostTimes;
    pacer.set_held_refreshes(1);
    pacer.mode = PacingMode::Vsync;
    pacer.set_held_refreshes(1);
    pacer.accept(decoded(130_000));
    assert_eq!(pacer.next_due(), Some(130_000));
}

#[test]
fn a_host_timed_picture_without_a_hold_does_not_delay_the_one_behind_it() {
    let mut pacer =
        Pacer::new(PacingMode::HostTimes, 4_167).with_frame_pacing(FramePacing::Balanced, 60);
    for _ in 0..rubylight_protocol::present_clock::BEHIND_AFTER_FRAMES {
        pacer.observe_decode_queue(3);
    }
    pacer.accept(decoded(100_000));
    pacer.observe_decode_queue(0);
    pacer.accept(decoded(101_000));

    pacer.mode = PacingMode::Vsync;
    let (shown, dropped) = pacer.take_due(102_000);
    assert_eq!(dropped, 0);
    let shown = shown.unwrap();
    assert_eq!(shown.present_us, shown.decoded.ready_us);
    assert_eq!(pacer.next_due(), Some(104_167));
}

#[test]
fn an_unspaced_picture_starts_balanced_when_the_display_switches_before_the_flip() {
    // The picture had no host deadline. Without starting Balanced on it,
    // a queued successor could be shown just 1 ms later.
    for (mode, refreshes) in [(PacingMode::Vsync, 4), (PacingMode::Immediate, 1)] {
        let mut pacer = Pacer::new(mode, 4_167).with_frame_pacing(FramePacing::Balanced, 60);
        pacer.set_held_refreshes(refreshes);
        pacer.accept(decoded(100_000));
        pacer.mode = PacingMode::Vsync;
        pacer.set_held_refreshes(1);
        assert!(pacer.take_due(100_000).0.is_some());

        pacer.accept(decoded(101_000));
        assert!(pacer.take_due(101_000).0.is_none(), "{mode:?}");
        let next = pacer.next_due().unwrap();
        assert!(next.abs_diff(114_583) <= 1, "{mode:?} due at {next}");
        let (shown, dropped) = pacer.take_due(next);
        assert_eq!(shown.unwrap().decoded.ready_us, 101_000);
        assert_eq!(dropped, 0);
    }
}

#[test]
fn balanced_follows_the_stream_clock_through_bursts_on_faster_displays() {
    // With no flip timestamps, the next turn may open half a refresh early. Repeated
    // early takes must not subtract half a refresh from *every* stream period.
    for refresh in [8_333, 6_944, 11_111] {
        let mut pacer =
            Pacer::new(PacingMode::Vsync, refresh).with_frame_pacing(FramePacing::Balanced, 60);
        let mut taken = 0;
        for tick in 0..900 {
            let now = 1_000_000 + tick * refresh as u64;
            // A new picture on every refresh exercises the newest-frame queue under load.
            pacer.accept(decoded(now));
            if let Some(picture) = pacer.take_due(now).0 {
                assert_eq!(picture.decoded.ready_us, now);
                let target = 1_000_000 + taken * 1_000_000 / 60;
                assert!(
                    now.abs_diff(target) <= refresh as u64 / 2 + 1,
                    "{refresh} us display: frame {taken} taken at {now}, expected near {target}"
                );
                taken += 1;
            }
        }
        assert!(taken > 300);
    }
}

#[test]
fn balanced_tracks_fractional_rate_changes_and_restarts_after_a_pause() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 8_333).with_frame_pacing(FramePacing::Balanced, 60);
    pacer.accept(decoded(100_000));
    assert!(pacer.take_due(100_000).0.is_some());
    let start = 105_000;
    pacer.accept(decoded(start));
    assert!(pacer.next_due().unwrap() > start);
    pacer.set_fps_millihz(59_940);
    assert_eq!(pacer.next_due(), Some(start));
    assert!(pacer.take_due(start).0.is_some());
    // At 59.94 fps, rounding to 60 fps would lose over a refresh in ten seconds.
    for frame in 1..=600 {
        let target = start + frame * 1_000_000_000 / 59_940;
        pacer.accept(decoded(target - 6_000));
        pacer.set_fps_millihz(59_940);
        let gate = pacer.next_due().unwrap();
        assert!(gate.abs_diff(target - 4_166) <= 1, "frame {frame}: {gate}");
        assert!(pacer.take_due(gate).0.is_some());
    }
    let late = 11_000_000;
    pacer.accept(decoded(late));
    assert!(pacer.take_due(late).0.is_some());
    pacer.accept(decoded(late + 100));
    assert_eq!(pacer.next_due(), Some(late + 12_516));
    pacer.set_min_interval_us(6_944);
    assert_eq!(pacer.next_due(), Some(late + 100));
}

#[test]
fn balanced_paces_newest_frame_to_stream_cadence_on_faster_displays() {
    // 60 fps stream (16_666 us) on 144 Hz display (6_944 us refresh, held_refreshes == 1):
    // Balanced opens the first turn at frame_us - refresh_us / 2 (13_194 us) and shows the newest
    // waiting frame when the turn opens, unlike Latency which shows immediately at the next V-Sync.
    let mut balanced =
        Pacer::new(PacingMode::Vsync, 6_944).with_frame_pacing(FramePacing::Balanced, 60);
    let mut latency =
        Pacer::new(PacingMode::Vsync, 6_944).with_frame_pacing(FramePacing::Latency, 60);
    balanced.accept(decoded(10_000));
    latency.accept(decoded(10_000));
    assert_eq!(
        balanced.take_due(10_000).0.unwrap().decoded.ready_us,
        10_000
    );
    assert_eq!(latency.take_due(10_000).0.unwrap().decoded.ready_us, 10_000);

    // An early frame arriving 5 ms later is shown at once by Latency, held by Balanced.
    balanced.accept(decoded(15_000));
    latency.accept(decoded(15_000));
    assert_eq!(latency.take_due(15_000).0.unwrap().decoded.ready_us, 15_000);
    assert!(balanced.take_due(15_000).0.is_none());
    assert_eq!(balanced.next_due(), Some(23_194));

    // A newer frame arriving before the Balanced turn replaces the waiting one.
    balanced.accept(decoded(22_000));
    let (picture, dropped) = balanced.take_due(23_194);
    assert_eq!((picture.unwrap().decoded.ready_us, dropped), (22_000, 1));
}

#[test]
fn an_in_order_pacing_keeps_every_picture_at_v_sync_only() {
    for (pacing, kms, in_order) in [
        (FramePacing::Latency, true, false),
        (FramePacing::Balanced, false, false),
        (FramePacing::Balanced, true, true),
        (FramePacing::CapFps, false, true),
        (FramePacing::Smoothness, false, true),
    ] {
        for mode in [
            PacingMode::Vsync,
            PacingMode::Immediate,
            PacingMode::HostTimes,
        ] {
            let pacer = Pacer::new(mode, 16_667)
                .with_frame_pacing(pacing, 60)
                .with_kms(kms);
            assert_eq!(pacer.in_order(), in_order, "{pacing:?} KMS {kms}");
            assert_eq!(
                pacer.keeps_every_picture(),
                mode == PacingMode::Vsync && in_order,
                "{mode:?} {pacing:?} KMS {kms}"
            );
        }
    }
}

#[test]
fn set_min_interval_us_propagates_to_present_clock() {
    let mut pacer = Pacer::new(PacingMode::HostTimes, 16_667);
    assert_eq!(pacer.clock.settings.min_interval_us, 16_667);
    // Warm up past 250 ms at 30 fps so HostTimes is settled with no backlog.
    let mut host = 0u64;
    let push = |pacer: &mut Pacer, host_us: u64| {
        let mut picture = decoded(1_000_000 + host_us);
        picture.rtp = (host_us * 9 / 100) as u32;
        pacer.accept(picture);
        crate::stream::pipeline::lock(&pacer.pending)
            .pop_back()
            .unwrap()
            .present_us
    };
    for _ in 0..20 {
        host += 33_333;
        push(&mut pacer, host);
    }
    // Switching from 60 Hz to 240 Hz updates both pacer.min_interval_us and pacer.clock.
    pacer.set_min_interval_us(4_167);
    assert_eq!(pacer.clock.settings.min_interval_us, 4_167);
    host += 33_333;
    let first = push(&mut pacer, host);
    host += 1_000;
    let second = push(&mut pacer, host);
    assert_eq!(
        second - first,
        4_167,
        "HostTimes uses updated 240 Hz floor, not initial 60 Hz"
    );
}

#[test]
fn kms_late_commit_absorbs_single_jitter_crossing_and_drains_sustained_queue() {
    let mut pacer =
        Pacer::new(PacingMode::Vsync, 16_667).with_frame_pacing(FramePacing::Latency, 60);

    // A single transient 2-deep arrival at commit_at shows both frames in turn (0 drops).
    pacer.accept(decoded(100_000));
    pacer.accept(decoded(112_000));
    let (pic, dropped) = pacer.take_due_for_kms(112_667, true);
    assert_eq!((pic.unwrap().decoded.ready_us, dropped), (100_000, 0));
    // Next refresh has only the second frame left -> streak resets cleanly.
    let (pic, dropped) = pacer.take_due_for_kms(129_334, true);
    assert_eq!((pic.unwrap().decoded.ready_us, dropped), (112_000, 0));

    // A sustained 2-deep standing queue drains on the 4th consecutive refresh.
    let mut t = 200_000u64;
    pacer.accept(decoded(t));
    for step in 1..=4u64 {
        t += 16_000;
        pacer.accept(decoded(t));
        let now = t + 200;
        let (pic, dropped) = pacer.take_due_for_kms(now, true);
        if step < 4 {
            assert_eq!(dropped, 0, "transient step {step} keeps FIFO");
            assert_eq!(pic.unwrap().decoded.ready_us, t - 16_000);
        } else {
            assert_eq!(dropped, 1, "sustained 4th refresh drains standing queue");
            assert_eq!(pic.unwrap().decoded.ready_us, t);
        }
    }

    // A 3-deep backlog always drains immediately.
    pacer.accept(decoded(400_000));
    pacer.accept(decoded(401_000));
    pacer.accept(decoded(402_000));
    let (pic, dropped) = pacer.take_due_for_kms(403_000, true);
    assert_eq!((pic.unwrap().decoded.ready_us, dropped), (402_000, 2));
}

/// The newest picture is shown at once, on a display faster than the stream too.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn ultra_low_latency_shows_the_newer_of_a_pair_on_a_kms_plane() {
    for (interval_us, fps) in [(16_667, 60), (6_944, 60)] {
        let mut pacer =
            Pacer::new(PacingMode::Vsync, interval_us).with_frame_pacing(FramePacing::Ultra, fps);
        pacer.accept(decoded(100_000));
        pacer.accept(decoded(112_000));
        let (pic, dropped) = pacer.take_due_for_kms(112_667, true);
        assert_eq!(
            (pic.unwrap().decoded.ready_us, dropped),
            (112_000, 1),
            "{fps} fps, a refresh every {interval_us} us"
        );
    }
}

#[test]
fn link_profile_selection_and_pacer_propagation() {
    assert_eq!(
        select_link_profile(false, false, Some(2_000)),
        LinkProfile::Lan
    );
    assert_eq!(select_link_profile(false, false, None), LinkProfile::Lan);
    assert_eq!(
        select_link_profile(false, true, Some(2_000)),
        LinkProfile::Lan
    );
    assert_eq!(select_link_profile(false, true, None), LinkProfile::Default);
    assert_eq!(
        select_link_profile(true, false, Some(1_000)),
        LinkProfile::WanWifi
    );
    assert_eq!(
        select_link_profile(false, false, Some(WAN_RTT_THRESHOLD_US)),
        LinkProfile::WanWifi
    );

    let mut pacer = Pacer::new(PacingMode::HostTimes, 8_333);
    assert_eq!(pacer.link_profile(), LinkProfile::Default);
    pacer.set_link_profile(select_link_profile(false, false, Some(1_500)));
    assert_eq!(pacer.link_profile(), LinkProfile::Lan);
    assert_eq!(
        pacer.clock.settings.margin_us,
        rubylight_protocol::present_clock::LAN_MARGIN_US
    );
    assert_eq!(
        pacer.clock.settings.max_spread_us,
        Some(rubylight_protocol::present_clock::LAN_SPREAD_US)
    );
    pacer.set_link_profile(select_link_profile(true, false, Some(1_500)));
    assert_eq!(pacer.link_profile(), LinkProfile::WanWifi);
    assert_eq!(
        pacer.clock.settings.max_spread_us,
        Some(rubylight_protocol::present_clock::WAN_WIFI_SPREAD_US)
    );
    pacer.set_link_profile(select_link_profile(false, true, None));
    assert_eq!(pacer.link_profile(), LinkProfile::Default);
    assert_eq!(
        pacer.clock.settings.max_spread_us,
        Some(rubylight_protocol::present_clock::ADAPTIVE_SPREAD_US)
    );
}
