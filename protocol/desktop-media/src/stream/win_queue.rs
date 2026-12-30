//! Recover a refresh left in a matched-rate Windows flip chain. Time spent in Present
//! is ambiguous. Use only a continuous run of DXGI's actual display times.

use crate::config::{FramePacing, Settings};
use crate::timing_csv::Flip;

#[derive(Default)]
pub(super) struct QueuedFlip {
    ready: [(u32, u64); 4],
    issued: u32,
    last: Option<Sample>,
    window: Window,
    drain: Option<u64>,
    trial: Option<(u64, u64)>,
    retry_at: u64,
    failures: u8,
}

#[derive(Default)]
struct Window {
    start: u64,
    total: u64,
    pictures: u64,
}

impl Window {
    fn add(&mut self, at: u64, delay: u64, duration: u64) -> Option<u64> {
        if self.pictures == 0 {
            self.start = at;
        }
        self.total += delay;
        self.pictures += 1;
        (at.saturating_sub(self.start) >= duration).then(|| self.total / self.pictures)
    }
}

#[derive(Clone, Copy)]
struct Sample {
    count: u32,
    refresh: u32,
    ready: u64,
    shown: u64,
}

fn matched(settings: &Settings, fps_millihz: u32, hz: f32, using_vrr: bool) -> bool {
    let display = (hz * 1_000.0).round() as u32;
    settings.vsync
        && !using_vrr
        && !settings.frame_generation.on()
        && matches!(
            settings.frame_pacing,
            FramePacing::Balanced | FramePacing::Latency | FramePacing::Ultra
        )
        && fps_millihz != 0
        && display.abs_diff(fps_millihz) <= display / 100
}

impl QueuedFlip {
    /// Counts commonly lag one or two presents. Never pair a refresh with the
    /// current picture just because its statistics were read on this frame.
    fn sample(&mut self, flip: Flip, ready: u64, period: u64) -> Option<Sample> {
        let issued = flip.present_count;
        let count = flip.stat_present_count;
        let refresh = flip.stat_present_refresh;
        if issued != self.issued.wrapping_add(1) {
            self.ready = Default::default();
            self.last = None;
        }
        self.issued = issued;
        self.ready[issued as usize % 4] = (issued, ready);
        let (id, ready) = self.ready[count as usize % 4];
        if id != count || count == 0 || issued == 0 || refresh == 0 || flip.stat_sync_refresh == 0 {
            return None;
        }
        let behind = u64::from(flip.stat_sync_refresh.wrapping_sub(refresh));
        let shown = flip.stat_sync_us.checked_sub(behind * period)?;
        (shown >= ready).then_some(Sample {
            count,
            refresh,
            ready,
            shown,
        })
    }

    pub(super) fn observe(&mut self, flip: Flip, ready: u64, period: u64, deadline: u64) {
        let Some(s) = self.sample(flip, ready, period) else {
            self.last = None;
            self.window = Window::default();
            return;
        };
        // A missing flip, repeated refresh, phase step or resize starts the proof over.
        let Some(prev) = self.last.replace(s).filter(|prev| {
            s.count == prev.count.wrapping_add(1)
                && s.refresh == prev.refresh.wrapping_add(1)
                && s.shown.saturating_sub(prev.shown).abs_diff(period) < period / 4
                && s.ready > prev.ready
        }) else {
            self.window = Window::default();
            return;
        };
        let delay = s.shown - s.ready;
        if let Some((at, before)) = self.trial {
            if s.ready > at
                && let Some(after) = self.window.add(s.shown, delay, 1_000_000)
            {
                if after + period * 2 / 3 > before {
                    self.failed(at);
                } else {
                    self.failures = 0;
                }
                eprintln!(
                    "nightjar: pacing: decode to screen {before} to {after} us after leaving one picture out"
                );
                self.trial = None;
                self.window = Window::default();
            }
            return;
        }
        // A composed window can report two presents behind. We only want to
        // recover one. Each picture must have been ready for the previous scan,
        // with the usual lead and deadline, however unevenly the pictures came.
        let depth = flip.present_count.wrapping_sub(s.count);
        if !(1..=3).contains(&depth)
            || prev.shown.saturating_sub(s.ready) <= deadline + period / 4
            || self.failures == 3
        {
            self.window = Window::default();
        } else if let Some(mean) = self.window.add(s.shown, delay, 2_000_000)
            && s.shown >= self.retry_at
        {
            self.drain = Some(mean);
        }
    }

