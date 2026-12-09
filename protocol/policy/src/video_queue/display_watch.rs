//! Display queue watch (Nightjar issue 7) and deadline present scheduler lateness window /
//! counters.

/// Lowest latency, Balanced, and Smoothest (relative-only): detects a buffer too many in the
/// display's queue (Nightjar issue 7) from render callback waits and drops one frame so the
/// display gives the buffer back.
#[derive(Debug, Clone)]
pub struct DisplayQueueWatch {
    enabled: bool,
    relative_only: bool,
    refresh_ns: i64,

    waits: [i64; Self::MAX_WAITS],
    count: usize,
    second_start_ns: i64,
    medians: [i64; Self::LEVEL_SECONDS],
    median_count: usize,

    floor_ns: i64,
    floor_known: bool,
    over_seconds: i32,
    steady_seconds: i32,
    steady_level_ns: i64,

    drop_due: bool,
    probe: bool,
    drop_level_ns: i64,
    checking: bool,
    checking_probe: bool,
    check_from_ns: i64,
    last_drop_ns: i64,
    drop_times: [i64; Self::DROP_WINDOW_MAX],
    drop_time_next: usize,
    drop_time_count: usize,
    consecutive_misses: u32,
    recoveries: u32,
    backoff_step: u32,
    rearm_at_ns: i64,
    off: bool,

    last_render_ns: i64,
    replaced: i32,
    replaced_logged_ns: i64,
    event: Option<String>,
}

impl DisplayQueueWatch {
    pub const MAX_WAITS: usize = 1024;
    pub const SECOND_NS: i64 = 1_000_000_000;
    pub const MIN_FRAMES: usize = 10;
    pub const LEVEL_SECONDS: usize = 3;
    pub const SUSTAIN_SECONDS: i32 = 3;
    pub const MARGIN_NS: i64 = 1_000_000;
    pub const STEADY_SECONDS: i32 = 5;
    pub const PROBE_REFRESHES: f64 = 2.5;
    pub const MIN_GAP_NS: i64 = 10 * Self::SECOND_NS;
    pub const DROP_WINDOW_MAX: usize = 6;
    pub const DROP_WINDOW_NS: i64 = 10 * 60 * Self::SECOND_NS;
    pub const BACKOFF_NS: [i64; 3] = [
        60 * Self::SECOND_NS,
        120 * Self::SECOND_NS,
        300 * Self::SECOND_NS,
    ];
    pub const MAX_MISSES: u32 = 2;
    pub const MAX_WAIT_NS: i64 = 500_000_000;
    pub const REPLACED_LOG_NS: i64 = 10 * Self::SECOND_NS;

    pub fn new() -> Self {
        Self {
            enabled: false,
            relative_only: false,
            refresh_ns: 0,
            waits: [0; Self::MAX_WAITS],
            count: 0,
            second_start_ns: 0,
            medians: [0; Self::LEVEL_SECONDS],
            median_count: 0,
            floor_ns: i64::MAX,
            floor_known: false,
            over_seconds: 0,
            steady_seconds: 0,
            steady_level_ns: 0,
            drop_due: false,
            probe: false,
            drop_level_ns: 0,
            checking: false,
            checking_probe: false,
            check_from_ns: 0,
            last_drop_ns: 0,
            drop_times: [0; Self::DROP_WINDOW_MAX],
            drop_time_next: 0,
            drop_time_count: 0,
            consecutive_misses: 0,
            recoveries: 0,
            backoff_step: 0,
            rearm_at_ns: 0,
            off: false,
            last_render_ns: 0,
            replaced: 0,
            replaced_logged_ns: 0,
            event: None,
        }
    }

    pub fn applies(
        setting_on: bool,
        latency_or_balanced: bool,
        scheduled: bool,
        render_callbacks: bool,
        vrr: bool,
        stream_frame_rate_milli_hz: i32,
        refresh_ns: i64,
    ) -> bool {
        if !setting_on
            || !latency_or_balanced
            || scheduled
            || !render_callbacks
            || vrr
            || refresh_ns <= 0
            || stream_frame_rate_milli_hz <= 0
        {
            return false;
        }
        let frame_interval_ns = 1_000_000_000_000_i64 / i64::from(stream_frame_rate_milli_hz);
        i128::from(frame_interval_ns) <= i128::from(refresh_ns) + i128::from(refresh_ns / 50)
    }

