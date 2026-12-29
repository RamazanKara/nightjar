//! Display VSync phase lock (`0x5530`) for LG webOS TVs.
//!
//! LG webOS TVs present NDL DirectMedia video on a closed hardware video plane (`vdisp`) that
//! does not expose per-frame presentation timestamps. On webOS, however, the Wayland compositor's
//! 60 Hz UI frame callback (`wl_surface.frame`) is driven by the same hardware display crystal as
//! `vdisp` (`osd_irq` / `DE2IPC` stay bit-for-bit locked to `vdisp`).
//!
//! This module pairs that crystal-locked Wayland VSync reference with stratified queries of
//! `NDL_DirectVideoGetRenderBufferLength()` across the refresh period:
//! - By Little's Law, the time-averaged render-buffer depth `mean(q) * frame_period` equals the
//!   true waiting time of decoded frames inside `vdisp` (including any whole-frame backlog).
//! - Any initial backlog (`wait >= 0.85 * period`) is smoothly drained by steering the host to
//!   capture later until `vdisp` settles to zero extra queued frames (`q` in `{0, 1}`).
//! - Once in the zero-backlog regime, the constant pipeline offset (`latch_offset_ns`) between
//!   `NDL_DirectVideoPlay` and `vdisp` VSync is self-calibrated against `mean(q)`, and every
//!   frame's submit timestamp feeds `rubylight_protocol::phase_lock::SlackWindow` directly.
//! - On pause, stale VSync, unresponsive render-buffer hardware, or stream teardown, an explicit
//!   reliable [`Report::RELEASE`] is emitted so hosts without a report timeout (such as Moonshine)
//!   immediately return to their own clock.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rubylight_protocol::phase_lock::{Report, SlackWindow};

#[cfg(target_os = "linux")]
mod wayland;

/// How often a phase-lock report is emitted (500 ms, matching Desktop and Android).
pub const REPORT_INTERVAL_NS: i64 = 500_000_000;
/// Minimum submitted frames required before summarising a window.
const MIN_REPORT_FRAMES: usize = 10;
/// Abandon a sparse window after 1.5 s with too few frames.
const MAX_REPORT_WINDOW_NS: i64 = 1_500_000_000;
/// Frame gap that resets in-flight window samples (250 ms).
const GAP_RESET_NS: i64 = 250_000_000;
/// Maximum age of the latest Wayland VSync tick before treating the reference clock as stale.
pub const VSYNC_STALE_NS: i64 = 500_000_000;
/// Valid wire refresh period bounds (500 Hz .. 24 Hz, matching [`Report::decode`]).
const MIN_PERIOD_NS: i64 = 2_000_000;
const MAX_PERIOD_NS: i64 = 41_700_000;
/// Period shift large enough (>100 µs) to indicate a genuine display refresh-rate switch
/// (e.g. 50 ↔ 60 ↔ 120 Hz) that resets the window, calibration, and drain state.
const PERIOD_SWITCH_THRESHOLD_NS: i64 = 100_000;
/// Smaller period change (>2 µs) adopted cleanly on a window boundary when an initially unsnapped
/// startup estimate finishes converging to the true crystal period, while suppressing sub-2 µs
/// noise that would needlessly reset the host's rate trim.
const PERIOD_CONVERGE_THRESHOLD_NS: i64 = 2_000;
/// Minimum stratified `render_buffer` samples in a window to trust the Little's Law wait estimate.
const MIN_QUEUE_SAMPLES: u32 = 4;
/// Enter backlog-drain mode when effective `vdisp` waiting time (above `floor_ns`) exceeds
/// `0.85 * period` (approaching a full extra queued frame `B >= 1`).
const DRAIN_ENTER_NUM: i64 = 85;
/// Exit backlog-drain mode (emitting one `Report::RELEASE` to clear host trim/drift windup) once
/// effective `vdisp` waiting time drops to or below `0.55 * period`. Leaving a 55% refresh cushion
/// ensures in-flight drain frames during the ~50–100 ms RTT never overshoot 0 ms and wrap.
const DRAIN_EXIT_NUM: i64 = 55;
const DRAIN_DEN: i64 = 100;
/// Cap positive wire `lead_ns` at `38%` of a refresh (`3.17 ms` at 120 Hz) in both drain and lock
/// modes so host PI controllers (such as Moonshine's `trim_ns`) drain smoothly without violent
/// integrator windup that overshoots the 0 ms VSync cliff.
const MAX_LEAD_NUM: i64 = 38;
const MAX_LEAD_DEN: i64 = 100;
/// Initial hardware pipeline floor (decode + pre-scanout hold inside
/// `NDL_DirectVideoGetRenderBufferLength()`): starts at `min(2.0 ms, 25% of period)` and
/// auto-learns up to `70%` of period on the first cliff wrap (e.g. `~4.5 ms` on 4K120 HEVC),
/// relaxing back down if `wait_ns` ever sits stably below `floor_ns` without wrapping.
const DEFAULT_FLOOR_NS: i64 = 2_000_000;
const DEFAULT_FLOOR_MAX_NUM: i64 = 25;
const MAX_FLOOR_NUM: i64 = 70;
const FLOOR_STEP_NUM: i64 = 5;
const FLOOR_DEN: i64 = 100;
const FLOOR_RELAX_WINDOWS: u8 = 6;
/// Consecutive backlog-drain windows (~8 s) above `enter_drain` with no meaningful reduction in
/// queue depth before assuming an unresponsive or unpaced source and releasing Phase Lock cleanly.
const DRAIN_STALL_LIMIT: u8 = 16;
/// Maximum times Phase Lock may re-engage after a stall release (e.g. after a loading screen or
/// non-VSync cutscene clears and `wait` drops back below `exit_drain`), preventing endless
/// retries against a permanently unpaced app while staying permanently off if `render_buffer`
/// never drains.
const MAX_STALL_RECOVERIES: u8 = 2;
/// Steady-state calibration deadband (250 µs): avoids jiggling `latch_offset_ns` on stratified
/// quantization noise once locked.
const CALIBRATION_DEADBAND_NS: i64 = 250_000;

/// Snapshot of the crystal-locked display VSync grid on the shared monotonic nanosecond clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VsyncClock {
    /// Timestamp of a recent display refresh edge (ns since shared epoch).
    pub anchor_ns: i64,
    /// Estimated video-plane refresh period (ns).
    pub period_ns: i64,
    /// Timestamp when this snapshot was last refreshed by a compositor tick (ns).
    pub updated_ns: i64,
}

/// Outbound control action emitted by [`PhaseTracker`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseAction {
    Report(Report),
    Release,
}

/// Configuration for webOS Phase Lock on a single stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhaseConfig {
    /// Negotiated stream frame rate (fps).
    pub stream_fps: u32,
    /// TV panel refresh rate × 100 if reported by SDL-webOS, else `0`.
    pub screen_rate_x100: u32,
}