    fn failed(&mut self, at: u64) {
        self.failures += 1;
        self.retry_at = at + (5_000_000 << self.failures);
        if self.failures == 3 {
            eprintln!(
                "nightjar: pacing: three attempts without a confirmed saving, leaving this queue alone"
            );
        }
    }

    fn take(&mut self, now: u64, period: u64, eligible: bool, fresh: bool) -> bool {
        // The picture replacing the omitted one is not fresh. Keep measuring
        // that trial. Losing eligibility, e.g. opening the menu, cancels it.
        if !eligible && let Some((at, _)) = self.trial.take() {
            self.failed(at);
        }
        if !eligible || !fresh {
            self.last = None;
            self.window = Window::default();
            self.drain = None;
            return false;
        }
        let Some(before) = self.drain.take() else {
            return false;
        };
        self.window = Window::default();
        if self
            .last
            .is_none_or(|s| now.saturating_sub(s.shown) > 3 * period)
        {
            return false;
        }
        self.trial = Some((now, before));
        self.retry_at = now + 5_000_000;
        true
    }
}

#[cfg(target_os = "windows")]
impl super::Streaming {
    /// Return the picture to the ordinary no-wait retry path. A newer one
    /// supersedes it, but a desktop that stopped moving still gets its last one.
    pub(super) fn drain_queued_flip(&mut self, now: u64, fresh: bool) -> bool {
        use super::present::PacingMode;
        use std::sync::atomic::Ordering;
        let hz = self.plan.display.refresh_hz;
        let period = super::render::refresh_period_us(hz);
        let eligible = self.no_wait_present
            && self.pacer.mode == PacingMode::Vsync
            && self.vrr.held(self.pacer.mode) == 1
            && !self.skipped.must_wait()
            && self.skipped.hold().as_micros() < u128::from(period)
            && self.split.is_none()
            && !self.menu_visible
            && !super::win_modal::active()
            && matched(
                &self.settings,
                self.shared.fps_millihz.load(Ordering::Relaxed),
                hz,
                self.plan.vrr && self.vrr.display_vrr(),
            );
        if self.queued_flip.take(now, period, eligible, fresh) {
            self.skipped.draw_at(now + period + period / 2);
            eprintln!(
                "nightjar: pacing: DXGI shows a spare refresh, letting the next picture replace this one at {now} us"
            );
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FrameGeneration;
    #[test]
    fn only_a_fixed_screen_at_the_stream_rate_without_generation_is_eligible() {
        let mut s = Settings {
            vsync: true,
            vrr: true,
            frame_generation: FrameGeneration::Off,
            frame_pacing: FramePacing::Balanced,
            ..Settings::default()
        };
        for fps in [0, 60_000, 90_000, 121_201, 144_000] {
            assert!(!matched(&s, fps, 120.0, false));
        }
        assert!(matched(&s, 120_000, 120.0, false));
        assert!(matched(&s, 119_880, 120.0, false));
        assert!(matched(&s, 120_000, 119.88, false));
        assert!(matched(&s, 60_000, 59.94, false));
        for mode in [FramePacing::Smoothness, FramePacing::CapFps] {
            s.frame_pacing = mode;
            assert!(!matched(&s, 120_000, 120.0, false));
        }
        s.frame_pacing = FramePacing::Latency;
        assert!(matched(&s, 120_000, 120.0, false));
        assert!(!matched(&s, 120_000, 120.0, true));
        s.vsync = false;
        assert!(!matched(&s, 120_000, 120.0, false));
        s.vsync = true;
        s.frame_generation = FrameGeneration::Own;
        assert!(!matched(&s, 120_000, 120.0, false));
    }

    #[test]
    fn vrr_requested_allows_the_fixed_or_windowed_fallback_only() {
        use crate::stream::present::{PacingMode, VrrPacing, VrrSync};
        use crate::stream::scanline::{RaceCapability, Reason, Verdict};
        let settings = Settings {
            vsync: true,
            vrr: true,
            frame_pacing: FramePacing::Balanced,
            ..Settings::default()
        };
        for reason in [Reason::NoVrr, Reason::Windowed] {
            let mut mode = PacingMode::HostTimes;
            let mut vrr = VrrPacing::new(true, PacingMode::Vsync, VrrSync::Present1, mode);
            assert!(!matched(&settings, 120_000, 120.0, vrr.display_vrr()));
            let off = Verdict::Off(
                reason,
                RaceCapability {
                    tearing: true,
                    vrr: false,
                    flip_inferred: false,
                    scanline: true,
                },
            );
            vrr.step(&mut mode, Some(&off), 0);
            assert_eq!(mode, PacingMode::Vsync);
            assert!(matched(&settings, 120_000, 120.0, vrr.display_vrr()));
        }
    }

    #[test]
    fn queue_depth_two_needs_one_spare_scan_even_when_arrivals_vary() {
        let mut q = QueuedFlip::default();
        for n in 3..=207_u32 {
            let now = 1_000_000 + u64::from(n) * 10_000;
            let ready = now - if n % 2 == 0 { 0 } else { 4_000 };
            q.observe(
                Flip {
                    present_count: n,
                    stat_present_count: n - 2,
                    stat_present_refresh: n,
                    stat_sync_refresh: n,
                    stat_sync_us: now,
                    ..Default::default()
                },
                ready,
                10_000,
                5_000,
            );
        }
        assert!(q.take(3_080_000, 10_000, true, true));
    }

    #[test]
    fn cancelling_three_measurements_stops_further_attempts() {
        let mut q = QueuedFlip::default();
        let mut tries = 0;
        for n in 1..=8_000 {
            if tell(&mut q, n, 25_000) {
                tries += 1;
                assert!(!q.take(0, 10_000, true, false));
                assert!(q.trial.is_some());
                assert!(!q.take(0, 10_000, false, true));
            }
        }
        assert_eq!((tries, q.failures), (3, 3));
    }

    fn tell(q: &mut QueuedFlip, count: u32, delay: u64) -> bool {
        let now = u64::from(count) * 10_000 + 1_000_000;
        let drain = q.take(now, 10_000, true, true);
        q.observe(
            Flip {
                present_count: count,
                stat_present_count: count - 1,
                stat_present_refresh: count + 5,
                stat_sync_refresh: count + 5,
                stat_sync_us: now - 10_000 + delay,
                ..Default::default()
            },
            now,
            10_000,
            5_000,
        );
        drain
    }

    #[test]
    fn only_continuous_statistics_with_a_whole_spare_refresh_count() {
        let mut q = QueuedFlip::default();
        for n in 1..=250 {
            assert!(!tell(&mut q, n, 16_000));
        }
        for n in 251..400 {
            assert!(!tell(&mut q, n, 25_000));
        }
        q.observe(Flip::default(), 0, 10_000, 5_000);
        for n in 401..=580 {
            assert!(!tell(&mut q, n, 25_000));
        }
        for n in 600..=800 {
            assert!(!tell(&mut q, n, 25_000));
        }
        assert!((801..=806).any(|n| tell(&mut q, n, 25_000)));
    }

    #[test]
    fn a_confirmed_saving_clears_earlier_failures() {
        let mut q = QueuedFlip::default();
        for n in 1..=1_480 {
            let delay = if n > 1_210 { 15_000 } else { 25_000 };
            tell(&mut q, n, delay);
            if n == 1_200 {
                assert_eq!(q.failures, 1);
            }
        }
        assert_eq!(q.failures, 0);
    }

    #[test]
    fn a_saving_counts_as_success_but_three_failed_attempts_end_recovery() {
        let mut q = QueuedFlip::default();
        let mut attempts = Vec::new();
        for n in 1..=6_000 {
            let delay = if (210..=360).contains(&n) {
                15_000
            } else {
                25_000
            };
            if tell(&mut q, n, delay) {
                attempts.push(n);
            }
        }
        assert_eq!(q.failures, 3);
        assert_eq!(attempts.len(), 4);
        for (pair, min_gap) in attempts.windows(2).zip([500, 1000, 2000]) {
            assert!(pair[1] - pair[0] >= min_gap);
        }
        assert!(!q.take(80_000_000, 10_000, false, true));
        assert_eq!(q.failures, 3);
    }
}