    pub fn configure(&mut self, enabled: bool, refresh_ns: i64) {
        self.configure_mode(enabled, refresh_ns, false);
    }

    /// Configures the watch; `relative_only` skips the blind startup probe so Smoothest mode
    /// incurs zero drops when healthy while still catching sustained +1 buffer buildup above floor.
    pub fn configure_mode(&mut self, enabled: bool, refresh_ns: i64, relative_only: bool) {
        if enabled == self.enabled
            && refresh_ns == self.refresh_ns
            && relative_only == self.relative_only
        {
            return;
        }
        let was_enabled = self.enabled;
        let prev_refresh_ns = self.refresh_ns;
        self.enabled = enabled;
        self.refresh_ns = refresh_ns;
        self.relative_only = relative_only;
        self.reset();
        if enabled && was_enabled && refresh_ns != prev_refresh_ns {
            self.event = Some(format!(
                "Display queue: refresh now {:.2} ms, starting over",
                refresh_ns as f64 / 1e6
            ));
        }
    }

    pub fn on_rendered(&mut self, wait_ns: i64, render_ns: i64) {
        if !self.enabled {
            return;
        }
        if self.last_render_ns != 0 && render_ns <= self.last_render_ns {
            self.replaced += 1;
            if self.replaced_logged_ns == 0
                || i128::from(render_ns) - i128::from(self.replaced_logged_ns)
                    >= i128::from(Self::REPLACED_LOG_NS)
            {
                self.replaced_logged_ns = render_ns;
                self.event = Some(format!(
                    "Display queue: a frame reported {:.1} ms before the previous one (wait {:.1} ms) was replaced in the display's queue ({} this stream)",
                    (i128::from(self.last_render_ns) - i128::from(render_ns)) as f64 / 1e6,
                    wait_ns as f64 / 1e6,
                    self.replaced
                ));
            }
            return;
        }
        self.last_render_ns = render_ns;
        if !(0..=Self::MAX_WAIT_NS).contains(&wait_ns) {
            return;
        }
        if self.count == 0 {
            self.second_start_ns = render_ns;
        }
        if self.count < Self::MAX_WAITS {
            self.waits[self.count] = wait_ns;
            self.count += 1;
        }
        if i128::from(render_ns) - i128::from(self.second_start_ns) >= i128::from(Self::SECOND_NS) {
            if self.count >= Self::MIN_FRAMES {
                let n = self.count.min(Self::MAX_WAITS);
                let mut sorted = [0i64; Self::MAX_WAITS];
                sorted[..n].copy_from_slice(&self.waits[..n]);
                sorted[..n].sort_unstable();
                let second_median = sorted[n / 2];
                self.on_second(second_median, render_ns);
            }
            self.count = 0;
        }
    }

    pub fn take_drop(&mut self, now_ns: i64) -> bool {
        if !self.enabled || !self.drop_due {
            return false;
        }
        self.drop_due = false;
        self.drop_times[self.drop_time_next] = now_ns;
        self.drop_time_next = (self.drop_time_next + 1) % Self::DROP_WINDOW_MAX;
        self.drop_time_count = (self.drop_time_count + 1).min(Self::DROP_WINDOW_MAX);
        self.last_drop_ns = now_ns;
        self.checking = true;
        self.checking_probe = self.probe;
        self.check_from_ns = self.drop_level_ns;
        self.count = 0;
        self.median_count = 0;
        true
    }

    pub fn take_event(&mut self) -> Option<String> {
        self.event.take()
    }

    fn reset(&mut self) {
        self.count = 0;
        self.median_count = 0;
        self.floor_ns = i64::MAX;
        self.floor_known = false;
        self.over_seconds = 0;
        self.steady_seconds = 0;
        self.steady_level_ns = 0;
        self.drop_due = false;
        self.checking = false;
        self.last_drop_ns = 0;
        self.drop_times = [0; Self::DROP_WINDOW_MAX];
        self.drop_time_next = 0;
        self.drop_time_count = 0;
        self.consecutive_misses = 0;
        self.recoveries = 0;
        self.backoff_step = 0;
        self.rearm_at_ns = 0;
        self.off = false;
        self.last_render_ns = 0;
        self.replaced = 0;
        self.replaced_logged_ns = 0;
    }

