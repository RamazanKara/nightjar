//! Display VSync phase lock (`0x5530`) for LG webOS TVs.
//!
//! LG webOS TVs present NDL DirectMedia video on a closed hardware video plane (`vdisp`) that
//! does not expose per-frame presentation timestamps. On the LG C1 the Wayland compositor's
//! 60 Hz UI frame callback tracked the 120 Hz video plane. Require a reported SoC output rate,
//! matching callback cadence and fresh decoder samples before steering the host.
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
/// Maximum age of the latest successful `NDL_DirectVideoGetRenderBufferLength()` sample before
/// treating the render-buffer queue source as lost.
pub const QUEUE_STALE_NS: i64 = 500_000_000;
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
    /// SDL refresh hint × 100, or 0 if unavailable. Needs independent SoC confirmation.
    pub screen_rate_x100: u32,
}

/// The stream must fit a whole number of refreshes. An integer stream request
/// also fits its 1000/1001 display mode (60 fps on a 59.94 or 119.88 Hz TV).
fn fits_panel(fps: u32, rate: u32) -> bool {
    if fps == 0 || !is_valid_panel_rate(rate) {
        return false;
    }
    let stream = u64::from(fps) * 100;
    let rate = u64::from(rate);
    let multiple = (rate + stream / 2) / stream;
    let nominal = stream * multiple;
    multiple > 0 && (rate == nominal || (rate * 1001).abs_diff(nominal * 1000) <= 501)
}

pub fn is_valid_panel_rate(screen_rate_x100: u32) -> bool {
    if screen_rate_x100 == 0 {
        return false;
    }
    let nominal_ns = 100_000_000_000_i64 / i64::from(screen_rate_x100);
    (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&nominal_ns)
}

/// Result of feeding one Wayland `wl_callback.done` arrival into [`VsyncEstimator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickOutcome {
    /// Still collecting startup baseline ticks (no clock ready yet).
    Acquiring,
    /// Locked and updated the display VSync clock.
    Locked(VsyncClock),
    /// Single premature wakeup ignored while staying locked.
    Ignored,
    /// Previously locked, then lost lock due to a prolonged gap, compositor rate change, or
    /// incompatible refresh ratio; callers must clear any published clock.
    Lost,
}

impl TickOutcome {
    #[cfg(test)]
    pub fn clock(self) -> Option<VsyncClock> {
        match self {
            Self::Locked(c) => Some(c),
            Self::Acquiring | Self::Ignored | Self::Lost => None,
        }
    }
}

/// Derives the video-plane refresh period from the Wayland UI frame-callback period when the UI
/// rate is an integer divisor `1..=4` of the target display rate (within 0.25% tolerance).
///
/// For example, an LG OLED with a 120 Hz panel (`target_rate_x100 = 12000`) and a 60 Hz UI plane
/// (`ui_period_ns ≈ 16_666_667`) yields `k = 2` and `period_ns = 8_333_333`.
/// When the measured period lies within 455 ppm of the exact nominal or broadcast `1000/1001`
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
        if diff <= ui_period_ns / 400 {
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
    /// Sliding timestamp ring used while locked to detect genuine compositor refresh-rate
    /// switches (via circular phase spread modulo `ui_period_ns`) without false-triggering on
    /// skipped callbacks, scheduling stalls, catch-up bursts, or lower-envelope wakeup offset.
    recent_stamps: [i64; Self::RATE_RING],
    /// Consecutive locked ticks whose circular phase spread exceeds [`Self::RATE_ARC_MAX_NUM`] /
    /// [`Self::RATE_ARC_MAX_DEN`] of `ui_period_ns`; hitting [`Self::RATE_CHANGE_STREAK`] drops
    /// lock to re-acquire cleanly.
    rate_mismatch_streak: u8,
}

impl VsyncEstimator {
    /// Startup timestamps collected (~750 ms at 60 Hz); chords are computed over the calmer tail
    /// `INIT_SKIP..INIT_STAMPS` so stream-startup burst latency cannot bias `ui_period_ns`.
    const INIT_STAMPS: usize = 46;
    const INIT_SKIP: usize = 10;
    const CHORD_SPAN: usize = 10;
    /// Locked-state sliding ring for rate-change detection. Measuring the tightest circular arc
    /// covering [`Self::RATE_ARC_COVER`] of the last [`Self::RATE_RING`] ticks modulo
    /// `ui_period_ns` is invariant to skipped refreshes (which add an integer multiple of
    /// `ui_period_ns`) and unaffected by short compositor stall + catch-up bursts, while any
    /// genuine non-subharmonic rate switch spreads phases across >= 50% of the circle.
    const RATE_RING: usize = 20;
    const RATE_ARC_COVER: usize = 15; // 75% of RATE_RING
    const RATE_ARC_MAX_NUM: i64 = 7; // 35% of ui_period_ns
    const RATE_ARC_MAX_DEN: i64 = 20;
    /// Tighter startup phase-spread cap (25% of period) so a sliding startup window waits until
    /// an initial compositor burst settles before locking.
    const STARTUP_ARC_MAX_NUM: i64 = 1;
    const STARTUP_ARC_MAX_DEN: i64 = 4;
    /// Startup frequency margin (±0.20%, inside `derive_video_period`'s ±0.25% acceptance window)
    /// so a settling sliding window never locks on the rejection cliff edge.
    const STARTUP_MARGIN_DEN: i64 = 500;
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
    /// Consecutive locked ticks with too wide a phase spread before concluding the compositor
    /// switched refresh rate and dropping lock.
    const RATE_CHANGE_STREAK: u8 = 4;

    pub fn new(target_rate_x100: u32) -> Self {
        Self {
            target_rate_x100,
            init_stamps: [0; Self::INIT_STAMPS],
            init_len: 0,
            ui_period_ns: 0,
            anchor_ns: 0,
            locked_ticks: 0,
            late_streak: 0,
            recent_stamps: [0; Self::RATE_RING],
            rate_mismatch_streak: 0,
        }
    }

    fn reset_startup(&mut self, now_ns: i64) {
        self.init_stamps[0] = now_ns;
        self.init_len = 1;
        self.ui_period_ns = 0;
        self.anchor_ns = now_ns;
        self.locked_ticks = 0;
        self.late_streak = 0;
        self.recent_stamps = [0; Self::RATE_RING];
        self.rate_mismatch_streak = 0;
    }

    /// Returns the shortest circular arc on `[0, period)` containing at least
    /// [`Self::RATE_ARC_COVER`] of `stamps` modulo `period`.
    fn min_covering_arc(stamps: &[i64; Self::RATE_RING], period: i64) -> i64 {
        let base = stamps[0];
        let mut phases = [0_i64; Self::RATE_RING];
        for (slot, &stamp) in phases.iter_mut().zip(stamps.iter()) {
            *slot = (stamp - base).rem_euclid(period);
        }
        phases.sort_unstable();
        let span = Self::RATE_ARC_COVER - 1;
        let mut min_arc = period;
        for i in 0..Self::RATE_RING {
            let j = i + span;
            let arc = if j < Self::RATE_RING {
                phases[j] - phases[i]
            } else {
                phases[j - Self::RATE_RING] + period - phases[i]
            };
            if arc < min_arc {
                min_arc = arc;
            }
        }
        min_arc
    }

    /// Pushes `now_ns` into the locked sliding ring and returns `true` when the circular phase
    /// spread modulo `ui_period_ns` exceeds 35% of a period for [`Self::RATE_CHANGE_STREAK`]
    /// consecutive ticks (indicating a genuine compositor cadence switch, not skipped callbacks
    /// or compositor stall + catch-up bursts).
    fn record_recent_and_check_rate(&mut self, now_ns: i64) -> bool {
        if now_ns <= self.recent_stamps[Self::RATE_RING - 1] {
            self.rate_mismatch_streak = self.rate_mismatch_streak.saturating_add(1);
            return self.rate_mismatch_streak >= Self::RATE_CHANGE_STREAK;
        }
        self.recent_stamps.copy_within(1.., 0);
        self.recent_stamps[Self::RATE_RING - 1] = now_ns;

        let min_arc = Self::min_covering_arc(&self.recent_stamps, self.ui_period_ns);
        if min_arc * Self::RATE_ARC_MAX_DEN > self.ui_period_ns * Self::RATE_ARC_MAX_NUM {
            self.rate_mismatch_streak = self.rate_mismatch_streak.saturating_add(1);
            self.rate_mismatch_streak >= Self::RATE_CHANGE_STREAK
        } else {
            self.rate_mismatch_streak = 0;
            false
        }
    }