/// Derives the video-plane refresh period from the Wayland UI frame-callback period when the UI
/// rate is an integer divisor `1..=4` of the target display rate (within 2% tolerance).
///
/// For example, an LG OLED with a 120 Hz panel (`target_rate_x100 = 12000`) and a 60 Hz UI plane
/// (`ui_period_ns ≈ 16_666_667`) yields `k = 2` and `period_ns = 8_333_333`.
/// When the measured period lies within 333 ppm of the exact nominal or broadcast `1000/1001`
/// rate, it snaps to that exact period so startup jitter never biases the host's base interval;
/// the PLL anchor still tracks the true hardware crystal.
/// A non-integer ratio (e.g. 60 Hz UI on a 144 Hz panel) returns `None` so we never report a
/// mismatched grid.
pub fn derive_video_period(ui_period_ns: i64, target_rate_x100: u32) -> Option<i64> {
    if ui_period_ns <= 0 || target_rate_x100 == 0 {
        return None;
    }
    let nominal_ns = 100_000_000_000_i64 / i64::from(target_rate_x100);
    if !(MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&nominal_ns) {
        return None;
    }
    let mut best: Option<(i64, i64)> = None;
    for k in 1_i64..=4 {
        let expected_ui = nominal_ns * k;
        let diff = (ui_period_ns - expected_ui).abs();
        if diff <= ui_period_ns / 50 {
            let candidate = ui_period_ns / k;
            if (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&candidate)
                && best.is_none_or(|(best_diff, _)| diff < best_diff)
            {
                best = Some((diff, candidate));
            }
        }
    }
    let (_, candidate) = best?;
    // Snap within ~454 ppm to exact nominal rate (or NTSC 1000/1001 on 30/60/120/240 Hz modes) so
    // startup jitter never biases the host's base interval while keeping a clean guard band around
    // the +500 ppm midpoint between exact integer and 1000/1001 broadcast rates.
    if (candidate - nominal_ns).abs() * 2200 <= nominal_ns {
        return Some(nominal_ns);
    }
    if matches!(target_rate_x100, 3_000 | 6_000 | 12_000 | 24_000) {
        let ntsc_ns = (i128::from(nominal_ns) * 1001 / 1000) as i64;
        if (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&ntsc_ns)
            && (candidate - ntsc_ns).abs() * 2200 <= ntsc_ns
        {
            return Some(ntsc_ns);
        }
    }
    Some(candidate)
}

/// Tracks Wayland `wl_surface.frame` timestamps with a lower-envelope 2nd-order PLL to produce a
/// low-jitter [`VsyncClock`] that rides cleanly across scheduler delays and skipped UI callbacks
/// under heavy decode load without corrupting the estimated refresh period or losing phase lock.
pub struct VsyncEstimator {
    target_rate_x100: u32,
    /// Startup timestamp ring for outlier-immune median-chord period acquisition.
    init_stamps: [i64; Self::INIT_STAMPS],
    init_len: usize,
    ui_period_ns: i64,
    anchor_ns: i64,
    /// Locked ticks elapsed since startup acquisition; used for fast initial frequency pull-in
    /// during the first few seconds before tightening to low-noise crystal tracking.
    locked_ticks: u32,
    /// Consecutive ticks with `err > CLEAN_LATE_ERR_NS`; 1–2 in a row are ignored as transient
    /// scheduler preemption spikes, while 3+ indicate the PLL is drifting fast and must pull back.
    late_streak: u8,
}

impl VsyncEstimator {
    /// Startup timestamps collected (~750 ms at 60 Hz); chords are computed over the calmer tail
    /// `INIT_SKIP..INIT_STAMPS` so stream-startup burst latency cannot bias `ui_period_ns`.
    const INIT_STAMPS: usize = 46;
    const INIT_SKIP: usize = 10;
    const CHORD_SPAN: usize = 10;
    /// Initial locked ticks (~5 s at 60 Hz) with faster frequency pull-in before switching to
    /// narrow steady-state crystal tracking.
    const FAST_LOCK_TICKS: u32 = 300;
    const MIN_UI_PERIOD_NS: i64 = 4_000_000; // 250 Hz
    const MAX_UI_PERIOD_NS: i64 = 45_000_000; // 22 Hz
    /// Maximum skipped UI ticks bridged without re-anchoring (~1 s at 60 Hz). Over 1 s a 50 ppm
    /// crystal drifts by only 50 µs, so bridging avoids pointless startup re-acquisitions during
    /// transient decode bursts.
    const MAX_SKIPPED_TICKS: i64 = 60;
    /// Maximum positive wakeup lateness (500 µs) still treated as a clean timestamp for single-tick
    /// PLL updates; 1–2 larger positive errors reflect transient OS scheduling delay (one-sided
    /// late) and are ignored so preemption spikes never bias `ui_period_ns`.
    const CLEAN_LATE_ERR_NS: i64 = 500_000;
    /// Consecutive late ticks before assuming the learned period is slightly fast and re-engaging
    /// positive PLL tracking so `anchor_ns` can never permanently disconnect from hardware VSync.
    const LATE_STREAK_REENGAGE: u8 = 3;

    pub fn new(target_rate_x100: u32) -> Self {
        Self {
            target_rate_x100,
            init_stamps: [0; Self::INIT_STAMPS],
            init_len: 0,
            ui_period_ns: 0,
            anchor_ns: 0,
            locked_ticks: 0,
            late_streak: 0,
        }
    }

    fn reset_startup(&mut self, now_ns: i64) {
        self.init_stamps[0] = now_ns;
        self.init_len = 1;
        self.ui_period_ns = 0;
        self.anchor_ns = now_ns;
        self.locked_ticks = 0;
        self.late_streak = 0;
    }