    fn rate_limited(&self, now_ns: i64) -> bool {
        if self.rearm_at_ns != 0 && now_ns < self.rearm_at_ns {
            return true;
        }
        if self.last_drop_ns != 0
            && i128::from(now_ns) - i128::from(self.last_drop_ns) < i128::from(Self::MIN_GAP_NS)
        {
            return true;
        }
        if self.drop_time_count >= Self::DROP_WINDOW_MAX {
            let oldest = self.drop_times[self.drop_time_next];
            if i128::from(now_ns) - i128::from(oldest) < i128::from(Self::DROP_WINDOW_NS) {
                return true;
            }
        }
        false
    }

    fn on_second(&mut self, second_median_ns: i64, now_ns: i64) {
        self.medians[self.median_count % Self::LEVEL_SECONDS] = second_median_ns;
        self.median_count += 1;
        if self.median_count < Self::LEVEL_SECONDS || self.off {
            return;
        }
        let mut sorted = self.medians;
        sorted.sort_unstable();
        let level = sorted[Self::LEVEL_SECONDS / 2];
        if self.checking {
            self.checking = false;
            if i128::from(level) <= i128::from(self.check_from_ns) - i128::from(self.refresh_ns / 2)
            {
                self.recoveries = self.recoveries.saturating_add(1);
                self.consecutive_misses = 0;
                self.backoff_step = 0;
                self.rearm_at_ns = 0;
                self.event = Some(format!(
                    "Display queue: wait {:.1} -> {:.1} ms after one dropped frame: the display held a buffer too many",
                    self.check_from_ns as f64 / 1e6,
                    level as f64 / 1e6
                ));
                if self.checking_probe {
                    self.floor_ns = level;
                    self.floor_known = false;
                } else {
                    self.floor_ns = self.floor_ns.min(level);
                }
            } else {
                if self.checking_probe || self.recoveries == 0 {
                    self.floor_ns = level;
                    self.floor_known = true;
                }
                let mut backoff_secs = None;
                if !self.checking_probe {
                    self.consecutive_misses = self.consecutive_misses.saturating_add(1);
                    if self.consecutive_misses >= Self::MAX_MISSES {
                        if self.recoveries == 0 {
                            self.off = true;
                        } else {
                            let idx = (self.backoff_step as usize).min(Self::BACKOFF_NS.len() - 1);
                            let backoff_ns = Self::BACKOFF_NS[idx];
                            self.backoff_step = self.backoff_step.saturating_add(1);
                            self.rearm_at_ns = now_ns.saturating_add(backoff_ns);
                            backoff_secs = Some(backoff_ns / Self::SECOND_NS);
                        }
                    }
                }
                let suffix = if self.off {
                    "; this display's wait does not follow its queue, no more drops this stream"
                        .to_string()
                } else if let Some(secs) = backoff_secs {
                    format!("; backing off for {secs} s")
                } else {
                    String::new()
                };
                self.event = Some(format!(
                    "Display queue: wait {:.1} -> {:.1} ms after one dropped frame: no buffer too many{}",
                    self.check_from_ns as f64 / 1e6,
                    level as f64 / 1e6,
                    suffix
                ));
            }
            self.over_seconds = 0;
            self.steady_seconds = 0;
            self.steady_level_ns = level;
            return;
        }
        self.floor_ns = self.floor_ns.min(level);
        if self.recoveries > 0
            && i128::from(level) < i128::from(self.floor_ns) + i128::from(self.refresh_ns / 4)
        {
            self.consecutive_misses = 0;
            self.backoff_step = 0;
            self.rearm_at_ns = 0;
        }
        // A +1-buffer steady state can sit just under one full refresh above the learned floor
        // (e.g. Shield TV Pro +16.4 ms at 16.67 ms refresh, nightjar#7); 3/4 of a refresh catches
        // it while SUSTAIN_SECONDS + MAX_MISSES guard against transient jitter or drift.
        self.over_seconds = if i128::from(level)
            >= i128::from(self.floor_ns) + (i128::from(self.refresh_ns) * 3) / 4
        {
            self.over_seconds + 1
        } else {
            0
        };
        if (i128::from(level) - i128::from(self.steady_level_ns)).abs()
            <= i128::from(self.refresh_ns / 4)
        {
            self.steady_seconds += 1;
        } else {
            self.steady_seconds = 0;
            self.steady_level_ns = level;
        }

        let (why, as_probe) = if self.over_seconds >= Self::SUSTAIN_SECONDS {
            (
                format!(
                    "{:.1} ms over its lowest level, {:.1} ms",
                    (i128::from(level) - i128::from(self.floor_ns)) as f64 / 1e6,
                    self.floor_ns as f64 / 1e6
                ),
                false,
            )
        } else if !self.relative_only
            && !self.floor_known
            && self.steady_seconds >= Self::STEADY_SECONDS
            && (level as f64) >= Self::PROBE_REFRESHES * (self.refresh_ns as f64)
        {
            (
                format!(
                    "steady at {:.1} refreshes, its own level not known yet",
                    level as f64 / self.refresh_ns as f64
                ),
                true,
            )
        } else {
            return;
        };

        if self.drop_due || self.rate_limited(now_ns) {
            return;
        }
        self.drop_due = true;
        self.probe = as_probe;
        self.drop_level_ns = level;
        self.event = Some(format!(
            "Display queue: wait {:.1} ms ({}; refresh {:.2} ms): dropping one frame so the display gives back a buffer",
            level as f64 / 1e6,
            why,
            self.refresh_ns as f64 / 1e6
        ));
    }
}