    /// Records one `wl_callback.done` arrival timestamp (`now_ns`) and returns a [`TickOutcome`].
    pub fn on_tick(&mut self, now_ns: i64) -> TickOutcome {
        if self.init_len == 0 && self.ui_period_ns == 0 {
            self.reset_startup(now_ns);
            return TickOutcome::Acquiring;
        }

        // Startup phase: maintain a sliding window of `INIT_STAMPS` plausible ticks and take the
        // median chord over the calmer tail so a startup burst slides out quickly instead of
        // discarding all collected ticks.
        if self.ui_period_ns == 0 {
            let prev = self.init_stamps[self.init_len - 1];
            let dt = now_ns - prev;
            if dt <= 0 || dt > Self::MAX_UI_PERIOD_NS * 2 {
                self.reset_startup(now_ns);
                return TickOutcome::Acquiring;
            }
            if dt < Self::MIN_UI_PERIOD_NS {
                return TickOutcome::Acquiring;
            }
            if self.init_len < Self::INIT_STAMPS {
                self.init_stamps[self.init_len] = now_ns;
                self.init_len += 1;
            } else {
                self.init_stamps.copy_within(1.., 0);
                self.init_stamps[Self::INIT_STAMPS - 1] = now_ns;
            }
            if self.init_len < Self::INIT_STAMPS {
                return TickOutcome::Acquiring;
            }

            let mut dts = [0_i64; Self::INIT_STAMPS - 1];
            for (i, slot) in dts.iter_mut().enumerate() {
                *slot = self.init_stamps[i + 1] - self.init_stamps[i];
            }
            let mut sorted_dts = dts;
            sorted_dts.sort_unstable();
            let med_dt = sorted_dts[sorted_dts.len() / 2];
            if !(Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&med_dt) {
                return TickOutcome::Acquiring;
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
                return TickOutcome::Acquiring;
            }
            chords[..valid].sort_unstable();
            let measured = chords[valid / 2];

            // Require `measured` to match `target_rate_x100` by an integer factor `1..=4` with a
            // small margin inside `derive_video_period`'s acceptance band and a settled tail arc,
            // sliding the window forward until startup noise clears.
            let Some(period_ns) = derive_video_period(measured, self.target_rate_x100) else {
                return TickOutcome::Acquiring;
            };
            let nominal_ns = 100_000_000_000_i64 / i64::from(self.target_rate_x100);
            let k = ((measured + period_ns / 2) / period_ns).clamp(1, 4);
            if (measured - nominal_ns * k).abs() * Self::STARTUP_MARGIN_DEN > measured {
                return TickOutcome::Acquiring;
            }
            let tail: &[i64; Self::RATE_RING] = self.init_stamps
                [Self::INIT_STAMPS - Self::RATE_RING..]
                .try_into()
                .expect("tail length matches RATE_RING");
            if Self::min_covering_arc(tail, measured) * Self::STARTUP_ARC_MAX_DEN
                > measured * Self::STARTUP_ARC_MAX_NUM
            {
                return TickOutcome::Acquiring;
            }
            let seeded = k * period_ns;
            self.ui_period_ns = if (measured - seeded).abs() * 1000 <= seeded {
                seeded
            } else {
                measured
            };
            self.late_streak = 0;
            self.recent_stamps.copy_from_slice(tail);
            self.rate_mismatch_streak = 0;

            // Anchor on the lower envelope across the calmer startup tail: scheduling latency is
            // strictly >= 0, so the minimum residual `(t_i - idx_i * ui_period_ns)` tracks true VSync.
            let mut min_base = i64::MAX;
            for (&stamp, &tick) in self.init_stamps[Self::INIT_SKIP..]
                .iter()
                .zip(idx[Self::INIT_SKIP..].iter())
            {
                let base = stamp - tick * self.ui_period_ns;
                if base < min_base {
                    min_base = base;
                }
            }
            self.anchor_ns = min_base + idx[Self::INIT_STAMPS - 1] * self.ui_period_ns;
            return TickOutcome::Locked(VsyncClock {
                anchor_ns: self.anchor_ns,
                period_ns,
                updated_ns: now_ns,
            });
        }

        // Locked lower-envelope 2nd-order PLL: bridges occasional skipped callbacks (`n in 1..=60`)
        // and ignores 1–2 tick late scheduling spikes without corrupting `ui_period_ns`, while
        // dropping lock (`TickOutcome::Lost`) on prolonged gaps or genuine compositor rate shifts.
        let elapsed = now_ns - self.anchor_ns;
        if elapsed <= 0 {
            if self.record_recent_and_check_rate(now_ns) {
                self.reset_startup(now_ns);
                return TickOutcome::Lost;
            }
            return TickOutcome::Ignored;
        }
        let n = (elapsed + self.ui_period_ns / 2) / self.ui_period_ns;
        if n > Self::MAX_SKIPPED_TICKS {
            // Prolonged pause (>1 s): drop lock and re-acquire startup baseline cleanly.
            self.reset_startup(now_ns);
            return TickOutcome::Lost;
        }
        if self.record_recent_and_check_rate(now_ns) {
            // A sustained wide phase spread means the compositor switched refresh rate
            // (e.g. 60 ↔ 50 Hz or 60 ↔ 120 Hz): drop lock cleanly and re-acquire.
            self.reset_startup(now_ns);
            return TickOutcome::Lost;
        }
        if n == 0 {
            // Premature/back-to-back wakeup (< half a UI period after anchor): isolated glitches
            // are ignored, while a sustained faster cadence (e.g. 60 -> 120 Hz) is caught above.
            return TickOutcome::Ignored;
        }
        let predicted = self.anchor_ns + n * self.ui_period_ns;
        let err = now_ns - predicted;
        self.locked_ticks = self.locked_ticks.saturating_add(1);
        // Let phase follow a change in scheduling latency without mistaking
        // repeated ±500 µs wakeup errors for a different panel frequency.
        let freq_div = if self.locked_ticks <= Self::FAST_LOCK_TICKS {
            256
        } else {
            1024
        };
        if err.abs() <= Self::CLEAN_LATE_ERR_NS {
            // Clean wakeup within ±500 µs: symmetric 2nd-order PLL tracks exact crystal rate
            // without asymmetric frequency bias.
            self.late_streak = 0;
            self.anchor_ns = predicted + err / 8;
            let df = (err / (n * freq_div)).clamp(-100, 100);
            let next_period = self.ui_period_ns + df;
            if (Self::MIN_UI_PERIOD_NS..=Self::MAX_UI_PERIOD_NS).contains(&next_period) {
                self.ui_period_ns = next_period;
            }
        } else if err < -(self.ui_period_ns / 3) {
            // Isolated backward phase jump (rare compositor re-anchor): follow phase.
            self.anchor_ns = now_ns;
            self.late_streak = 0;
        } else if err < 0 {
            // Significantly earlier than predicted (>500 µs): pull phase toward lower envelope.
            self.anchor_ns = predicted + err / 2;
            self.late_streak = 0;
        } else {
            // Positive error > 500 µs: ignore 1–2 tick preemption spikes, then gently pull back on
            // a 3+ tick late streak so `anchor_ns` tracks shifts without ever dropping lock on
            // steady-rate scheduling jitter.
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

        let Some(period_ns) = derive_video_period(self.ui_period_ns, self.target_rate_x100) else {
            self.reset_startup(now_ns);
            return TickOutcome::Lost;
        };
        TickOutcome::Locked(VsyncClock {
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
    /// Timestamp of the latest successful `NDL_DirectVideoGetRenderBufferLength()` sample, used
    /// to expire the queue source independently of VSync callbacks and video frames.
    last_queue_ns: Option<i64>,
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
            last_queue_ns: None,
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

    /// Records one stratified `NDL_DirectVideoGetRenderBufferLength()` sample at `now_ns`.
    pub fn push_queue(&mut self, now_ns: i64, depth: i32) {
        let d = depth.max(0);
        self.q_sum = self.q_sum.saturating_add(d as u64);
        self.q_count = self.q_count.saturating_add(1);
        self.q_max = self.q_max.max(d);
        self.last_queue_ns = Some(now_ns);
    }

    fn reset_window(&mut self, now_ns: i64) {
        self.window = SlackWindow::default();
        self.q_sum = 0;
        self.q_count = 0;
        self.q_max = 0;
        self.last_report_ns = now_ns;
    }

    /// Clears calibration, drain, and in-flight window state so reporting requires fresh
    /// calibration once both sources are healthy again.
    fn invalidate_calibration(&mut self) {
        self.window = SlackWindow::default();
        self.q_sum = 0;
        self.q_count = 0;
        self.q_max = 0;
        self.last_frame_ns = 0;
        self.last_report_ns = 0;
        self.calibrated = false;
        self.cal_windows = 0;
        self.latch_offset_ns = 0;
        self.draining = false;
        self.last_draining = false;
        self.drain_best_wait_ns = i64::MAX;
        self.drain_stalled = 0;
        self.prev_lock = None;
        self.below_floor_streak = 0;
        if self.stable_period_ns > 0 {
            self.floor_ns =
                DEFAULT_FLOOR_NS.min(self.stable_period_ns * DEFAULT_FLOOR_MAX_NUM / FLOOR_DEN);
        }
    }

    /// Releases the host if any report was previously sent and invalidates calibration so a future
    /// lock must recalibrate from fresh samples.
    pub fn release(&mut self) -> Option<PhaseAction> {
        self.invalidate_calibration();
        if self.reported {
            self.reported = false;
            Some(PhaseAction::Release)
        } else {
            None
        }
    }

    fn fresh_vsync(now_ns: i64, vsync: Option<VsyncClock>) -> Option<VsyncClock> {
        vsync.filter(|v| {
            now_ns >= v.updated_ns
                && now_ns - v.updated_ns <= VSYNC_STALE_NS
                && (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&v.period_ns)
        })
    }

    pub fn is_queue_fresh(&self, now_ns: i64) -> bool {
        self.last_queue_ns
            .is_some_and(|t| now_ns >= t && now_ns - t <= QUEUE_STALE_NS)
    }

    /// Expires VSync and render-buffer queue sources independently without waiting for another
    /// submitted picture, emitting a single [`PhaseAction::Release`] on loss even during a video
    /// pause and requiring fresh calibration before reporting again.
    pub fn check_health(&mut self, now_ns: i64, vsync: Option<VsyncClock>) -> Option<PhaseAction> {
        if self.disabled_unresponsive {
            return None;
        }
        if self.last_frame_ns != 0 && now_ns - self.last_frame_ns > VSYNC_STALE_NS {
            return self.release();
        }
        let vsync_ok = Self::fresh_vsync(now_ns, vsync).is_some();
        if !vsync_ok {
            if self.calibrated || self.reported || !self.window.is_empty() {
                return self.release();
            }
            return None;
        }
        if !self.is_queue_fresh(now_ns)
            && (self.calibrated || self.reported || self.last_queue_ns.is_some())
        {
            self.last_queue_ns = None;
            return self.release();
        }
        None
    }

    /// Called when the background queue sampler stops unexpectedly: clears queue freshness,
    /// invalidates calibration, and emits a single release if previously reported.
    #[cfg(target_os = "linux")]
    pub fn on_queue_source_lost(&mut self) -> Option<PhaseAction> {
        self.last_queue_ns = None;
        if self.calibrated || self.reported || !self.window.is_empty() {
            self.release()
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
        let Some(vsync) = Self::fresh_vsync(submit_ns, vsync) else {
            return self.release();
        };
        if (self.calibrated || self.reported) && !self.is_queue_fresh(submit_ns) {
            self.last_queue_ns = None;
            return self.release();
        }

        if self.last_frame_ns != 0 && submit_ns - self.last_frame_ns > VSYNC_STALE_NS {
            return self.release();
        }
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
        let period = if self.stable_period_ns == 0 {
            self.stable_period_ns = vsync.period_ns;
            self.floor_ns =
                DEFAULT_FLOOR_NS.min(vsync.period_ns * DEFAULT_FLOOR_MAX_NUM / FLOOR_DEN);
            vsync.period_ns
        } else if period_diff > PERIOD_SWITCH_THRESHOLD_NS {
            self.stable_period_ns = vsync.period_ns;
            let action = self.release();
            self.floor_ns =
                DEFAULT_FLOOR_NS.min(vsync.period_ns * DEFAULT_FLOOR_MAX_NUM / FLOOR_DEN);
            if action.is_some() {
                return action;
            }
            self.reset_window(submit_ns);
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

        if q_count < MIN_QUEUE_SAMPLES || !self.is_queue_fresh(submit_ns) {
            // Never emit corrections without fresh render-buffer queue evidence: invalidate
            // calibration and emit a single Release if we had previously reported.
            if !self.is_queue_fresh(submit_ns) {
                self.last_queue_ns = None;
            }
            return self.release();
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

/// What the log last said about the lock. It gets a line for each change, which
/// [`MAX_STALL_RECOVERIES`] keeps few.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    Nothing,
    Calibrated,
    Released,
}

impl Said {
    /// What to say now, or `None` while the last line still holds.
    fn next(self, stalled: bool, calibrated: bool) -> Option<Self> {
        let now = match (stalled, calibrated) {
            (true, _) => Self::Released,
            (false, true) => Self::Calibrated,
            (false, false) => return None,
        };
        (now != self).then_some(now)
    }
}

struct BridgeState {
    tracker: PhaseTracker,
    /// Queued `Report::RELEASE` preserved until successfully sent or consumed by stop; never
    /// overwritten by a subsequent `Report`.
    pending_release: bool,
    pending_report: Option<Report>,
    stopped: bool,
    said: Said,
}

impl BridgeState {
    fn enqueue(&mut self, action: PhaseAction) -> bool {
        if self.stopped {
            return false;
        }
        match action {
            PhaseAction::Release => {
                self.pending_report = None;
                let newly_queued = !self.pending_release;
                self.pending_release = true;
                newly_queued
            }
            PhaseAction::Report(report) => {
                self.pending_report = Some(report);
                true
            }
        }
    }

    fn pop_next(&mut self) -> Option<PhaseAction> {
        if self.pending_release {
            self.pending_release = false;
            return Some(PhaseAction::Release);
        }
        self.pending_report.take().map(PhaseAction::Report)
    }
}

/// Shared state connecting the Wayland VSync thread, `NdlVideo::submit`, and the UI flush loop.
pub struct PhaseBridge {
    origin: Instant,
    clock: Mutex<Option<VsyncClock>>,
    state: Mutex<BridgeState>,
    /// Serialize sends with teardown, without holding the frame sampler's lock.
    /// True only after a correction was accepted by the control session.
    sent: Mutex<bool>,
    /// True while the background driver is alive and accepting frame timestamps.
    active: AtomicBool,
    /// True only while `ndl-qpoll` is actively sampling fresh queue depths against a fresh VSync
    /// clock. Whenever false, `NdlVideo::submit` runs baseline ~4 Hz render-buffer polling.
    polling_queue: AtomicBool,
    on_wake: Arc<dyn Fn() + Send + Sync>,
    #[cfg(target_os = "linux")]
    verbose: bool,
}

impl PhaseBridge {
    #[cfg(test)]
    pub fn new(config: PhaseConfig) -> Arc<Self> {
        Self::new_with_wake(config, Arc::new(|| {}))
    }

    pub fn new_with_wake(config: PhaseConfig, on_wake: Arc<dyn Fn() + Send + Sync>) -> Arc<Self> {
        #[cfg(target_os = "linux")]
        let verbose = std::env::var_os("NIGHTJAR_PHASE_LOG").is_some();
        Arc::new(Self {
            origin: Instant::now(),
            clock: Mutex::new(None),
            sent: Mutex::new(false),
            state: Mutex::new(BridgeState {
                tracker: PhaseTracker::new(config.stream_fps),
                pending_release: false,
                pending_report: None,
                stopped: false,
                said: Said::Nothing,
            }),
            active: AtomicBool::new(false),
            polling_queue: AtomicBool::new(false),
            on_wake,
            #[cfg(target_os = "linux")]
            verbose,
        })
    }

    pub fn now_ns(&self) -> i64 {
        self.origin.elapsed().as_nanos().min(i64::MAX as u128) as i64
    }

    pub fn is_polling_queue(&self) -> bool {
        self.polling_queue.load(Ordering::Acquire)
    }

    pub fn set_polling_queue(&self, polling: bool) {
        let next = polling && self.active.load(Ordering::Acquire);
        self.polling_queue.store(next, Ordering::Release);
    }

    pub fn update_clock(&self, clock: VsyncClock) {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = Some(clock);
    }

    /// Returns the VSync clock only when it is still fresh at `now_ns`, clearing and returning
    /// `None` once expired so callers never read a stale clock indefinitely.
    pub fn fresh_clock(&self, now_ns: i64) -> Option<VsyncClock> {
        let mut guard = self.clock.lock().unwrap_or_else(|p| p.into_inner());
        let clock = (*guard)?;
        if now_ns < clock.updated_ns
            || now_ns - clock.updated_ns > VSYNC_STALE_NS
            || !(MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&clock.period_ns)
        {
            *guard = None;
            return None;
        }
        Some(clock)
    }

    /// Clears the cached VSync clock (e.g. on PLL lock loss or rate mismatch), resumes baseline
    /// polling, and emits a single release if previously reported.
    #[cfg(target_os = "linux")]
    pub fn clear_clock(&self) {
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.polling_queue.store(false, Ordering::Release);
        self.check_health();
    }

    /// Called when the `wl-vsync` thread exits (connect failure, handshake timeout, hangup, or
    /// shutdown): deactivates the bridge, clears the clock, resumes baseline polling, and queues
    /// a single release if previously reported.
    #[cfg(target_os = "linux")]
    pub fn on_vsync_stopped(&self) {
        self.active.store(false, Ordering::Release);
        self.polling_queue.store(false, Ordering::Release);
        *self.clock.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.check_health();
    }

    /// Called when the `ndl-qpoll` thread exits: resumes baseline polling, invalidates
    /// calibration, and queues a single release if previously reported.
    #[cfg(target_os = "linux")]
    pub fn on_qpoll_stopped(&self) {
        self.polling_queue.store(false, Ordering::Release);
        let wake = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.stopped {
                false
            } else if let Some(action) = state.tracker.on_queue_source_lost() {
                state.enqueue(action)
            } else {
                false
            }
        };
        if wake {
            (self.on_wake)();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn push_queue(&self, depth: i32) {
        let now = self.now_ns();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.stopped {
            state.tracker.push_queue(now, depth);
        }
    }

    /// Expires VSync and render-buffer sources independently at the current time, resuming
    /// baseline polling and queueing a single `Release` even when video frames have paused.
    pub fn check_health(&self) -> bool {
        let now = self.now_ns();
        self.check_health_at(now)
    }

    fn check_health_at(&self, now_ns: i64) -> bool {
        let vsync = self.fresh_clock(now_ns);
        let wake = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.stopped {
                return false;
            }
            if vsync.is_none() || !state.tracker.is_queue_fresh(now_ns) {
                self.polling_queue.store(false, Ordering::Release);
            }
            if let Some(action) = state.tracker.check_health(now_ns, vsync) {
                state.enqueue(action)
            } else {
                false
            }
        };
        if wake {
            (self.on_wake)();
        }
        wake
    }

    /// Called after each `NDL_DirectVideoPlay` succeeds. Enqueues any due report into the mailbox
    /// and returns `true` when the main thread should be woken to flush it.
    #[cfg(target_os = "linux")]
    pub fn on_frame(&self) -> bool {
        if !self.active.load(Ordering::Acquire) {
            return false;
        }
        let now = self.now_ns();
        self.on_frame_at(now)
    }

    fn on_frame_at(&self, now_ns: i64) -> bool {
        let vsync = self.fresh_clock(now_ns);
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.stopped {
            return false;
        }
        let action = state.tracker.on_frame(now_ns, vsync);
        if vsync.is_none() || !state.tracker.is_queue_fresh(now_ns) {
            self.polling_queue.store(false, Ordering::Release);
        }
        let wait_ns = state.tracker.last_wait_ns();
        let draining = state.tracker.last_draining();
        let offset_ns = state.tracker.latch_offset_ns();
        let floor_ns = state.tracker.floor_ns();

        let Some(action) = action else {
            return false;
        };
        let before = state.said;
        let said = before.next(state.tracker.is_stalled(), state.tracker.is_calibrated());
        state.said = said.unwrap_or(before);
        let wake = state.enqueue(action);
        drop(state);

        #[cfg(target_os = "linux")]
        {
            match said {
                Some(Said::Released) => crate::logf!(
                    "phase lock: render buffer stayed high (wait {:.2} ms); releasing",
                    wait_ns as f64 / 1_000_000.0
                ),
                Some(_) => crate::logf!(
                    "phase lock: calibrated{} (wait {:.2} ms, offset {:.2} ms)",
                    if before == Said::Released {
                        " again"
                    } else {
                        ""
                    },
                    wait_ns as f64 / 1_000_000.0,
                    offset_ns as f64 / 1_000_000.0
                ),
                None => {}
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
        let _ = (wait_ns, draining, offset_ns, floor_ns, said);

        wake
    }

    /// Expires stale sources and flushes all pending outbound actions (`Release` strictly before
    /// any `Report`). If sending a `Release` returns `false`, the `Release` is preserved in the
    /// bridge so a later flush or teardown stop retries it.
    pub fn flush_actions(&self, mut send: impl FnMut(PhaseAction) -> bool) {
        self.check_health();
        let mut sent = self.sent.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            let action = self
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_next();
            let Some(action) = action else {
                break;
            };
            if matches!(action, PhaseAction::Release) && !*sent {
                continue;
            }
            if !send(action) {
                if matches!(action, PhaseAction::Release) {
                    let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
                    state.pending_release = true;
                }
                break;
            }
            *sent = matches!(action, PhaseAction::Report(_));
        }
    }

    /// Takes the next pending outbound [`PhaseAction`] (`Release` before `Report`).
    #[cfg(all(test, target_os = "linux"))]
    pub fn take_action(&self) -> Option<PhaseAction> {
        self.check_health();
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_next()
    }

    /// Marks the bridge inactive and returns `true` if a final [`Report::RELEASE`] should be sent
    /// before tearing down the session — preserving any already-queued release that has not yet
    /// been transmitted.
    pub fn stop_and_needs_release(&self) -> bool {
        self.active.store(false, Ordering::Release);
        self.polling_queue.store(false, Ordering::Release);
        let mut sent = self.sent.lock().unwrap_or_else(|p| p.into_inner());
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.stopped = true;
        state.pending_release = false;
        state.pending_report = None;
        state.tracker.release();
        std::mem::take(&mut *sent)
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
        generation: u64,
        on_queue_sample: impl Fn(i32, u64) + Send + Sync + 'static,
    ) -> Option<Self> {
        if !is_valid_panel_rate(config.screen_rate_x100) {
            crate::logf!(
                "phase lock: panel rate ({}) missing or incompatible with the stream, staying inactive",
                config.screen_rate_x100
            );
            return None;
        }
        let bridge = PhaseBridge::new_with_wake(config, Arc::new(crate::sdl::wake));
        bridge.active.store(true, Ordering::Release);
        let Some(wayland) = wayland::WaylandVsync::start(
            bridge.clone(),
            config,
            generation,
            Arc::new(on_queue_sample),
        ) else {
            bridge.active.store(false, Ordering::Release);
            return None;
        };
        Some(Self {
            bridge,
            wayland: Mutex::new(Some(wayland)),
        })
    }

    pub fn bridge(&self) -> &Arc<PhaseBridge> {
        &self.bridge
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn start_for_test(
        config: PhaseConfig,
        handshake_timeout: std::time::Duration,
        connect: Box<dyn FnOnce(&wayland::WlApi) -> *mut wayland::WlDisplay + Send>,
        read_queue: Arc<dyn Fn() -> Option<i32> + Send + Sync>,
        on_queue_sample: impl Fn(i32, u64) + Send + Sync + 'static,
        on_wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        if !fits_panel(config.stream_fps, config.screen_rate_x100) {
            return None;
        }
        let api = wayland::WlApi::load().ok()?;
        let bridge = PhaseBridge::new_with_wake(config, Arc::new(on_wake));
        bridge.active.store(true, Ordering::Release);
        let Some(wayland) = wayland::WaylandVsync::start_with(
            api,
            bridge.clone(),
            move || Some(config.screen_rate_x100),
            handshake_timeout,
            connect,
            read_queue,
            Arc::new(on_queue_sample),
        ) else {
            bridge.active.store(false, Ordering::Release);
            return None;
        };
        Some(Self {
            bridge,
            wayland: Mutex::new(Some(wayland)),
        })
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

    /// Adapted for tests on 2026-12-30 from hgaiser/moonshine ae28881d.
    /// Copyright (c) 2024, Hans Gaiser. BSD-2-Clause, see client/CONTRIBUTORS.md.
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
        // 120 Hz panel with 60 Hz Wayland UI (within 455 ppm -> snaps to exact 120 Hz)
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
        // A 59 Hz callback does not confirm a 60 Hz panel, even with scheduling tolerance.
        assert_eq!(derive_video_period(16_949_153, 6_000), None);
        // 144 Hz panel with 60 Hz Wayland UI: non-integer ratio (2.4) -> rejected
        assert_eq!(derive_video_period(16_666_667, 14_400), None);
        // 59.94 Hz panel with 59.94 Hz UI (within 455 ppm of NTSC 1000/1001)
        assert_eq!(derive_video_period(16_683_333, 6_000), Some(16_683_332));
        // Unreported panel rate (0) -> rejected
        assert_eq!(derive_video_period(16_666_667, 0), None);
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
            last = est.on_tick(true_edge + spike).clock();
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
        assert_eq!(
            est.on_tick(clock.updated_ns + 4_000_000),
            TickOutcome::Ignored
        );

        // A single skipped UI callback (2x ui_period) bridges cleanly without resetting.
        let bridged = est
            .on_tick(clock.updated_ns + 2 * ui_period)
            .clock()
            .expect("single skipped tick must stay locked");
        assert_eq!(bridged.period_ns, 8_333_333, "{bridged:?}");

        // A 1.2 s stall (> MAX_SKIPPED_TICKS) emits Lost and re-acquires cleanly.
        assert_eq!(
            est.on_tick(bridged.updated_ns + 1_200_000_000),
            TickOutcome::Lost
        );
        let mut recovered = None;
        for i in 1..=50_i64 {
            recovered = est
                .on_tick(bridged.updated_ns + 1_200_000_000 + i * ui_period)
                .clock();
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
            if let Some(c) = est_step
                .on_tick(5_000_000_000 + t_idx * 16_666_667 + step)
                .clock()
            {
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
                let jitter = ((f % 5) as i64 - 2) * 80_000; // ±160 µs arrival jitter
                let submit_ns = tv.step_frame(host_interval + drift_per_frame) + jitter;
                if f % 4 == 2 {
                    // One stratified queue probe every 4 frames (~15 samples per 500 ms window).
                    // Hardware `render_buffer` counts `hw_floor_ms + true_slack`.
                    let stratum = ((f / 4) % 15) as i64;
                    let w = tv.wait_ns.max(0.0) + hw_floor_ms * 1_000_000.0;
                    let full = (w / tv.frame_period_ns as f64).floor() as i32;
                    let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                    let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                    tracker.push_queue(submit_ns, full + i32::from(pos < frac));
                }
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
                let interval = host.next_interval_ns(period) as f64;
                let jitter = ((f % 5) as i64 - 2) * 80_000;
                let submit_ns = tv.step_frame(interval + drift_per_frame) + jitter;
                if f % 4 == 2 {
                    let stratum = ((f / 4) % 15) as i64;
                    let w = tv.wait_ns.max(0.0) + hw_floor_ms * 1_000_000.0;
                    let full = (w / tv.frame_period_ns as f64).floor() as i32;
                    let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                    let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                    tracker.push_queue(submit_ns, full + i32::from(pos < frac));
                }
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
            let submit_ns = tv.step_frame(host_interval);
            if f % 2 == 1 {
                let stratum = ((f / 2) % 15) as i64;
                let w = tv.wait_ns.max(0.0) + 1_700_000.0;
                let full = (w / tv.frame_period_ns as f64).floor() as i32;
                let frac = w - f64::from(full) * tv.frame_period_ns as f64;
                let pos = (stratum as f64 + 0.5) * (tv.frame_period_ns as f64) / 15.0;
                tracker.push_queue(submit_ns, full + i32::from(pos < frac));
            }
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

    /// Helper: feeds one 500 ms window of 120 fps frames with `q_samples` queue probes of `depth`
    /// distributed across the window (mirroring ~50 Hz stratified polling).
    fn run_window(
        tracker: &mut PhaseTracker,
        t: &mut i64,
        anchor: i64,
        period: i64,
        q_samples: usize,
        depth: i32,
    ) -> Vec<PhaseAction> {
        let mut actions = Vec::new();
        let frames = 65usize;
        let step = frames
            .checked_div(q_samples)
            .map_or(usize::MAX, |s| s.max(1));
        let mut pushed = 0usize;
        for f in 0..frames {
            *t += period;
            if pushed < q_samples && f.is_multiple_of(step) {
                tracker.push_queue(*t, depth);
                pushed += 1;
            }
            let vsync = VsyncClock {
                anchor_ns: anchor,
                period_ns: period,
                updated_ns: *t,
            };
            if let Some(action) = tracker.on_frame(*t, Some(vsync)) {
                actions.push(action);
            }
        }
        actions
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
            for action in run_window(&mut tracker, &mut t, anchor, period, 10, 2) {
                match action {
                    PhaseAction::Release => released = true,
                    PhaseAction::Report(_) if released => post_release_reports += 1,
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
        let actions = run_window(&mut tracker, &mut t, anchor, period, 10, 0);
        assert!(actions.iter().any(|a| matches!(a, PhaseAction::Report(_))));
        let stale = VsyncClock {
            anchor_ns: anchor,
            period_ns: period,
            updated_ns: t,
        };
        assert_eq!(
            tracker.on_frame(t + VSYNC_STALE_NS + 1_000_000, Some(stale)),
            Some(PhaseAction::Release)
        );
        assert!(!tracker.is_calibrated());
        // Second stale frame does not re-emit Release.
        assert_eq!(
            tracker.on_frame(t + VSYNC_STALE_NS + 2_000_000, Some(stale)),
            None
        );
    }

    #[test]
    fn zero_queue_samples_after_calibration_releases_and_requires_fresh_calibration() {
        let period = 8_333_333_i64;
        let anchor = 1_000_000_000_i64;
        let mut tracker = PhaseTracker::new(120);
        let mut t = anchor;

        // Calibrate and emit an initial report.
        let first = run_window(&mut tracker, &mut t, anchor, period, 10, 0);
        assert!(first.iter().any(|a| matches!(a, PhaseAction::Report(_))));
        assert!(tracker.is_calibrated());
        assert!(tracker.is_reported());

        // Next window has ZERO successful queue reads while VSync stays fresh: must emit a single
        // Release (never another Report!) and clear calibration.
        let lost = run_window(&mut tracker, &mut t, anchor, period, 0, 0);
        assert_eq!(lost, vec![PhaseAction::Release]);
        assert!(!tracker.is_calibrated());
        assert!(!tracker.is_reported());

        // Subsequent windows with insufficient (< MIN_QUEUE_SAMPLES) queue reads stay completely
        // silent (no duplicate Release, no Report).
        let still_lost = run_window(&mut tracker, &mut t, anchor, period, 2, 0);
        assert!(still_lost.is_empty(), "unexpected actions: {still_lost:?}");
        assert!(!tracker.is_calibrated());

        // Once queue samples return, the tracker must recalibrate cleanly before reporting again.
        let mut recovered = Vec::new();
        for _ in 0..2 {
            recovered.extend(run_window(&mut tracker, &mut t, anchor, period, 10, 0));
        }
        assert!(tracker.is_calibrated());
        assert!(
            recovered
                .iter()
                .any(|a| matches!(a, PhaseAction::Report(_)))
        );
    }

    #[test]
    fn independent_source_loss_during_video_pause_emits_single_release_and_requires_recalibration()
    {
        let period = 8_333_333_i64;
        let anchor = 1_000_000_000_i64;

        // Case A: VSync expires during a video pause while queue reads continue.
        let mut tracker = PhaseTracker::new(120);
        let mut t = anchor;
        let first = run_window(&mut tracker, &mut t, anchor, period, 10, 0);
        assert!(first.iter().any(|a| matches!(a, PhaseAction::Report(_))));
        let last_vsync = VsyncClock {
            anchor_ns: anchor,
            period_ns: period,
            updated_ns: t,
        };
        // No more video frames (`on_frame` is not called); queue still ticks, VSync stops.
        let pause_t = t + VSYNC_STALE_NS + 1_000_000;
        tracker.push_queue(pause_t, 0);
        assert_eq!(
            tracker.check_health(pause_t, Some(last_vsync)),
            Some(PhaseAction::Release),
            "VSync expiry during video pause must emit a single Release immediately"
        );
        assert!(!tracker.is_calibrated());
        assert_eq!(
            tracker.check_health(pause_t + 20_000_000, Some(last_vsync)),
            None,
            "second health check must not duplicate Release"
        );

        // Case B: Queue reads expire during a video pause while VSync keeps ticking.
        let mut tracker = PhaseTracker::new(120);
        let mut t = anchor;
        let first = run_window(&mut tracker, &mut t, anchor, period, 10, 0);
        assert!(first.iter().any(|a| matches!(a, PhaseAction::Report(_))));
        let pause_t = t + QUEUE_STALE_NS + 1_000_000;
        let fresh_vsync = VsyncClock {
            anchor_ns: anchor,
            period_ns: period,
            updated_ns: pause_t,
        };
        assert_eq!(
            tracker.check_health(pause_t, Some(fresh_vsync)),
            Some(PhaseAction::Release),
            "queue expiry during video pause must emit a single Release immediately"
        );
        assert!(!tracker.is_calibrated());
        assert_eq!(
            tracker.check_health(pause_t + 20_000_000, Some(fresh_vsync)),
            None,
            "second health check must not duplicate Release"
        );

        // Case C: Bridge-level pause check expires fresh_clock, clears polling_queue, wakes UI,
        // and emits a single Release without any submitted frames.
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakes_cb = wakes.clone();
        let bridge = PhaseBridge::new_with_wake(
            PhaseConfig {
                stream_fps: 120,
                screen_rate_x100: 12_000,
            },
            Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );
        bridge.active.store(true, Ordering::Release);
        let mut t = 1_000_000_000_i64;
        let mut sent_report = false;
        for f in 0..65 {
            t += period;
            bridge.update_clock(VsyncClock {
                anchor_ns: anchor,
                period_ns: period,
                updated_ns: t,
            });
            if f % 4 == 0 {
                {
                    let mut state = bridge.state.lock().unwrap();
                    state.tracker.push_queue(t, 0);
                }
                bridge.set_polling_queue(true);
            }
            if bridge.on_frame_at(t) {
                let mut got = Vec::new();
                let mut state = bridge.state.lock().unwrap();
                while let Some(a) = state.pop_next() {
                    got.push(a);
                }
                if got.iter().any(|a| matches!(a, PhaseAction::Report(_))) {
                    sent_report = true;
                }
            }
        }
        assert!(sent_report);
        assert!(bridge.is_polling_queue());
        // Both pictures and VSync callbacks cease -> check_health_at expires clock, clears
        // polling_queue so baseline polling resumes, wakes UI, and queues a single Release.
        let expired_t = t + VSYNC_STALE_NS + 5_000_000;
        assert!(bridge.check_health_at(expired_t));
        assert!(!bridge.is_polling_queue());
        assert!(bridge.fresh_clock(expired_t).is_none());
        assert!(wakes.load(Ordering::SeqCst) >= 1);
        assert!(!bridge.check_health_at(expired_t + 20_000_000));
        let mut actions = Vec::new();
        {
            let mut state = bridge.state.lock().unwrap();
            while let Some(a) = state.pop_next() {
                actions.push(a);
            }
        }
        assert_eq!(actions, vec![PhaseAction::Release]);
    }

    #[test]
    fn queued_release_is_preserved_across_reports_failed_send_and_stop() {
        let bridge = PhaseBridge::new(PhaseConfig {
            stream_fps: 120,
            screen_rate_x100: 12_000,
        });
        let sample_report = Report {
            lead_ns: 2_000_000,
            spread_ns: 200_000,
            period_ns: 8_333_333,
            frames: 60,
        };

        // 1. A queued Release must NOT be overwritten by a subsequent Report; Release drains first.
        {
            let mut state = bridge.state.lock().unwrap();
            *bridge.sent.lock().unwrap() = true;
            assert!(state.enqueue(PhaseAction::Release));
            assert!(state.enqueue(PhaseAction::Report(sample_report)));
        }
        // 2. If sending the Release fails (`false`), it is preserved and blocks sending the Report.
        let mut attempts = Vec::new();
        bridge.flush_actions(|action| {
            attempts.push(action);
            false
        });
        assert_eq!(attempts, vec![PhaseAction::Release]);

        // 3. On retry, Release succeeds first, then the queued Report is delivered in order.
        let mut sent = Vec::new();
        bridge.flush_actions(|action| {
            sent.push(action);
            true
        });
        assert_eq!(
            sent,
            vec![PhaseAction::Release, PhaseAction::Report(sample_report)]
        );

        // 4. A queued Release that has NOT yet been flushed must be preserved by
        //    `stop_and_needs_release()`, even when `tracker.reported` is already `false`.
        let bridge2 = PhaseBridge::new(PhaseConfig {
            stream_fps: 120,
            screen_rate_x100: 12_000,
        });
        {
            let mut state = bridge2.state.lock().unwrap();
            assert!(!state.tracker.is_reported());
            *bridge2.sent.lock().unwrap() = true;
            assert!(state.enqueue(PhaseAction::Release));
        }
        assert!(
            bridge2.stop_and_needs_release(),
            "stop must preserve an unsent queued Release"
        );
        // Second stop must not duplicate Release.
        assert!(!bridge2.stop_and_needs_release());

        // 5. Once a queued Release has already been sent and no further report was emitted,
        //    `stop_and_needs_release()` returns false.
        let bridge3 = PhaseBridge::new(PhaseConfig {
            stream_fps: 120,
            screen_rate_x100: 12_000,
        });
        {
            let mut state = bridge3.state.lock().unwrap();
            *bridge3.sent.lock().unwrap() = true;
            assert!(state.enqueue(PhaseAction::Release));
        }
        let mut delivered = Vec::new();
        bridge3.flush_actions(|a| {
            delivered.push(a);
            true
        });
        assert_eq!(delivered, [PhaseAction::Release]);
        assert!(!bridge3.stop_and_needs_release());
    }

    #[test]
    fn only_sent_corrections_need_a_release_and_paused_pictures_expire() {
        for accepted in [false, true] {
            let bridge = PhaseBridge::new(PhaseConfig {
                stream_fps: 60,
                screen_rate_x100: 6_000,
            });
            bridge
                .state
                .lock()
                .unwrap()
                .enqueue(PhaseAction::Report(Report {
                    lead_ns: 1,
                    spread_ns: 0,
                    period_ns: 16_666_667,
                    frames: 30,
                }));
            bridge.flush_actions(|_| accepted);
            assert_eq!(bridge.stop_and_needs_release(), accepted);
            assert!(!bridge.stop_and_needs_release());
        }
        let mut tracker = PhaseTracker::new(60);
        let mut t = 1_000_000_000;
        let anchor = t;
        run_window(&mut tracker, &mut t, anchor, 16_666_667, 10, 0);
        t += VSYNC_STALE_NS + 1;
        tracker.push_queue(t, 0);
        let clock = Some(VsyncClock {
            anchor_ns: t,
            updated_ns: t,
            period_ns: 16_666_667,
        });
        assert_eq!(tracker.check_health(t, clock), Some(PhaseAction::Release));
        assert_eq!(tracker.check_health(t, clock), None);
    }

    #[test]
    fn panel_must_match_stream_including_fractional_rates() {
        for (fps, rate) in [(120, 6000), (60, 5000), (50, 6000), (0, 6000), (120, 11900)] {
            assert!(!fits_panel(fps, rate));
        }
        for (fps, rate) in [
            (50, 5000),
            (25, 5000),
            (60, 5994),
            (60, 11988),
            (120, 11988),
            (60, 12000),
        ] {
            assert!(fits_panel(fps, rate));
        }
    }

    #[test]
    fn unreported_panel_rate_stays_inactive_even_for_120fps_stream() {
        // 60 Hz TV that did not report SDL_webOSGetRefreshRate (`screen_rate_x100 == 0`) with a
        // requested 120 fps stream MUST stay inactive rather than substituting stream FPS.
        assert!(!is_valid_panel_rate(0));
        assert!(!is_valid_panel_rate(1_000)); // 10 Hz < 24 Hz wire min
        assert!(!is_valid_panel_rate(60_000)); // 600 Hz > 500 Hz wire max
        assert!(is_valid_panel_rate(6_000));
        assert!(is_valid_panel_rate(12_000));

        #[cfg(target_os = "linux")]
        {
            let driver = PhaseDriver::start(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 0,
                },
                1,
                |_, _| {},
            );
            assert!(
                driver.is_none(),
                "PhaseDriver must stay inactive when panel refresh rate is unreported"
            );
        }
    }

    #[test]
    fn stale_or_changed_rates_drop_lock_release_and_require_recalibration() {
        // 1. VsyncEstimator locked at 60 Hz UI on a reported 120 Hz panel, then the compositor
        //    switches to 50 Hz (incompatible with the stale 120 Hz panel rate): must emit Lost
        //    promptly and refuse to re-lock against the mismatched rate.
        let mut est = VsyncEstimator::new(12_000);
        let mut t = 1_000_000_000_i64;
        let mut locked = None;
        for _ in 0..60 {
            t += 16_666_667;
            if let Some(c) = est.on_tick(t).clock() {
                locked = Some(c);
            }
        }
        assert_eq!(locked.expect("locked at 120 Hz").period_ns, 8_333_333);

        let mut saw_lost = false;
        let mut relocked_at_50 = false;
        for _ in 0..80 {
            t += 20_000_000; // 50 Hz UI
            match est.on_tick(t) {
                TickOutcome::Lost => saw_lost = true,
                TickOutcome::Locked(_) if saw_lost => relocked_at_50 = true,
                _ => {}
            }
        }
        assert!(saw_lost, "60 Hz -> 50 Hz switch must drop lock promptly");
        assert!(
            !relocked_at_50,
            "50 Hz UI must never re-lock against a stale 120 Hz panel rate"
        );

        // 2. VsyncEstimator locked at 60 Hz UI on 120 Hz panel, then compositor switches to 120 Hz
        //    UI (compatible k = 1): drops lock cleanly and re-acquires 120 Hz.
        let mut est2 = VsyncEstimator::new(12_000);
        let mut t = 1_000_000_000_i64;
        for _ in 0..60 {
            t += 16_666_667;
            est2.on_tick(t);
        }
        let mut saw_lost = false;
        let mut relocked = None;
        for _ in 0..80 {
            t += 8_333_333; // 120 Hz UI
            match est2.on_tick(t) {
                TickOutcome::Lost => saw_lost = true,
                TickOutcome::Locked(c) if saw_lost => relocked = Some(c),
                _ => {}
            }
        }
        assert!(saw_lost, "60 Hz -> 120 Hz switch must drop lock");
        assert_eq!(
            relocked.expect("must re-acquire 120 Hz UI").period_ns,
            8_333_333
        );

        // 3. PhaseTracker calibrated and reporting at 120 Hz, then receives a changed panel period
        //    (60 Hz): must immediately emit Release and require fresh calibration at 60 Hz.
        let mut tracker = PhaseTracker::new(60);
        let anchor = 1_000_000_000_i64;
        let mut t = anchor;
        let first = run_window(&mut tracker, &mut t, anchor, 8_333_333, 10, 0);
        assert!(first.iter().any(|a| matches!(a, PhaseAction::Report(_))));
        assert!(tracker.is_calibrated());

        t += 16_666_667;
        tracker.push_queue(t, 0);
        let switched_clock = VsyncClock {
            anchor_ns: anchor,
            period_ns: 16_666_666,
            updated_ns: t,
        };
        assert_eq!(
            tracker.on_frame(t, Some(switched_clock)),
            Some(PhaseAction::Release),
            "period switch must immediately emit Release before recalibrating"
        );
        assert!(!tracker.is_calibrated());
        assert!(!tracker.is_reported());

        // Fresh calibration at 60 Hz produces a report carrying the new 16.67 ms period.
        let mut new_report = None;
        for f in 0..40 {
            t += 16_666_667;
            if f == 20 {
                for _ in 0..10 {
                    tracker.push_queue(t, 0);
                }
            }
            let c = VsyncClock {
                anchor_ns: anchor,
                period_ns: 16_666_666,
                updated_ns: t,
            };
            if let Some(PhaseAction::Report(r)) = tracker.on_frame(t, Some(c)) {
                new_report = Some(r);
            }
        }
        assert_eq!(
            new_report.expect("recalibrated at 60 Hz").period_ns,
            16_666_666
        );
    }

    #[test]
    fn vsync_estimator_stays_locked_under_jitter_and_lower_envelope_offset() {
        // Real TV compositors (e.g. LG C1 under 4K120 decode) wake up with 0.5–1.5 ms scheduling
        // jitter plus occasional early wakeups that pull the lower-envelope `anchor_ns` down, and
        // occasional skipped callbacks. Steady 60 Hz must NEVER drop lock (`TickOutcome::Lost`).
        let mut est = VsyncEstimator::new(12_000);
        let ui_period = 16_666_667_i64;
        let base = 1_000_000_000_i64;
        let mut locked = false;

        // Startup: tick 20 wakes up 1.2 ms earlier than typical wakeups so `min_base` starts
        // 1.2 ms below normal wakeup times.
        for i in 0..50_i64 {
            let latency = if i == 20 { 0 } else { 1_200_000 };
            if matches!(
                est.on_tick(base + i * ui_period + latency),
                TickOutcome::Locked(_)
            ) {
                locked = true;
            }
        }
        assert!(locked, "should lock onto 60 Hz UI");

        // Steady locked run: +1.2 ms offset, ±0.5 ms jitter, an early -1.2 ms spike, a +2 ms
        // 15-tick decode-load latency shift, two +10 ms scheduling stalls, and isolated skipped
        // frames -> zero lock drops.
        let mut tick_idx = 50_i64;
        let mut lost_count = 0usize;
        for step in 0..300_i64 {
            tick_idx += if step % 37 == 10 { 2 } else { 1 };
            let jitter = ((step * 7) % 11 - 5) * 100_000; // ±500 µs
            let latency = if step == 40 {
                0 // sudden early wakeup pulling anchor_ns down
            } else if step == 80 || step == 84 {
                10_000_000 // >half-period scheduling stall pair
            } else if (120..135).contains(&step) {
                2_400_000 // sustained +2.4 ms compositor latency shift
            } else {
                1_200_000
            };
            let outcome = est.on_tick(base + tick_idx * ui_period + latency + jitter);
            if matches!(outcome, TickOutcome::Lost) {
                lost_count += 1;
            }
        }
        assert_eq!(
            lost_count, 0,
            "steady 60 Hz with TV jitter and latency shifts must never drop lock"
        );
    }

    #[test]
    fn skipped_callbacks_are_not_a_refresh_rate_change() {
        // The compositor draws no UI frame on some refreshes: every callback still lands on the
        // same 60 Hz grid, so the lock must hold however often that happens.
        let ui_period = 16_666_667_i64;
        for every in 2..=8_i64 {
            let mut est = VsyncEstimator::new(12_000);
            let mut refresh = 0_i64;
            let mut locked = false;
            for tick in 1..=1_200_i64 {
                // Lock on a steady start, then leave out one refresh in `every`.
                refresh += if tick > 60 && tick % every == 0 { 2 } else { 1 };
                let jitter = if tick > 60 {
                    (tick * 7) % 11 * 100_000
                } else {
                    0
                };
                match est.on_tick(1_000_000_000 + refresh * ui_period + jitter) {
                    TickOutcome::Locked(clock) => {
                        locked = true;
                        assert_eq!(clock.period_ns, 8_333_333);
                    }
                    TickOutcome::Lost => panic!("lost at tick {tick}, one skipped in {every}"),
                    TickOutcome::Acquiring | TickOutcome::Ignored => {}
                }
            }
            assert!(locked);
        }
    }

    #[test]
    fn the_log_says_once_that_the_lock_went_and_once_that_it_is_back() {
        let mut said = Said::Nothing;
        let mut lines = Vec::new();
        for (stalled, calibrated) in [
            (false, false),
            (false, true),
            (false, true),
            (true, true),
            (true, false),
            (false, false),
            (false, true),
            (false, true),
        ] {
            if let Some(now) = said.next(stalled, calibrated) {
                lines.push(now);
                said = now;
            }
        }
        assert_eq!(lines, [Said::Calibrated, Said::Released, Said::Calibrated]);
    }

    #[test]
    fn stall_and_catchup_bursts_do_not_drop_phase_lock() {
        // Real LG C1 Luna Surface Manager behavior under 4K120 decode (and even at idle): a
        // ~14-16 ms stall (~31 ms interval, zero skipped refreshes) followed by 2-6 catch-up
        // callbacks returning to the unchanged 60 Hz grid, plus occasional clustered skips.
        let ui_period = 16_666_667_i64;
        let mut est = VsyncEstimator::new(12_000);
        let mut t = 1_000_000_000_i64;
        for _ in 0..60 {
            t += ui_period;
            est.on_tick(t);
        }

        // Exact bursts captured from `/tmp/xdg/wayland-0` on LG C1:
        // 1. Streaming stall + 6-tick catch-up (sums to 7.02 P, zero skips)
        // 2. Idle stall + 2-tick catch-up (sums to 3.00 P, zero skips)
        // 3. Two clustered true skips separated by normal ticks
        let bursts: [&[i64]; 3] = [
            &[
                31_170_000, 13_190_000, 15_740_000, 15_150_000, 10_710_000, 15_500_000, 15_520_000,
            ],
            &[32_247_000, 8_547_000, 9_207_000],
            &[
                29_720_000, 13_510_000, 16_490_000, 23_190_000, 16_740_000, 15_920_000, 17_720_000,
                31_060_000, 14_120_000, 21_930_000,
            ],
        ];
        for (burst_idx, dts) in bursts.iter().enumerate() {
            for &dt in *dts {
                t += dt;
                assert!(
                    !matches!(est.on_tick(t), TickOutcome::Lost),
                    "burst {burst_idx} must not drop lock (dt={dt})"
                );
            }
            // Return to calm 60 Hz between bursts
            for _ in 0..40 {
                t += ui_period;
                assert!(
                    matches!(est.on_tick(t), TickOutcome::Locked(_)),
                    "must remain locked after burst {burst_idx}"
                );
            }
        }
    }

    #[test]
    fn real_refresh_rate_switches_drop_lock_promptly() {
        let ui_60 = 16_666_667_i64;
        for target_hz in [24_u32, 25, 40, 48, 50, 55, 58, 75, 90, 100, 120] {
            let mut est = VsyncEstimator::new(12_000);
            let mut t = 1_000_000_000_i64;
            for _ in 0..60 {
                t += ui_60;
                est.on_tick(t);
            }
            let step = 1_000_000_000_i64 / i64::from(target_hz);
            let mut lost_at = None;
            for tick in 1..=30 {
                t += step;
                if matches!(est.on_tick(t), TickOutcome::Lost) {
                    lost_at = Some(tick);
                    break;
                }
            }
            assert!(
                lost_at.is_some(),
                "60 Hz -> {target_hz} Hz switch must drop lock within 30 ticks"
            );
        }

        // 60 Hz -> 59.94 Hz stays locked and tracks smoothly.
        let mut est = VsyncEstimator::new(12_000);
        let mut t = 1_000_000_000_i64;
        for _ in 0..60 {
            t += ui_60;
            est.on_tick(t);
        }
        for _ in 0..200 {
            t += 16_683_333;
            assert!(matches!(est.on_tick(t), TickOutcome::Locked(_)));
        }
    }

    #[test]
    fn sliding_startup_acquires_quickly_after_initial_burst() {
        // An initial 25-tick latency ramp would cause a fixed 46-tick window to reject and discard
        // all 45 ticks (needing >= 92 ticks). Sliding acquisition locks as soon as the burst exits.
        let ui_period = 16_666_667_i64;
        let mut est = VsyncEstimator::new(12_000);
        let mut t = 1_000_000_000_i64;
        let mut locked_at = None;
        for tick in 0..100_i64 {
            let step = if tick < 25 {
                ui_period + 400_000 // +2.4% startup drift burst
            } else {
                ui_period
            };
            t += step;
            if let TickOutcome::Locked(clock) = est.on_tick(t) {
                assert_eq!(clock.period_ns, 8_333_333);
                locked_at = Some(tick);
                break;
            }
        }
        let tick = locked_at.expect("must lock once startup burst clears");
        assert!(
            tick < 80,
            "sliding startup should lock promptly after burst, took {tick} ticks"
        );
    }

    #[cfg(target_os = "linux")]
    mod wayland_tests {
        use super::*;
        use std::io::{Read, Write};
        use std::os::fd::IntoRawFd;
        use std::os::unix::net::UnixStream;
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;

        /// Encodes a Wayland wire message `[object_id, (size << 16) | opcode, payload...]`.
        fn wl_msg(object_id: u32, opcode: u16, payload: &[u8]) -> Vec<u8> {
            assert_eq!(payload.len() % 4, 0);
            let size = (8 + payload.len()) as u32;
            let mut out = Vec::with_capacity(size as usize);
            out.extend_from_slice(&object_id.to_ne_bytes());
            out.extend_from_slice(&((size << 16) | u32::from(opcode)).to_ne_bytes());
            out.extend_from_slice(payload);
            out
        }

        fn wl_send_global_compositor(stream: &mut UnixStream, registry_id: u32) -> bool {
            let mut payload = Vec::new();
            payload.extend_from_slice(&1_u32.to_ne_bytes()); // name
            payload.extend_from_slice(&14_u32.to_ne_bytes()); // strlen("wl_compositor\0")
            payload.extend_from_slice(b"wl_compositor\0\0\0"); // 16 bytes (4-byte aligned)
            payload.extend_from_slice(&3_u32.to_ne_bytes()); // version
            stream.write_all(&wl_msg(registry_id, 0, &payload)).is_ok()
        }

        fn wl_send_callback_done(stream: &mut UnixStream, cb_id: u32, data: u32) -> bool {
            let done = wl_msg(cb_id, 0, &data.to_ne_bytes());
            let del = wl_msg(1, 1, &cb_id.to_ne_bytes());
            stream.write_all(&done).is_ok() && stream.write_all(&del).is_ok()
        }

        fn read_wl_msg(stream: &mut UnixStream) -> Option<(u32, u16, Vec<u8>)> {
            let mut hdr = [0u8; 8];
            stream.read_exact(&mut hdr).ok()?;
            let obj = u32::from_ne_bytes(hdr[0..4].try_into().unwrap());
            let word1 = u32::from_ne_bytes(hdr[4..8].try_into().unwrap());
            let size = (word1 >> 16) as usize;
            let opcode = (word1 & 0xFFFF) as u16;
            let payload_len = size.checked_sub(8)?;
            let mut payload = vec![0u8; payload_len];
            stream.read_exact(&mut payload).ok()?;
            Some((obj, opcode, payload))
        }

        enum MockBehavior {
            /// Complete registry handshake, then deliver `wl_callback.done` every `period` until
            /// `hangup_flag` turns true (when set) or `stop_flag` turns true.
            Tick {
                period: Duration,
                hangup_flag: Arc<AtomicBool>,
                /// No callbacks while this is true.
                paused: Arc<AtomicBool>,
            },
            /// Complete registry handshake, accept `wl_surface.frame`, and deliver NO callbacks.
            NoCallbacks,
        }

        /// Runs a minimal Wayland wire-protocol server over `server_stream` in a background thread.
        fn spawn_mock_compositor(
            mut server: UnixStream,
            behavior: MockBehavior,
            stop_server: Arc<AtomicBool>,
        ) -> std::thread::JoinHandle<()> {
            std::thread::spawn(move || {
                let _ = server.set_read_timeout(Some(Duration::from_millis(20)));
                let mut registry_id = 0_u32;
                let mut compositor_id = 0_u32;
                let mut surface_id = 0_u32;
                let mut pending_frame_cb = 0_u32;
                let mut next_tick = Instant::now();
                let mut tick_ms: u32 = 1;

                while !stop_server.load(Ordering::Acquire) {
                    if let MockBehavior::Tick { hangup_flag, .. } = &behavior
                        && hangup_flag.load(Ordering::Acquire)
                    {
                        break;
                    }
                    match read_wl_msg(&mut server) {
                        Some((1, 1, payload)) if payload.len() >= 4 => {
                            // wl_display.get_registry(new_id)
                            registry_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                            if !wl_send_global_compositor(&mut server, registry_id) {
                                break;
                            }
                        }
                        Some((1, 0, payload)) if payload.len() >= 4 => {
                            // wl_display.sync(new_id)
                            let sync_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                            if !wl_send_callback_done(&mut server, sync_id, 0) {
                                break;
                            }
                        }
                        Some((obj, 0, payload)) if obj == registry_id && payload.len() >= 4 => {
                            // wl_registry.bind(..., new_id at end)
                            let tail = &payload[payload.len() - 4..];
                            compositor_id = u32::from_ne_bytes(tail.try_into().unwrap());
                        }
                        Some((obj, 0, payload)) if obj == compositor_id && payload.len() >= 4 => {
                            // wl_compositor.create_surface(new_id)
                            surface_id = u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                        }
                        Some((obj, 3, payload)) if obj == surface_id && payload.len() >= 4 => {
                            // wl_surface.frame(new_id)
                            pending_frame_cb =
                                u32::from_ne_bytes(payload[0..4].try_into().unwrap());
                        }
                        Some((obj, 6, _)) if obj == surface_id => {
                            // wl_surface.commit
                            if pending_frame_cb != 0
                                && let MockBehavior::Tick {
                                    period,
                                    hangup_flag,
                                    paused,
                                } = &behavior
                            {
                                while paused.load(Ordering::Acquire)
                                    && !stop_server.load(Ordering::Acquire)
                                {
                                    std::thread::sleep(Duration::from_millis(2));
                                }
                                let now = Instant::now();
                                if next_tick > now {
                                    let target = next_tick;
                                    while Instant::now() < target
                                        && !stop_server.load(Ordering::Acquire)
                                        && !hangup_flag.load(Ordering::Acquire)
                                    {
                                        let rem = target.saturating_duration_since(Instant::now());
                                        std::thread::sleep(rem.min(Duration::from_millis(2)));
                                    }
                                }
                                if stop_server.load(Ordering::Acquire)
                                    || hangup_flag.load(Ordering::Acquire)
                                {
                                    break;
                                }
                                next_tick += *period;
                                if next_tick + *period < Instant::now() {
                                    next_tick = Instant::now();
                                }
                                let cb = std::mem::take(&mut pending_frame_cb);
                                tick_ms = tick_ms.wrapping_add(period.as_millis() as u32);
                                if !wl_send_callback_done(&mut server, cb, tick_ms) {
                                    break;
                                }
                            }
                        }
                        Some(_) => {}
                        None => {
                            // Either read timeout or peer closed; peek by checking if peer closed
                            // only when not timed out — loop re-checks stop/hangup flags.
                        }
                    }
                }
                drop(server);
            })
        }

        fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if pred() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            pred()
        }

        fn connect_stream(
            client: UnixStream,
        ) -> Box<dyn FnOnce(&wayland::WlApi) -> *mut wayland::WlDisplay + Send> {
            let raw_fd = client.into_raw_fd();
            Box::new(move |api: &wayland::WlApi| {
                // SAFETY: transfers ownership of `raw_fd` to `wl_display_connect_to_fd`.
                unsafe { api.connect_fd(raw_fd) }
            })
        }

        #[test]
        fn wayland_never_replying_server_cancels_stop_promptly() {
            let (client, _silent_server) = UnixStream::pair().expect("unix socket pair");
            let driver = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(5),
                connect_stream(client),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("libwayland-client.so.0 must load in test environment");

            std::thread::sleep(Duration::from_millis(30));
            assert!(
                !driver.bridge().is_polling_queue(),
                "baseline polling must not be suppressed before handshake + samples"
            );

            let started = Instant::now();
            assert!(!driver.stop());
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "stop() blocked on silent Wayland server: {:?}",
                started.elapsed()
            );
            assert!(!driver.bridge().is_polling_queue());
        }

        #[test]
        fn wayland_never_replying_server_hits_handshake_deadline_and_leaves_baseline_polling() {
            let (client, _silent_server) = UnixStream::pair().expect("unix socket pair");
            let driver = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_millis(120),
                connect_stream(client),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver start");

            let bridge = driver.bridge().clone();
            assert!(
                wait_until(Duration::from_secs(2), || !bridge
                    .active
                    .load(Ordering::Acquire)),
                "wl-vsync must exit once handshake deadline elapses"
            );
            assert!(!bridge.is_polling_queue());
            assert!(bridge.fresh_clock(bridge.now_ns()).is_none());
            assert!(!driver.stop());
        }

        #[test]
        fn wayland_failed_connect_keeps_baseline_polling_active() {
            let driver = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_millis(200),
                Box::new(|_| std::ptr::null_mut()),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver start");

            let bridge = driver.bridge().clone();
            assert!(
                wait_until(Duration::from_secs(1), || !bridge
                    .active
                    .load(Ordering::Acquire)),
                "failed wl_display_connect must mark bridge inactive"
            );
            assert!(!bridge.is_polling_queue());
            assert!(!driver.stop());
        }

        #[test]
        fn wayland_compositor_delivering_no_callbacks_stays_inactive() {
            let (client, server) = UnixStream::pair().expect("unix socket pair");
            let stop_server = Arc::new(AtomicBool::new(false));
            let server_handle =
                spawn_mock_compositor(server, MockBehavior::NoCallbacks, stop_server.clone());

            let driver = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(1),
                connect_stream(client),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver start");

            let bridge = driver.bridge().clone();
            // Feed frames while compositor completes handshake but sends zero frame callbacks.
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(5));
                assert!(!bridge.on_frame());
            }
            assert!(bridge.fresh_clock(bridge.now_ns()).is_none());
            assert!(!bridge.is_polling_queue());
            assert!(bridge.take_action().is_none());
            assert!(
                wait_until(Duration::from_secs(4), || !bridge
                    .active
                    .load(Ordering::Acquire)),
                "a display that never matched is not asked for the whole stream"
            );

            let started = Instant::now();
            assert!(!driver.stop());
            assert!(started.elapsed() < Duration::from_secs(1));
            stop_server.store(true, Ordering::Release);
            let _ = server_handle.join();
        }

        #[test]
        fn wayland_callbacks_that_come_back_lock_again() {
            let (client, server) = UnixStream::pair().expect("unix socket pair");
            let stop_server = Arc::new(AtomicBool::new(false));
            let paused = Arc::new(AtomicBool::new(false));
            let server_handle = spawn_mock_compositor(
                server,
                MockBehavior::Tick {
                    period: Duration::from_micros(16_667),
                    hangup_flag: Arc::new(AtomicBool::new(false)),
                    paused: paused.clone(),
                },
                stop_server.clone(),
            );
            let driver = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(2),
                connect_stream(client),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver start");
            let bridge = driver.bridge().clone();
            let locked =
                || bridge.fresh_clock(bridge.now_ns()).is_some() && bridge.is_polling_queue();
            assert!(wait_until(Duration::from_secs(5), locked), "first lock");

            // The compositor goes quiet for longer than a display that never matched is given.
            paused.store(true, Ordering::Release);
            std::thread::sleep(Duration::from_millis(2_500));
            assert!(bridge.fresh_clock(bridge.now_ns()).is_none());
            assert!(
                !bridge.is_polling_queue(),
                "normal polling while there is no lock"
            );

            paused.store(false, Ordering::Release);
            assert!(
                wait_until(Duration::from_secs(5), locked),
                "callbacks came back, the lock must too"
            );

            // Quiet again: stopping stays prompt.
            paused.store(true, Ordering::Release);
            std::thread::sleep(Duration::from_millis(100));
            let started = Instant::now();
            driver.stop();
            assert!(started.elapsed() < Duration::from_secs(1));
            stop_server.store(true, Ordering::Release);
            let _ = server_handle.join();
        }

        #[test]
        fn wayland_server_hangup_and_immediate_reconnect() {
            // Part 1: Hangup immediately during handshake (no readable bytes -> POLLHUP/EOF).
            let (client1, server1) = UnixStream::pair().expect("pair 1");
            drop(server1);
            let driver1 = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(2),
                connect_stream(client1),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver 1");
            let bridge1 = driver1.bridge().clone();
            assert!(
                wait_until(Duration::from_secs(1), || !bridge1
                    .active
                    .load(Ordering::Acquire)),
                "hangup during handshake must exit promptly without spinning"
            );
            assert!(!bridge1.is_polling_queue());
            assert!(!driver1.stop());

            // Part 2: Immediate reconnect to a healthy 60 Hz mock compositor -> locks at 120 Hz,
            // calibrates and reports, then compositor hangs up mid-stream -> releases once,
            // resumes baseline polling, and reconnects cleanly a third time.
            let (client2, server2) = UnixStream::pair().expect("pair 2");
            let hangup2 = Arc::new(AtomicBool::new(false));
            let stop2 = Arc::new(AtomicBool::new(false));
            let srv2 = spawn_mock_compositor(
                server2,
                MockBehavior::Tick {
                    period: Duration::from_micros(16_667),
                    hangup_flag: hangup2.clone(),
                    paused: Arc::new(AtomicBool::new(false)),
                },
                stop2.clone(),
            );
            let wakes2 = Arc::new(AtomicUsize::new(0));
            let wakes2_cb = wakes2.clone();
            let driver2 = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(2),
                connect_stream(client2),
                Arc::new(|| Some(0)),
                |_, _| {},
                move || {
                    wakes2_cb.fetch_add(1, Ordering::SeqCst);
                },
            )
            .expect("driver 2");
            let bridge2 = driver2.bridge().clone();
            assert!(
                wait_until(Duration::from_secs(3), || {
                    bridge2.fresh_clock(bridge2.now_ns()).is_some() && bridge2.is_polling_queue()
                }),
                "reconnected compositor must lock VSync and start queue sampling"
            );
            let clock = bridge2.fresh_clock(bridge2.now_ns()).unwrap();
            // The compositor here is a thread: on a busy PC its ticks drift further than what snaps to
            // the exact period (`derive_video_period`'s tests cover that).
            assert!(
                (clock.period_ns - 8_333_333).abs() < 8_333_333 / 400,
                "{}",
                clock.period_ns
            );

            // Feed enough frames ending at `now_ns()` to calibrate and flush one Report so
            // `reported == true` before the server hangs up.
            let end_t = bridge2.now_ns();
            let mut got_report = false;
            for f in 0..65 {
                let t = end_t - (64 - f) * 8_333_333;
                bridge2.update_clock(VsyncClock {
                    anchor_ns: clock.anchor_ns,
                    period_ns: clock.period_ns,
                    updated_ns: t,
                });
                if f % 4 == 0 {
                    let mut st = bridge2.state.lock().unwrap();
                    st.tracker.push_queue(t, 0);
                }
                if bridge2.on_frame_at(t) {
                    bridge2.flush_actions(|a| {
                        if matches!(a, PhaseAction::Report(_)) {
                            got_report = true;
                        }
                        true
                    });
                }
            }
            assert!(got_report, "expected calibrated report before hangup");

            // Now hang up mid-stream with NO further frames arriving!
            let wakes_before = wakes2.load(Ordering::SeqCst);
            hangup2.store(true, Ordering::Release);
            let _ = srv2.join();
            // The thread clears `active` first and wakes the stream last.
            assert!(
                wait_until(Duration::from_secs(2), || {
                    !bridge2.active.load(Ordering::Acquire)
                        && wakes2.load(Ordering::SeqCst) > wakes_before
                }),
                "mid-stream hangup must exit wl-vsync promptly and wake the stream"
            );
            assert!(
                !bridge2.is_polling_queue(),
                "baseline polling must resume immediately after hangup"
            );
            assert!(bridge2.fresh_clock(bridge2.now_ns()).is_none());
            let mut flushed = Vec::new();
            bridge2.flush_actions(|a| {
                flushed.push(a);
                true
            });
            assert_eq!(
                flushed,
                vec![PhaseAction::Release],
                "hangup during video pause must emit a single Release"
            );
            assert!(!driver2.stop());

            // Part 3: Immediate reconnect right after mid-stream hangup succeeds cleanly.
            let (client3, server3) = UnixStream::pair().expect("pair 3");
            let stop3 = Arc::new(AtomicBool::new(false));
            let srv3 = spawn_mock_compositor(
                server3,
                MockBehavior::Tick {
                    period: Duration::from_micros(16_667),
                    hangup_flag: Arc::new(AtomicBool::new(false)),
                    paused: Arc::new(AtomicBool::new(false)),
                },
                stop3.clone(),
            );
            let driver3 = PhaseDriver::start_for_test(
                PhaseConfig {
                    stream_fps: 120,
                    screen_rate_x100: 12_000,
                },
                Duration::from_secs(2),
                connect_stream(client3),
                Arc::new(|| Some(0)),
                |_, _| {},
                || {},
            )
            .expect("driver 3");
            let bridge3 = driver3.bridge().clone();
            assert!(
                wait_until(Duration::from_secs(3), || {
                    bridge3.fresh_clock(bridge3.now_ns()).is_some() && bridge3.is_polling_queue()
                }),
                "immediate reconnect after mid-stream hangup must lock cleanly"
            );
            assert!(!driver3.stop());
            stop3.store(true, Ordering::Release);
            let _ = srv3.join();
        }

        #[test]
        fn ndl_delayed_render_buffer_teardown_keeps_load_pinned() {
            use crate::ndl::VIDEO_H265;
            use crate::ndl::test_support::{
                BLOCK_RENDER_BUFFER, RENDER_BUFFER_IN_FLIGHT, TEST_LOCK, UNLOAD_CALLS,
                UNLOAD_SAW_RENDER_BUFFER_IN_FLIGHT, fake_ndl,
            };

            let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let ndl = Arc::new(fake_ndl());
            let generation = ndl.load(3840, 2160, VIDEO_H265, 2).expect("load");
            BLOCK_RENDER_BUFFER.store(true, Ordering::SeqCst);

            let (client, server) = UnixStream::pair().expect("unix socket pair");
            let stop_server = Arc::new(AtomicBool::new(false));
            let srv = spawn_mock_compositor(server, MockBehavior::NoCallbacks, stop_server.clone());

            let post_stop_samples = Arc::new(AtomicUsize::new(0));
            let stop_started = Arc::new(AtomicBool::new(false));
            let post_stop_cb = post_stop_samples.clone();
            let stop_started_cb = stop_started.clone();
            let ndl_read = ndl.clone();

            let driver = Arc::new(
                PhaseDriver::start_for_test(
                    PhaseConfig {
                        stream_fps: 120,
                        screen_rate_x100: 12_000,
                    },
                    Duration::from_secs(2),
                    connect_stream(client),
                    Arc::new(move || ndl_read.render_buffer_for(generation)),
                    move |_depth, _took| {
                        if stop_started_cb.load(Ordering::Acquire) {
                            post_stop_cb.fetch_add(1, Ordering::SeqCst);
                        }
                    },
                    || {},
                )
                .expect("driver start"),
            );

            // Seed a fresh clock so `ndl-qpoll` immediately issues `ndl.render_buffer()`, which
            // blocks inside the fake C symbol while holding `ndl.state.read()`.
            let now = driver.bridge().now_ns();
            driver.bridge().update_clock(VsyncClock {
                anchor_ns: now,
                period_ns: 8_333_333,
                updated_ns: now,
            });
            assert!(
                wait_until(Duration::from_secs(2), || {
                    RENDER_BUFFER_IN_FLIGHT.load(Ordering::SeqCst) > 0
                }),
                "ndl-qpoll must enter delayed render_buffer() query"
            );

            // Start BOTH driver teardown and NDL unload concurrently while the query is delayed.
            stop_started.store(true, Ordering::Release);
            let driver_stop = driver.clone();
            let stop_thread = std::thread::spawn(move || driver_stop.stop());
            let ndl_unload = ndl.clone();
            let unload_thread =
                std::thread::spawn(move || ndl_unload.unload_generation(generation));

            // While the synchronous NDL query is delayed, the load MUST stay pinned (unload blocked).
            std::thread::sleep(Duration::from_millis(40));
            assert_eq!(
                UNLOAD_CALLS.load(Ordering::SeqCst),
                0,
                "NDL unload must wait while delayed render_buffer() pins the load"
            );

            // A stuck query must not strand the stop worker.
            assert!(wait_until(Duration::from_secs(1), || stop_thread.is_finished()));
            // Release the delayed reply: both stop() and unload_generation() must finish cleanly
            // without ever unloading mid-query or forwarding the late sample after stop.
            BLOCK_RENDER_BUFFER.store(false, Ordering::SeqCst);
            assert!(!stop_thread.join().expect("stop join"));
            assert!(unload_thread.join().expect("unload join"));
            assert!(!UNLOAD_SAW_RENDER_BUFFER_IN_FLIGHT.load(Ordering::SeqCst));
            assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
            assert_eq!(
                post_stop_samples.load(Ordering::SeqCst),
                0,
                "late render_buffer() reply after stop must be discarded"
            );

            stop_server.store(true, Ordering::Release);
            let _ = srv.join();
        }
    }
}