    /// Records one `wl_callback.done` arrival timestamp (`now_ns`) and returns an updated
    /// [`VsyncClock`] once the UI cadence has stabilized.
    pub fn on_tick(&mut self, now_ns: i64) -> Option<VsyncClock> {
        if self.init_len == 0 && self.ui_period_ns == 0 {
            self.reset_startup(now_ns);
            return None;
        }

        // Startup phase: collect `INIT_STAMPS` consecutive plausible ticks and take the median
        // 22-tick chord so a few delayed wakeups cannot bias the initial UI period.
        if self.ui_period_ns == 0 {
            let prev = self.init_stamps[self.init_len - 1];
            let dt = now_ns - prev;
            if dt <= 0 || dt > Self::MAX_UI_PERIOD_NS * 2 {
                self.reset_startup(now_ns);
                return None;
            }
            if dt < Self::MIN_UI_PERIOD_NS {
                return None;
            }
            if self.init_len < Self::INIT_STAMPS {
                self.init_stamps[self.init_len] = now_ns;
                self.init_len += 1;
            }
            if self.init_len < Self::INIT_STAMPS {
                return None;
            }

            let mut dts = [0_i64; Self::INIT_STAMPS - 1];
            for (i, slot) in dts.iter_mut().enumerate() {
                *slot = self.init_stamps[i + 1] - self.init_stamps[i];
            }
            let mut sorted_dts = dts;
            sorted_dts.sort_unstable();
            let med_dt = sorted_dts[sorted_dts.len() / 2];
            if !(Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&med_dt) {
                self.reset_startup(now_ns);
                return None;
            }

            // Reconstruct integer tick indices so any skipped startup callback never biases chords.
            let mut idx = [0_i64; Self::INIT_STAMPS];
            for i in 1..Self::INIT_STAMPS {
                let step =
                    ((self.init_stamps[i] - self.init_stamps[i - 1] + med_dt / 2) / med_dt).max(1);
                idx[i] = idx[i - 1] + step;
            }

            // Median 10-tick chord over the calmer tail `[INIT_SKIP..INIT_STAMPS]`: skips the
            // initial stream-start burst, stays immune to mid-startup latency steps and skipped
            // ticks, and divides per-tick jitter by 10 (~±150 ppm).
            let mut chords = [0_i64; Self::INIT_STAMPS - Self::INIT_SKIP - Self::CHORD_SPAN];
            let mut valid = 0;
            for i in Self::INIT_SKIP..(Self::INIT_STAMPS - Self::CHORD_SPAN) {
                let di = idx[i + Self::CHORD_SPAN] - idx[i];
                if di > 0 {
                    let c = (self.init_stamps[i + Self::CHORD_SPAN] - self.init_stamps[i]) / di;
                    if (Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&c) {
                        chords[valid] = c;
                        valid += 1;
                    }
                }
            }
            if valid == 0 {
                self.reset_startup(now_ns);
                return None;
            }
            chords[..valid].sort_unstable();
            let measured = chords[valid / 2];

            // If `measured` snaps cleanly to a standard video period (e.g. exact 120.00 Hz or
            // 119.88 Hz), seed `ui_period_ns` with that exact integer multiple so startup chord
            // jitter never introduces a multi-hundred-ppm initial drift.
            let period_ns = derive_video_period(measured, self.target_rate_x100)?;
            let k = ((measured + period_ns / 2) / period_ns).clamp(1, 4);
            let seeded = k * period_ns;
            self.ui_period_ns = if (measured - seeded).abs() * 1000 <= seeded {
                seeded
            } else {
                measured
            };
            self.late_streak = 0;

            // Anchor on the lower envelope across the startup window: scheduling latency is
            // strictly >= 0, so the minimum residual `(t_i - idx_i * ui_period_ns)` tracks true VSync.
            let mut min_base = i64::MAX;
            for (&stamp, &tick) in self.init_stamps.iter().zip(idx.iter()) {
                let base = stamp - tick * self.ui_period_ns;
                if base < min_base {
                    min_base = base;
                }
            }
            self.anchor_ns = min_base + idx[Self::INIT_STAMPS - 1] * self.ui_period_ns;
            return Some(VsyncClock {
                anchor_ns: self.anchor_ns,
                period_ns,
                updated_ns: now_ns,
            });
        }

        // Locked lower-envelope 2nd-order PLL: bridges occasional skipped callbacks (`n in 1..=60`)
        // and ignores premature ticks (`n == 0`) or 1–2 tick late scheduling spikes without
        // corrupting `ui_period_ns` or ever permanently disconnecting from hardware VSync.
        let elapsed = now_ns - self.anchor_ns;
        if elapsed <= 0 {
            return None;
        }
        let n = (elapsed + self.ui_period_ns / 2) / self.ui_period_ns;
        if n == 0 {
            // Premature/back-to-back wakeup (< half a UI period after anchor): ignore without
            // resetting the locked PLL.
            return None;
        }
        if n > Self::MAX_SKIPPED_TICKS {
            // Prolonged pause (>1 s): re-acquire startup baseline cleanly.
            self.reset_startup(now_ns);
            return None;
        }
        let predicted = self.anchor_ns + n * self.ui_period_ns;
        let err = now_ns - predicted;
        self.locked_ticks = self.locked_ticks.saturating_add(1);
        let (freq_div, df_max) = if self.locked_ticks <= Self::FAST_LOCK_TICKS {
            (256, 1_500)
        } else {
            (1024, 100)
        };
        if err < -(self.ui_period_ns / 3) {
            // Large backward phase jump (rare compositor re-anchor): follow phase, keep period.
            self.anchor_ns = now_ns;
            self.late_streak = 0;
        } else if err.abs() <= Self::CLEAN_LATE_ERR_NS {
            // Clean wakeup within ±500 µs: symmetric 2nd-order PLL tracks exact crystal rate
            // without asymmetric frequency bias.
            self.late_streak = 0;
            self.anchor_ns = predicted + err / 8;
            let df = (err / (n * freq_div)).clamp(-df_max, df_max);
            let next_period = self.ui_period_ns + df;
            if (Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&next_period) {
                self.ui_period_ns = next_period;
            }
        } else if err < 0 {
            // Significantly earlier than predicted (>500 µs): pull phase toward lower envelope.
            self.late_streak = 0;
            self.anchor_ns = predicted + err / 2;
        } else {
            // Positive error > 500 µs: ignore 1–2 tick preemption spikes, but if 3+ consecutive
            // ticks stay late then `predicted` is running fast of true VSync -> gently pull back.
            self.late_streak = self.late_streak.saturating_add(1);
            if self.late_streak >= Self::LATE_STREAK_REENGAGE {
                let clamped_err = err.min(self.ui_period_ns / 4);
                self.anchor_ns = predicted + clamped_err / 4;
                let df = (clamped_err / (n * 1024)).clamp(0, 20);
                let next_period = self.ui_period_ns + df;
                if (Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&next_period) {
                    self.ui_period_ns = next_period;
                }
            } else {
                self.anchor_ns = predicted;
            }
        }

        let period_ns = derive_video_period(self.ui_period_ns, self.target_rate_x100)?;
        Some(VsyncClock {
            anchor_ns: self.anchor_ns,
            period_ns,
            updated_ns: now_ns,
        })
    }

    pub fn ui_period_ns(&self) -> i64 {
        self.ui_period_ns
    }
}

/// Pure, deterministic Phase Lock state machine for webOS NDL playback.
pub struct PhaseTracker {
    frame_period_ns: i64,
    window: SlackWindow,
    stable_period_ns: i64,
    last_frame_ns: i64,
    last_report_ns: i64,
    /// Calibrated phase offset (in `[0, period)`) of the effective NDL submit latch deadline
    /// relative to `VsyncClock::anchor_ns`.
    latch_offset_ns: i64,
    /// Estimated constant hardware latch floor inside `NDL_DirectVideoGetRenderBufferLength()`
    /// (time a frame remains counted after passing the pre-VSync latch deadline). Subtracted from
    /// raw `wait_ns` so `effective_wait_ns == 0` aligns with the true VSync-miss cliff.
    floor_ns: i64,
    calibrated: bool,
    cal_windows: u32,
    /// Stratified `NDL_DirectVideoGetRenderBufferLength` samples collected during this window.
    q_sum: u64,
    q_count: u32,
    q_max: i32,
    /// Backlog-drain state & progress guard.
    draining: bool,
    drain_best_wait_ns: i64,
    drain_stalled: u8,
    stall_paused: bool,
    stall_count: u8,
    disabled_unresponsive: bool,
    /// True once at least one non-release report has been emitted since the last release.
    reported: bool,
    /// Previous lock window's `(wait_ns, lead_ns)` for cliff-wrap detection.
    prev_lock: Option<(i64, i32)>,
    /// Consecutive non-wrapping lock windows safely below `floor_ns` (self-healing relaxation).
    below_floor_streak: u8,
    /// Last diagnostics summary for optional logging.
    last_wait_ns: i64,
    last_draining: bool,
}

impl PhaseTracker {
    pub fn new(stream_fps: u32) -> Self {
        let fps = i64::from(stream_fps.max(1));
        Self {
            frame_period_ns: 1_000_000_000 / fps,
            window: SlackWindow::default(),
            stable_period_ns: 0,
            last_frame_ns: 0,
            last_report_ns: 0,
            latch_offset_ns: 0,
            floor_ns: 0,
            calibrated: false,
            cal_windows: 0,
            q_sum: 0,
            q_count: 0,
            q_max: 0,
            draining: false,
            drain_best_wait_ns: i64::MAX,
            drain_stalled: 0,
            stall_paused: false,
            stall_count: 0,
            disabled_unresponsive: false,
            reported: false,
            prev_lock: None,
            below_floor_streak: 0,
            last_wait_ns: 0,
            last_draining: false,
        }
    }