impl Default for DisplayQueueWatch {
    fn default() -> Self {
        Self::new()
    }
}

/// Lateness window (128-sample p97 + margin) and diagnostic counters for [`PresentScheduler`].
#[derive(Debug, Clone)]
pub struct PresentSchedulerState {
    lateness: [i64; Self::WINDOW],
    sorted: [i64; Self::WINDOW],
    count: usize,
    next: usize,
    first_host_us: i64,
    last_host_us: i64,
    late_dropped: i64,
    governor_dropped: i64,
    cap_dropped: i64,
    cap_held: i64,
    planned: i64,
    shared: i64,
}

impl PresentSchedulerState {
    pub const WINDOW: usize = 128;
    pub const PERCENTILE: usize = 97;
    pub const MARGIN_US: i64 = 500;
    pub const MIN_SAMPLES: usize = 32;
    pub const WARMUP_US: i64 = 250_000;
    const DISCONTINUITY_US: i64 = 10_000_000;

    pub fn new() -> Self {
        Self {
            lateness: [0; Self::WINDOW],
            sorted: [0; Self::WINDOW],
            count: 0,
            next: 0,
            first_host_us: i64::MIN,
            last_host_us: i64::MIN,
            late_dropped: 0,
            governor_dropped: 0,
            cap_dropped: 0,
            cap_held: 0,
            planned: 0,
            shared: 0,
        }
    }

    /// Forget the lateness window, for example after a decoder flush; counters stay.
    pub fn reset(&mut self) {
        self.count = 0;
        self.next = 0;
        self.first_host_us = i64::MIN;
        self.last_host_us = i64::MIN;
    }

    /// Notes a frame whose host time is `host_us` (non-negative) and ready time is `ready_ns`, and
    /// returns whether it is behind the game's cadence by more than half of `content_interval_ns`.
    pub fn is_late(&mut self, host_us: i64, ready_ns: i64, content_interval_ns: i64) -> bool {
        if host_us < 0 {
            return false;
        }
        let behind_us = (ready_ns / 1000).wrapping_sub(host_us);
        if self.last_host_us != i64::MIN
            && (i128::from(host_us) - i128::from(self.last_host_us)).abs()
                > i128::from(Self::DISCONTINUITY_US)
        {
            self.reset();
        }
        self.last_host_us = host_us;
        if self.first_host_us == i64::MIN {
            self.first_host_us = host_us;
        }
        let mut late = false;
        if self.count >= Self::MIN_SAMPLES
            && i128::from(host_us) - i128::from(self.first_host_us) >= i128::from(Self::WARMUP_US)
        {
            let delay_us = i128::from(self.percentile()) + i128::from(Self::MARGIN_US);
            late = i128::from(behind_us) - delay_us > i128::from(content_interval_ns / 2000);
        }
        if self.count == Self::WINDOW {
            let evicted = self.lateness[self.next];
            let remove_at = self.sorted[..self.count]
                .binary_search(&evicted)
                .unwrap_or_else(|i| i.min(self.count - 1));
            self.sorted.copy_within(remove_at + 1..self.count, remove_at);
            let live = self.count - 1;
            let insert_at = self.sorted[..live]
                .binary_search(&behind_us)
                .unwrap_or_else(|i| i);
            self.sorted.copy_within(insert_at..live, insert_at + 1);
            self.sorted[insert_at] = behind_us;
        } else {
            let insert_at = self.sorted[..self.count]
                .binary_search(&behind_us)
                .unwrap_or_else(|i| i);
            self.sorted.copy_within(insert_at..self.count, insert_at + 1);
            self.sorted[insert_at] = behind_us;
        }
        self.lateness[self.next] = behind_us;
        self.next = (self.next + 1) % Self::WINDOW;
        self.count = (self.count + 1).min(Self::WINDOW);
        late
    }

    /// Whether a late frame is replaced by the newer output already decoded. Never twice in a row.
    pub fn drop_late(late: bool, newer_available: bool, previous_dropped: bool) -> bool {
        late && newer_available && !previous_dropped
    }

    pub fn on_planned(&mut self, shares_vsync: bool) {
        self.planned += 1;
        if shares_vsync {
            self.shared += 1;
        }
    }

    pub fn on_late_dropped(&mut self) {
        self.late_dropped += 1;
    }

    pub fn on_governor_dropped(&mut self) {
        self.governor_dropped += 1;
    }

    pub fn on_cap_dropped(&mut self) {
        self.cap_dropped += 1;
    }

    pub fn on_cap_held(&mut self) {
        self.cap_held += 1;
    }

    pub fn late_dropped(&self) -> i64 {
        self.late_dropped
    }

    pub fn governor_dropped(&self) -> i64 {
        self.governor_dropped
    }

    pub fn cap_dropped(&self) -> i64 {
        self.cap_dropped
    }

    pub fn cap_held(&self) -> i64 {
        self.cap_held
    }

    pub fn overlay_line(&self) -> Option<String> {
        if self.planned == 0 {
            return None;
        }
        Some(format!(
            "Scheduler: shared vsync {:.1}% | late dropped {} | queue dropped {} | compositor held {}",
            100.0 * self.shared as f64 / self.planned as f64,
            self.late_dropped,
            self.governor_dropped + self.cap_dropped,
            self.cap_held
        ))
    }

    fn percentile(&self) -> i64 {
        self.sorted[(self.count - 1) * Self::PERCENTILE / 100]
    }
}