    /// Records one stratified `NDL_DirectVideoGetRenderBufferLength()` sample.
    pub fn push_queue(&mut self, depth: i32) {
        let d = depth.max(0);
        self.q_sum = self.q_sum.saturating_add(d as u64);
        self.q_count = self.q_count.saturating_add(1);
        self.q_max = self.q_max.max(d);
    }

    fn reset_window(&mut self, now_ns: i64) {
        self.window = SlackWindow::default();
        self.q_sum = 0;
        self.q_count = 0;
        self.q_max = 0;
        self.last_report_ns = now_ns;
    }

    /// Releases the host if any report was previously sent and clears window state.
    pub fn release(&mut self) -> Option<PhaseAction> {
        self.window = SlackWindow::default();
        self.q_sum = 0;
        self.q_count = 0;
        self.q_max = 0;
        self.last_frame_ns = 0;
        self.last_report_ns = 0;
        if self.reported {
            self.reported = false;
            Some(PhaseAction::Release)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub fn is_reported(&self) -> bool {
        self.reported
    }

    pub fn is_calibrated(&self) -> bool {
        self.calibrated
    }

    pub fn is_stalled(&self) -> bool {
        self.disabled_unresponsive || self.stall_paused
    }

    pub fn last_wait_ns(&self) -> i64 {
        self.last_wait_ns
    }

    pub fn last_draining(&self) -> bool {
        self.last_draining
    }

    pub fn latch_offset_ns(&self) -> i64 {
        self.latch_offset_ns
    }

    pub fn floor_ns(&self) -> i64 {
        self.floor_ns
    }

    /// Feeds one `NDL_DirectVideoPlay` frame submission timestamp (`submit_ns`) and the current
    /// Wayland [`VsyncClock`]. Returns a [`PhaseAction`] whenever a report or release is due.
    pub fn on_frame(&mut self, submit_ns: i64, vsync: Option<VsyncClock>) -> Option<PhaseAction> {
        if self.disabled_unresponsive {
            return None;
        }
        let Some(vsync) = vsync.filter(|v| {
            submit_ns >= v.updated_ns
                && submit_ns - v.updated_ns <= VSYNC_STALE_NS
                && (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&v.period_ns)
        }) else {
            return self.release();
        };

        if self.last_frame_ns == 0
            || submit_ns < self.last_frame_ns
            || submit_ns - self.last_frame_ns > GAP_RESET_NS
        {
            self.reset_window(submit_ns);
        }

        let period_diff = if self.stable_period_ns > 0 {
            (vsync.period_ns - self.stable_period_ns).abs()
        } else {
            i64::MAX
        };
        let period = if self.stable_period_ns == 0 || period_diff > PERIOD_SWITCH_THRESHOLD_NS {
            if self.stable_period_ns != 0 {
                self.reset_window(submit_ns);
                self.calibrated = false;
                self.cal_windows = 0;
                self.draining = false;
                self.drain_best_wait_ns = i64::MAX;
                self.drain_stalled = 0;
                self.prev_lock = None;
                self.below_floor_streak = 0;
            }
            self.stable_period_ns = vsync.period_ns;
            self.floor_ns =
                DEFAULT_FLOOR_NS.min(vsync.period_ns * DEFAULT_FLOOR_MAX_NUM / FLOOR_DEN);
            vsync.period_ns
        } else if self.window.is_empty() && period_diff > PERIOD_CONVERGE_THRESHOLD_NS {
            self.stable_period_ns = vsync.period_ns;
            vsync.period_ns
        } else {
            self.stable_period_ns
        };

        self.last_frame_ns = submit_ns;
        let submit_phase = (submit_ns - vsync.anchor_ns).rem_euclid(period);
        let slack_ns = self.latch_offset_ns - submit_phase;
        self.window.push(slack_ns, period);

        let elapsed_ns = submit_ns.saturating_sub(self.last_report_ns);
        if elapsed_ns < REPORT_INTERVAL_NS {
            return None;
        }
        if self.window.len() < MIN_REPORT_FRAMES {
            if elapsed_ns >= MAX_REPORT_WINDOW_NS {
                self.reset_window(submit_ns);
            }
            return None;
        }

        let (q_sum, q_count, q_max) = (self.q_sum, self.q_count, self.q_max);
        self.q_sum = 0;
        self.q_count = 0;
        self.q_max = 0;
        self.last_report_ns = submit_ns;

        let mut report = self.window.report_over(MIN_REPORT_FRAMES, elapsed_ns)?;

        if q_count < MIN_QUEUE_SAMPLES {
            if !self.calibrated {
                return None;
            }
            report.lead_ns = i64::from(report.lead_ns).clamp(-period / 4, period / 2) as i32;
            self.reported = true;
            return Some(PhaseAction::Report(report));
        }

        // Little's Law: average decoded-frame occupancy inside NDL render buffer.
        let wait_ns =
            (i128::from(q_sum) * i128::from(self.frame_period_ns) / i128::from(q_count)) as i64;
        self.last_wait_ns = wait_ns;

        // If `wait_ns` jumped upward by > 55% of a refresh directly out of a `lock` window that
        // was steering later (`prev_lead > 0`), the stream crossed the hardware decode/latch cliff
        // right around `prev_wait` -> learn `floor_ns` directly from `prev_wait` and shift
        // `latch_offset_ns` by the exact same delta so calibration stays continuous.
        let max_floor = period * MAX_FLOOR_NUM / FLOOR_DEN;
        if let Some((prev_wait, prev_lead)) = self.prev_lock.take()
            && prev_lead > 0
            && prev_wait <= max_floor
            && wait_ns - prev_wait > period * 55 / 100
        {
            let step = period * FLOOR_STEP_NUM / FLOOR_DEN;
            let new_floor = prev_wait.clamp((self.floor_ns + step).min(max_floor), max_floor);
            let df = new_floor - self.floor_ns;
            if df != 0 {
                self.floor_ns = new_floor;
                self.latch_offset_ns = (self.latch_offset_ns - df).rem_euclid(period);
            }
            self.below_floor_streak = 0;
        } else if !self.draining && wait_ns + period * FLOOR_STEP_NUM / FLOOR_DEN < self.floor_ns {
            // Self-healing relaxation: if `raw wait` stays comfortably below `floor_ns` for
            // several consecutive windows without wrapping, pull `floor_ns` back down.
            self.below_floor_streak = self.below_floor_streak.saturating_add(1);
            if self.below_floor_streak >= FLOOR_RELAX_WINDOWS {
                let new_floor = ((self.floor_ns + wait_ns) / 2).max(0);
                let df = new_floor - self.floor_ns;
                if df != 0 {
                    self.floor_ns = new_floor;
                    self.latch_offset_ns = (self.latch_offset_ns - df).rem_euclid(period);
                }
                self.below_floor_streak = 0;
            }
        } else {
            self.below_floor_streak = 0;
        }

        let effective_wait_ns = (wait_ns - self.floor_ns).max(0);
        let max_wire_lead = period * MAX_LEAD_NUM / MAX_LEAD_DEN;
        let enter_drain = period * DRAIN_ENTER_NUM / DRAIN_DEN;
        let exit_drain = period * DRAIN_EXIT_NUM / DRAIN_DEN;

        // While paused after a drain stall, stay silent until `vdisp` wait naturally drops below
        // `exit_drain` (e.g. a loading screen or non-VSync cutscene ended). A broken constant
        // `render_buffer` never drops below `exit_drain`, so Phase Lock stays released forever.
        if self.stall_paused {
            if effective_wait_ns > exit_drain {
                return None;
            }
            self.stall_paused = false;
            self.calibrated = false;
            self.cal_windows = 0;
        }

        let should_drain = if self.draining {
            effective_wait_ns > exit_drain
        } else {
            effective_wait_ns > enter_drain
        };
        if should_drain {
            self.draining = true;
            self.last_draining = true;
            if effective_wait_ns + period / 20 < self.drain_best_wait_ns {
                self.drain_best_wait_ns = effective_wait_ns;
                self.drain_stalled = 0;
            } else if effective_wait_ns > enter_drain {
                self.drain_stalled = self.drain_stalled.saturating_add(1);
                if self.drain_stalled >= DRAIN_STALL_LIMIT {
                    self.draining = false;
                    self.drain_best_wait_ns = i64::MAX;
                    self.drain_stalled = 0;
                    self.stall_count = self.stall_count.saturating_add(1);
                    if self.stall_count > MAX_STALL_RECOVERIES {
                        self.disabled_unresponsive = true;
                    } else {
                        self.stall_paused = true;
                    }
                    return self.release();
                }
            }
            // Steer host to capture later at a moderate positive lead (`0.38 * P`) so backlog
            // drains smoothly without winding up extreme `trim_ns` momentum.
            report.lead_ns = max_wire_lead as i32;
            self.reported = true;
            return Some(PhaseAction::Report(report));
        }

        let exited_drain = self.draining;
        self.draining = false;
        self.last_draining = false;
        self.drain_best_wait_ns = i64::MAX;
        self.drain_stalled = 0;

        // `report_over` shifts 1:1 streams down by up to `spread/4` from the 10th percentile, so
        // the cluster center sits ~3/4 of `spread` above `report.lead_ns`.
        let est_center_mod =
            (i64::from(report.lead_ns) + i64::from(report.spread_ns) * 3 / 4).rem_euclid(period);
        let cal_err = wrap_half(effective_wait_ns - est_center_mod, period);

        let delta = if !self.calibrated {
            self.calibrated = true;
            self.cal_windows = 1;
            cal_err
        } else if exited_drain {
            self.cal_windows = 2;
            (cal_err / 2).clamp(-period / 4, period / 4)
        } else {
            self.cal_windows = self.cal_windows.saturating_add(1);
            if q_max == 0 && cal_err < 0 {
                // All queue probes saw 0: pull back from the VSync miss cliff promptly.
                (cal_err / 2).clamp(-period / 4, period / 4)
            } else if cal_err.abs() > CALIBRATION_DEADBAND_NS {
                let div = if self.cal_windows <= 4 { 2 } else { 8 };
                (cal_err / div).clamp(-period / 4, period / 4)
            } else {
                0
            }
        };

        if delta != 0 {
            self.latch_offset_ns = (self.latch_offset_ns + delta).rem_euclid(period);
        }

        // Exiting drain mode: emit one `Report::RELEASE` so the host discards any `trim_ns` /
        // `drift_ns` windup accumulated while draining, then start clean calibrated lock on the
        // very next window with `effective_wait_ns` safely inside `[0.35 * P, 0.55 * P]`.
        if exited_drain && self.reported {
            self.reported = false;
            return Some(PhaseAction::Release);
        }

        // Compute non-circular wire `lead_ns`:
        // - When `effective_wait_ns >= period / 2`, circular `wrap_half` would wrap positive slack
        //   negative and steer the host to capture *earlier* (building backlog).
        // - When `effective_wait_ns < period / 2`, cap `lead_ns` at `effective_wait_ns - spread/2`
        //   (allowing negative `lead_ns` down to `-P/4` when near the cliff!) so calibration lag
        //   can never over-report slack and push `vdisp` over the VSync cliff.
        let lead = if effective_wait_ns >= period / 2 {
            let est_low = effective_wait_ns - i64::from(report.spread_ns) * 3 / 4;
            est_low.clamp(period / 4, max_wire_lead)
        } else if q_max == 0 {
            // Every probe saw 0 -> right at the cliff; request an immediate pull earlier.
            -period / 8
        } else {
            let adjusted = wrap_half(i64::from(report.lead_ns) + delta, period);
            let min_lead = if effective_wait_ns >= period * 3 / 10 {
                0
            } else {
                -period / 4
            };
            let max_lead = (effective_wait_ns - i64::from(report.spread_ns) / 2)
                .clamp(-period / 4, max_wire_lead);
            adjusted.clamp(min_lead, max_lead.max(min_lead))
        };
        report.lead_ns = lead as i32;
        self.prev_lock = Some((wait_ns, report.lead_ns));
        self.reported = true;
        Some(PhaseAction::Report(report))
    }
}

fn wrap_half(value: i64, period: i64) -> i64 {
    let mut wrapped = value.rem_euclid(period);
    if wrapped > period / 2 {
        wrapped -= period;
    }
    wrapped
}

/// Shared state connecting the Wayland VSync thread, `NdlVideo::submit`, and the UI flush loop.
pub struct PhaseBridge {
    origin: Instant,
    clock: Mutex<Option<VsyncClock>>,
    tracker: Mutex<PhaseTracker>,
    pending: Mutex<Option<PhaseAction>>,
    active: AtomicBool,
    verbose: bool,
    logged_calibrated: AtomicBool,
    logged_unresponsive: AtomicBool,
}

impl PhaseBridge {
    pub fn new(config: PhaseConfig) -> Arc<Self> {
        let verbose = std::env::var_os("NIGHTJAR_PHASE_LOG").is_some();
        Arc::new(Self {
            origin: Instant::now(),
            clock: Mutex::new(None),
            tracker: Mutex::new(PhaseTracker::new(config.stream_fps)),
            pending: Mutex::new(None),
            active: AtomicBool::new(false),
            verbose,
            logged_calibrated: AtomicBool::new(false),
            logged_unresponsive: AtomicBool::new(false),
        })
    }

    pub fn now_ns(&self) -> i64 {
        self.origin.elapsed().as_nanos().min(i64::MAX as u128) as i64
    }

    pub fn is_polling_queue(&self) -> bool {
        self.active.load(Ordering::Relaxed)
    }

    pub fn update_clock(&self, clock: VsyncClock) {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = Some(clock);
    }

    pub fn latest_clock(&self) -> Option<VsyncClock> {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn push_queue(&self, depth: i32) {
        self.tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_queue(depth);
    }

    /// Called after each `NDL_DirectVideoPlay` succeeds. Enqueues any due report into the mailbox
    /// and returns `true` when the main thread should be woken to flush it.
    pub fn on_frame(&self) -> bool {
        if !self.active.load(Ordering::Relaxed) {
            return false;
        }
        let now = self.now_ns();
        let vsync = *self.clock.lock().unwrap_or_else(|p| p.into_inner());
        let mut tracker = self.tracker.lock().unwrap_or_else(|p| p.into_inner());
        let action = tracker.on_frame(now, vsync);
        let wait_ns = tracker.last_wait_ns();
        let draining = tracker.last_draining();
        let offset_ns = tracker.latch_offset_ns();
        let floor_ns = tracker.floor_ns();
        let calibrated = tracker.is_calibrated();
        let unresponsive = tracker.is_stalled();
        drop(tracker);

        let Some(action) = action else {
            return false;
        };

        #[cfg(target_os = "linux")]
        {
            if unresponsive && !self.logged_unresponsive.swap(true, Ordering::Relaxed) {
                crate::logf!(
                    "phase lock: render buffer stayed high (wait {:.2} ms); releasing",
                    wait_ns as f64 / 1_000_000.0
                );
            } else if calibrated && !self.logged_calibrated.swap(true, Ordering::Relaxed) {
                crate::logf!(
                    "phase lock: calibrated (wait {:.2} ms, offset {:.2} ms)",
                    wait_ns as f64 / 1_000_000.0,
                    offset_ns as f64 / 1_000_000.0
                );
            }
            if self.verbose {
                match action {
                    PhaseAction::Report(r) => crate::logf!(
                        "phase lock: {} lead={:.2}ms spread={:.2}ms period={:.3}ms wait={:.2}ms floor={:.2}ms offset={:.2}ms frames={}",
                        if draining { "drain" } else { "lock" },
                        f64::from(r.lead_ns) / 1_000_000.0,
                        f64::from(r.spread_ns) / 1_000_000.0,
                        f64::from(r.period_ns) / 1_000_000.0,
                        wait_ns as f64 / 1_000_000.0,
                        floor_ns as f64 / 1_000_000.0,
                        offset_ns as f64 / 1_000_000.0,
                        r.frames,
                    ),
                    PhaseAction::Release => crate::logf!(
                        "phase lock: release (wait={:.2}ms floor={:.2}ms offset={:.2}ms)",
                        wait_ns as f64 / 1_000_000.0,
                        floor_ns as f64 / 1_000_000.0,
                        offset_ns as f64 / 1_000_000.0,
                    ),
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (
            wait_ns,
            draining,
            offset_ns,
            floor_ns,
            calibrated,
            unresponsive,
        );

        *self.pending.lock().unwrap_or_else(|p| p.into_inner()) = Some(action);
        true
    }

    /// Takes the newest pending outbound [`PhaseAction`] for the UI thread to send on `Session`.
    pub fn take_action(&self) -> Option<PhaseAction> {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    /// Marks the bridge inactive and returns `true` if a final [`Report::RELEASE`] should be sent
    /// before tearing down the session.
    pub fn stop_and_needs_release(&self) -> bool {
        self.active.store(false, Ordering::Release);
        *self.pending.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.tracker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .release()
            .is_some()
    }
}

/// Active webOS Phase Lock driver (background Wayland VSync + render-buffer sampler).
#[cfg(target_os = "linux")]
pub struct PhaseDriver {
    bridge: Arc<PhaseBridge>,
    wayland: Mutex<Option<wayland::WaylandVsync>>,
}

#[cfg(target_os = "linux")]
impl PhaseDriver {
    pub fn start(
        config: PhaseConfig,
        on_queue_sample: impl Fn(i32, u64) + Send + Sync + 'static,
    ) -> Option<Self> {
        let bridge = PhaseBridge::new(config);
        let target_rate_x100 = if config.screen_rate_x100 > 0 {
            config.screen_rate_x100
        } else {
            config.stream_fps.saturating_mul(100)
        };
        let wayland = wayland::WaylandVsync::start(
            bridge.clone(),
            target_rate_x100,
            Arc::new(on_queue_sample),
        )?;
        bridge.active.store(true, Ordering::Release);
        Some(Self {
            bridge,
            wayland: Mutex::new(Some(wayland)),
        })
    }

    pub fn bridge(&self) -> &Arc<PhaseBridge> {
        &self.bridge
    }

    /// Stops the background Wayland VSync thread and returns `true` if a final [`Report::RELEASE`]
    /// must be sent to the host.
    pub fn stop(&self) -> bool {
        let release = self.bridge.stop_and_needs_release();
        if let Some(wl) = self
            .wayland
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            wl.stop();
        }
        release
    }
}

#[cfg(target_os = "linux")]
impl Drop for PhaseDriver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_protocol::phase_lock::PhaseLock;

    /// Minimal replica of Moonshine's `PhaseLock` (`moonshine/src/session/stream/control/phase_lock.rs`)
    /// so we verify convergence against both Rubylight and Moonshine hosts.
    #[derive(Default)]
    struct MoonshinePhaseLock {
        trim_ns: f64,
        base_ns: f64,
    }

    impl MoonshinePhaseLock {
        fn update(&mut self, report: &Report, rate_millihz: u32) -> Option<(f64, f64)> {
            const MARGIN_NS: f64 = 2_000_000.0;
            const PHASE_GAIN: f64 = 0.25;
            const RATE_GAIN: f64 = 0.25;
            const MAX_TRIM: f64 = 0.002;
            const MAX_MISMATCH: f64 = 0.02;

            let stream_ns = 1e12 / f64::from(rate_millihz);
            let period = f64::from(report.period_ns);
            let refreshes = (stream_ns / period).round().max(1.0);
            let base = refreshes * period;
            if (base - stream_ns).abs() > stream_ns * MAX_MISMATCH {
                return None;
            }
            if base != self.base_ns {
                self.base_ns = base;
                self.trim_ns = 0.0;
            }
            let target = MARGIN_NS
                .max(f64::from(report.spread_ns) / 4.0)
                .min(period / 3.0);
            let error = f64::from(report.lead_ns) - target;
            let shift = (error * PHASE_GAIN).clamp(-period / 8.0, period / 8.0);
            let frames = f64::from(report.frames) / refreshes;
            self.trim_ns = (self.trim_ns + shift * RATE_GAIN / frames.max(1.0))
                .clamp(-base * MAX_TRIM, base * MAX_TRIM);
            Some((base + self.trim_ns, shift))
        }
    }

    /// Simulates a TV with a hardware `vdisp` FIFO queue, constant decode latency, crystal drift,
    /// and stratified 15-phase `render_buffer` sampling over a period.
    struct SimTv {
        period_ns: i64,
        frame_period_ns: i64,
        /// Continuous host submit timestamp (advances monotonically by `interval + drift`).
        submit_ns: f64,
        /// Waiting time of the latest decoded frame in `vdisp` (in `[0, ∞)`):
        /// `B * period_ns + slack_ns` where `B` is whole-frame backlog.
        wait_ns: f64,
    }

    impl SimTv {
        fn new(
            anchor_ns: i64,
            period_ns: i64,
            frame_period_ns: i64,
            decode_ns: i64,
            vdisp_phase_ns: i64,
            initial_wait_ns: f64,
        ) -> Self {
            let latch = (vdisp_phase_ns - decode_ns).rem_euclid(period_ns);
            let initial_phase = (latch - (initial_wait_ns.round() as i64)).rem_euclid(period_ns);
            Self {
                period_ns,
                frame_period_ns,
                submit_ns: (anchor_ns + initial_phase) as f64,
                wait_ns: initial_wait_ns,
            }
        }

        /// Advances continuous physical time by one frame at `step_ns` (interval + crystal drift).
        fn step_frame(&mut self, step_ns: f64) -> i64 {
            self.submit_ns += step_ns;
            self.shift_wait(step_ns - self.frame_period_ns as f64);
            self.submit_ns.round() as i64
        }

        /// Applies a one-shot phase shift from the host (Moonshine `shift_ns`, positive = later).
        fn apply_shift(&mut self, shift_ns: f64) {
            self.submit_ns += shift_ns;
            self.shift_wait(shift_ns);
        }

        /// Advances `self.wait_ns` when the host delays frames by `delta_ns` (positive = later
        /// capture = smaller wait in `vdisp`). If wait crosses below 0 (missed VSync), it wraps to
        /// `period_ns + wait` (waiting for the next VSync).
        fn shift_wait(&mut self, host_later_ns: f64) {
            self.wait_ns -= host_later_ns;
            while self.wait_ns < 0.0 {
                self.wait_ns += self.period_ns as f64;
            }
        }
    }

    #[test]
    fn derive_video_period_matches_integer_multiples_only() {
        // 120 Hz panel with 60 Hz Wayland UI (within 333 ppm -> snaps to exact 120 Hz)
        assert_eq!(derive_video_period(16_666_800, 12_000), Some(8_333_333));
        // 119.88 Hz panel with 59.94 Hz Wayland UI -> snaps to exact 1000/1001 NTSC period
        assert_eq!(derive_video_period(16_683_333, 12_000), Some(8_341_666));
        // 60 Hz panel with 60 Hz Wayland UI
        assert_eq!(derive_video_period(16_666_667, 6_000), Some(16_666_666));
        // 120 Hz panel with 120 Hz Wayland UI
        assert_eq!(derive_video_period(8_333_333, 12_000), Some(8_333_333));
        // 100 Hz panel with 50 Hz Wayland UI
        assert_eq!(derive_video_period(20_000_000, 10_000), Some(10_000_000));
        // Non-standard 89.89 Hz panel (>333 ppm from 90 Hz) -> preserves measured period
        assert_eq!(derive_video_period(11_124_708, 9_000), Some(11_124_708));
        // 144 Hz panel with 60 Hz Wayland UI: non-integer ratio (2.4) -> rejected
        assert_eq!(derive_video_period(16_666_667, 14_400), None);
        // 59.94 Hz panel with 59.94 Hz UI (within 333 ppm of NTSC 1000/1001)
        assert_eq!(derive_video_period(16_683_333, 6_000), Some(16_683_332));
    }

    #[test]
    fn vsync_estimator_smooths_jitter_and_handles_gaps() {
        let mut est = VsyncEstimator::new(12_000);
        let ui_period = 16_668_000_i64; // +80 ppm slow crystal
        let mut last = None;
        // Run 5,000 ticks (~83 s) with realistic one-sided positive scheduling jitter including
        // periodic +4 ms spikes: anchor_ns must stay tightly locked to true hardware VSync without
        // ever disconnecting or poisoning ui_period_ns.
        for i in 0..5000_i64 {
            let spike = match i % 11 {
                0 => 4_000_000,
                5 => 1_800_000,
                _ => (i % 3) * 40_000,
            };
            let true_edge = 1_000_000_000 + i * ui_period;
            last = est.on_tick(true_edge + spike);
            if i >= 200 {
                let c = last.expect("must stay locked across 5000 ticks");
                let phase_err = wrap_half(c.anchor_ns - true_edge, ui_period).abs();
                assert!(
                    phase_err < 350_000,
                    "tick {i}: anchor drifted {phase_err} ns from true VSync (ui_period={})",
                    est.ui_period_ns()
                );
            }
        }
        let clock = last.expect("stabilized clock");
        assert_eq!(clock.period_ns, 8_333_333, "{clock:?}");
        assert!(
            (est.ui_period_ns() - ui_period).abs() < 2_000,
            "one-sided late spikes must not poison ui_period_ns: {}",
            est.ui_period_ns()
        );

        // A premature/back-to-back tick (< half a UI period) is ignored without resetting lock.
        assert!(est.on_tick(clock.updated_ns + 4_000_000).is_none());

        // A single skipped UI callback (2x ui_period) bridges cleanly without resetting.
        let bridged = est
            .on_tick(clock.updated_ns + 2 * ui_period)
            .expect("single skipped tick must stay locked");
        assert_eq!(bridged.period_ns, 8_333_333, "{bridged:?}");

        // A 1.2 s stall (> MAX_SKIPPED_TICKS) resets cleanly and re-acquires cleanly.
        assert!(est.on_tick(bridged.updated_ns + 1_200_000_000).is_none());
        let mut recovered = None;
        for i in 1..=50_i64 {
            recovered = est.on_tick(bridged.updated_ns + 1_200_000_000 + i * ui_period);
        }
        assert!(recovered.is_some());

        // Mid-startup scheduling-latency step (+2 ms from tick 22 onward), initial +4 ms burst on
        // ticks 0..8, plus a skipped tick must still acquire exact 120 Hz immediately.
        let mut est_step = VsyncEstimator::new(12_000);
        let mut acquired = None;
        let mut t_idx = 0_i64;
        for _ in 0..50 {
            t_idx += if t_idx == 10 { 2 } else { 1 }; // one skipped tick during startup
            let step = if t_idx < 8 {
                4_000_000
            } else if t_idx >= 22 {
                2_000_000
            } else {
                0
            };
            if let Some(c) = est_step.on_tick(5_000_000_000 + t_idx * 16_666_667 + step) {
                acquired = Some(c);
                break;
            }
        }
        let acquired =
            acquired.expect("must acquire despite startup burst, step, and skipped tick");
        assert_eq!(acquired.period_ns, 8_333_333, "{acquired:?}");
        assert_eq!(est_step.ui_period_ns(), 16_666_666);
    }

    #[test]
    fn closed_loop_moonshine_drains_backlog_and_locks_from_every_starting_state() {
        let period = 8_333_333_i64;
        for (initial_wait_ms, drift_ppm, hw_floor_ms) in [
            (16.0_f64, 50.0_f64, 4.5_f64), // 2-frame backlog + C1 4K120 4.5 ms decode floor
            (10.5_f64, -50.0_f64, 4.5_f64), // 1-frame backlog + C1 4K120 4.5 ms decode floor
            (6.5_f64, 25.0_f64, 2.3_f64),  // Lower 2.3 ms decode floor
            (0.4_f64, -25.0_f64, 0.0_f64), // Zero-floor TV starting right on the VSync cliff
        ] {
            let anchor_ns = 10_000_000_000_i64;
            let mut tracker = PhaseTracker::new(120);
            let mut host = MoonshinePhaseLock::default();
            let mut tv = SimTv::new(
                anchor_ns,
                period,
                period,
                4_100_000,
                4_850_000,
                initial_wait_ms * 1_000_000.0,
            );

            let mut host_interval = period as f64;
            let drift_per_frame = (period as f64) * drift_ppm * 1e-6;
            // Realistic ~75 ms control+pipeline RTT (9 frames at 120 fps) so drain-exit release
            // tests verify in-flight drain frames cannot overshoot 0 ms and wrap.
            let mut pending_action: Option<(usize, PhaseAction)> = None;

            // Run for 45 seconds (~5400 frames at 120 fps).
            for f in 0..5400 {
                if let Some((due, action)) = pending_action
                    && f >= due
                {
                    pending_action = None;
                    match action {
                        PhaseAction::Report(r) => {
                            let (interval, shift) = host.update(&r, 120_000).expect("120Hz fits");
                            host_interval = interval;
                            tv.apply_shift(shift);
                        }
                        PhaseAction::Release => {
                            host = MoonshinePhaseLock::default();
                            host_interval = period as f64;
                        }
                    }
                }
                if f % 4 == 2 {
                    // One stratified queue probe every 4 frames (~15 samples per 500 ms window).
                    // Hardware `render_buffer` counts `hw_floor_ms + true_slack`.
                    let stratum = ((f / 4) % 15) as i64;
                    let w = tv.wait_ns.max(0.0) + hw_floor_ms * 1_000_000.0;
                    let full = (w / tv.frame_period_ns as f64).floor() as i32;
                    let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                    let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                    tracker.push_queue(full + i32::from(pos < frac));
                }
                let jitter = ((f % 5) as i64 - 2) * 80_000; // ±160 µs arrival jitter
                let submit_ns = tv.step_frame(host_interval + drift_per_frame) + jitter;
                let vsync = VsyncClock {
                    anchor_ns,
                    period_ns: period,
                    updated_ns: submit_ns,
                };
                if let Some(action) = tracker.on_frame(submit_ns, Some(vsync)) {
                    pending_action = Some((f + 9, action));
                }
            }
            assert!(
                tv.wait_ns >= 1_000_000.0 && tv.wait_ns <= 4_500_000.0,
                "Moonshine failed to lock from wait={initial_wait_ms}ms drift={drift_ppm}ppm floor={hw_floor_ms}ms: final true slack={:.2}ms",
                tv.wait_ns / 1e6
            );
        }
    }

    #[test]
    fn closed_loop_rubylight_drains_backlog_and_locks_from_every_starting_state() {
        let period = 8_333_333_i64;
        for (initial_wait_ms, drift_ppm, hw_floor_ms) in [
            (15.5_f64, 40.0_f64, 4.5_f64),
            (10.0_f64, -40.0_f64, 4.5_f64),
            (6.2_f64, 20.0_f64, 0.0_f64),
            (0.4_f64, -20.0_f64, 1.7_f64),
        ] {
            let anchor_ns = 10_000_000_000_i64;
            let mut tracker = PhaseTracker::new(120);
            let mut host = PhaseLock::default();
            let mut tv = SimTv::new(
                anchor_ns,
                period,
                period,
                3_800_000,
                4_850_000,
                initial_wait_ms * 1_000_000.0,
            );

            let drift_per_frame = (period as f64) * drift_ppm * 1e-6;

            for f in 0..5400 {
                if f % 4 == 2 {
                    let stratum = ((f / 4) % 15) as i64;
                    let w = tv.wait_ns.max(0.0) + hw_floor_ms * 1_000_000.0;
                    let full = (w / tv.frame_period_ns as f64).floor() as i32;
                    let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                    let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                    tracker.push_queue(full + i32::from(pos < frac));
                }
                let interval = host.next_interval_ns(period) as f64;
                let jitter = ((f % 5) as i64 - 2) * 80_000;
                let submit_ns = tv.step_frame(interval + drift_per_frame) + jitter;
                let vsync = VsyncClock {
                    anchor_ns,
                    period_ns: period,
                    updated_ns: submit_ns,
                };
                match tracker.on_frame(submit_ns, Some(vsync)) {
                    Some(PhaseAction::Report(r)) => {
                        assert!(
                            Report::decode(&r.encode()).is_some(),
                            "wire report must decode cleanly: {r:?}"
                        );
                        host.on_report(&r);
                    }
                    Some(PhaseAction::Release) => {
                        host.reset();
                    }
                    None => {}
                }
            }
            assert!(
                tv.wait_ns >= 800_000.0 && tv.wait_ns <= 4_200_000.0,
                "Rubylight failed to lock from wait={initial_wait_ms}ms drift={drift_ppm}ppm floor={hw_floor_ms}ms: final true slack={:.2}ms",
                tv.wait_ns / 1e6
            );
        }
    }

    #[test]
    fn closed_loop_60fps_on_120hz_panel_locks_cleanly() {
        let display_period = 8_333_333_i64;
        let frame_period = 16_666_667_i64;
        let anchor_ns = 10_000_000_000_i64;
        let mut tracker = PhaseTracker::new(60);
        let mut host = MoonshinePhaseLock::default();
        let mut tv = SimTv::new(
            anchor_ns,
            display_period,
            frame_period,
            4_000_000,
            4_850_000,
            11_000_000.0, // > 1 refresh backlog
        );

        let mut host_interval = frame_period as f64;

        for f in 0..2400 {
            if f % 2 == 1 {
                let stratum = ((f / 2) % 15) as i64;
                let w = tv.wait_ns.max(0.0) + 1_700_000.0;
                let full = (w / tv.frame_period_ns as f64).floor() as i32;
                let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                tracker.push_queue(full + i32::from(pos < frac));
            }
            let submit_ns = tv.step_frame(host_interval);
            let vsync = VsyncClock {
                anchor_ns,
                period_ns: display_period,
                updated_ns: submit_ns,
            };
            match tracker.on_frame(submit_ns, Some(vsync)) {
                Some(PhaseAction::Report(r)) => {
                    let (interval, shift) = host.update(&r, 60_000).expect("60fps on 120Hz fits");
                    host_interval = interval;
                    tv.apply_shift(shift);
                }
                Some(PhaseAction::Release) => {
                    host = MoonshinePhaseLock::default();
                    host_interval = frame_period as f64;
                }
                None => {}
            }
        }
        assert!(
            tv.wait_ns >= 1_000_000.0 && tv.wait_ns <= 4_200_000.0,
            "60fps on 120Hz final wait={:.2}ms",
            tv.wait_ns / 1e6
        );
    }

    #[test]
    fn stale_vsync_and_unresponsive_queue_emit_release() {
        let period = 8_333_333_i64;
        let mut tracker = PhaseTracker::new(120);
        let anchor = 1_000_000_000_i64;
        let mut t = anchor;
        let mut released = false;

        // Constant q = 2 forever: should drain for DRAIN_STALL_LIMIT windows, then release and
        // stay silent forever while wait remains high.
        let mut post_release_reports = 0;
        for _ in 0..30 {
            for f in 0..60 {
                if f == 30 {
                    for _ in 0..10 {
                        tracker.push_queue(2);
                    }
                }
                t += period;
                let vsync = VsyncClock {
                    anchor_ns: anchor,
                    period_ns: period,
                    updated_ns: t,
                };
                match tracker.on_frame(t, Some(vsync)) {
                    Some(PhaseAction::Release) => released = true,
                    Some(PhaseAction::Report(_)) if released => post_release_reports += 1,
                    _ => {}
                }
            }
        }
        assert!(released, "must release when render buffer never drains");
        assert_eq!(
            post_release_reports, 0,
            "must stay silent while queue stays stuck"
        );
        assert!(!tracker.is_reported());

        // Fresh tracker: send one report, then let VSync go stale -> must emit Release once.
        let mut tracker = PhaseTracker::new(120);
        let mut t = anchor;
        let mut sent = false;
        for f in 0..65 {
            if f == 30 {
                for _ in 0..10 {
                    tracker.push_queue(0);
                }
            }
            t += period;
            let vsync = VsyncClock {
                anchor_ns: anchor,
                period_ns: period,
                updated_ns: t,
            };
            if matches!(
                tracker.on_frame(t, Some(vsync)),
                Some(PhaseAction::Report(_))
            ) {
                sent = true;
            }
        }
        assert!(sent);
        let stale = VsyncClock {
            anchor_ns: anchor,
            period_ns: period,
            updated_ns: t,
        };
        assert_eq!(
            tracker.on_frame(t + VSYNC_STALE_NS + 1_000_000, Some(stale)),
            Some(PhaseAction::Release)
        );
        // Second stale frame does not re-emit Release.
        assert_eq!(
            tracker.on_frame(t + VSYNC_STALE_NS + 2_000_000, Some(stale)),
            None
        );
    }
}