impl Default for PresentSchedulerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH_NS: i64 = 16_683_000;
    const MS: i64 = 1_000_000;

    fn step_until_drop(
        watch: &mut DisplayQueueWatch,
        seconds: usize,
        wait_ns: i64,
        render_ns: &mut i64,
    ) -> bool {
        let frames = (seconds as f64 * 1e9 / REFRESH_NS as f64).round() as usize;
        for _ in 0..frames {
            *render_ns += REFRESH_NS;
            let handoff = *render_ns - wait_ns;
            if watch.take_drop(handoff) {
                return true;
            }
            watch.on_rendered(*render_ns - handoff, *render_ns);
        }
        false
    }

    fn step_count_drops(
        watch: &mut DisplayQueueWatch,
        seconds: usize,
        wait_ns: i64,
        render_ns: &mut i64,
    ) -> usize {
        let frames = (seconds as f64 * 1e9 / REFRESH_NS as f64).round() as usize;
        let mut drops = 0;
        for _ in 0..frames {
            *render_ns += REFRESH_NS;
            let handoff = *render_ns - wait_ns;
            if watch.take_drop(handoff) {
                drops += 1;
                continue;
            }
            watch.on_rendered(*render_ns - handoff, *render_ns);
        }
        drops
    }

    #[test]
    fn more_than_512_waits_in_one_second_does_not_panic() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure(true, MS);
        let mut render_ns = 10_000 * MS;
        // 801 frames in 1 second (> 512, < MAX_WAITS).
        for _ in 0..805 {
            render_ns += 1_250_000;
            watch.on_rendered(2 * MS, render_ns);
        }
        // > MAX_WAITS frames in 1 second (1500 frames @ 0.7 ms spacing) caps cleanly at MAX_WAITS.
        for _ in 0..1500 {
            render_ns += 700_000;
            watch.on_rendered(2 * MS, render_ns);
        }
        assert!(!watch.take_drop(render_ns));
        assert!(watch.take_event().is_none());
    }

    #[test]
    fn proven_display_resets_consecutive_misses_and_backs_off_instead_of_disabling() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure(true, REFRESH_NS);
        let mut t = 100_000 * MS;

        // Establish 30 ms floor and prove the display tracks queue depth (recoveries = 1).
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 10, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 5, 30 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("held a buffer too many"));

        // Miss 1 followed by an effective recovery resets consecutive_misses to 0.
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let miss1 = watch.take_event().unwrap();
        assert!(miss1.contains("no buffer too many"), "{miss1}");
        assert!(!miss1.contains("backing off"), "{miss1}");
        assert!(!miss1.contains("no more drops"), "{miss1}");

        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 5, 30 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("held a buffer too many"));

        // Two consecutive misses enter 60 s backoff instead of disabling permanently.
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let after_reset_miss1 = watch.take_event().unwrap();
        assert!(!after_reset_miss1.contains("backing off"), "{after_reset_miss1}");

        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let miss2 = watch.take_event().unwrap();
        assert!(miss2.contains("backing off for 60 s"), "{miss2}");
        assert!(!miss2.contains("no more drops"), "{miss2}");

        // Silent during backoff, then drops and recovers once 60 s elapses.
        assert_eq!(step_count_drops(&mut watch, 50, 48 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 20, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 5, 30 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("held a buffer too many"));
    }

    #[test]
    fn proven_display_escalates_backoff_and_resets_on_natural_return() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure(true, REFRESH_NS);
        let mut t = 100_000 * MS;

        // Prove display (drop 1).
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 10, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 5, 30 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("held a buffer too many"));

        // Miss 1 (drop 2) and Miss 2 (drop 3) -> 60 s backoff.
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let _ = watch.take_event();

        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("backing off for 60 s"));

        // After 60 s, Miss 3 (drop 4) escalates to 120 s backoff.
        assert_eq!(step_count_drops(&mut watch, 50, 48 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 20, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("backing off for 120 s"));
        assert_eq!(step_count_drops(&mut watch, 50, 48 * MS, &mut t), 0);

        // Wait naturally returns below floor + refresh/4 -> resets backoff immediately.
        assert_eq!(step_count_drops(&mut watch, 10, 31 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 12, 48 * MS, &mut t));
    }

    #[test]
    fn sliding_window_rate_limit_caps_six_per_ten_minutes_without_lifetime_cap() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure(true, REFRESH_NS);
        let mut t = 100_000 * MS;
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);

        for _ in 0..DisplayQueueWatch::DROP_WINDOW_MAX {
            assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
            let _ = watch.take_event();
            assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
            assert!(watch.take_event().unwrap().contains("held a buffer too many"));
        }

        // 7th drop inside the 10-minute window is suppressed.
        assert_eq!(step_count_drops(&mut watch, 30, 48 * MS, &mut t), 0);

        // Once the 10-minute window rolls past the oldest drop, recovery resumes (and exceeds 12 total).
        assert_eq!(step_count_drops(&mut watch, 600, 30 * MS, &mut t), 0);
        for _ in 0..DisplayQueueWatch::DROP_WINDOW_MAX {
            assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
            let _ = watch.take_event();
            assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        }
        assert_eq!(step_count_drops(&mut watch, 610, 30 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
    }

    #[test]
    fn relative_only_mode_skips_startup_probe_and_catches_extra_buffer() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let mut t = 100_000 * MS;

        // Healthy deep wait (60 ms > 2.5 refreshes) incurs zero drops in relative-only mode.
        assert_eq!(step_count_drops(&mut watch, 120, 60 * MS, &mut t), 0);
        assert!(watch.take_event().is_none());

        // Sustained +1 FIFO buffer buildup (+15 ms >= 0.75 * 16.683 ms) sheds 1 frame.
        assert!(step_until_drop(&mut watch, 12, 75 * MS, &mut t));
        assert!(watch.take_event().unwrap().contains("over its lowest level"));
        assert_eq!(step_count_drops(&mut watch, 5, 60 * MS, &mut t), 0);
        assert!(watch.take_event().unwrap().contains("held a buffer too many"));

        // Healthy again -> zero drops.
        assert_eq!(step_count_drops(&mut watch, 120, 60 * MS, &mut t), 0);
        assert!(watch.take_event().is_none());
    }
}
