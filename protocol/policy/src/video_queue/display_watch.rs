//! Display queue watch (Nightjar issue 7) and deadline present scheduler lateness window /
//! counters.

/// Low latency, Balanced, and Smoothest (relative-only): detects a buffer too many in the
/// display's queue (Nightjar issue 7) from render callback waits and drops one frame so the
/// display gives the buffer back.
#[derive(Debug, Clone)]
pub struct DisplayQueueWatch {
    enabled: bool,
    relative_only: bool,
    refresh_ns: i64,

    // The same frames and window boundaries, with independent medians for the two clocks.
    waits: [i64; Self::MAX_WAITS],
    handoff_waits: [i64; Self::MAX_WAITS],
    count: usize,
    second_start_ns: i64,
    medians: [i64; Self::LEVEL_SECONDS],
    handoff_medians: [i64; Self::LEVEL_SECONDS],
    median_count: usize,

    floor_ns: i64,
    /// The lowest level really measured; [`Self::floor_ns`] rises above it by little.
    lowest_ns: i64,
    floor_known: bool,
    over_seconds: i32,
    over_from_ns: i64,
    steady_seconds: i32,
    steady_level_ns: i64,

    drop_due: bool,
    probe: bool,
    drop_level_ns: i64,
    checking: bool,
    checking_probe: bool,
    check_from_ns: i64,
    last_drop_ns: i64,
    /// The level after the newest drop, while it helped and has not yet lasted.
    relief_level_ns: Option<i64>,
    drop_times: [i64; Self::DROP_WINDOW_MAX],
    drop_time_next: usize,
    drop_time_count: usize,
    consecutive_misses: u32,
    recoveries: u32,
    backoff_step: u32,
    rearm_at_ns: i64,
    off: bool,

    /// The newest drop was for a wait far over the lowest level, at a time when the limits allowed
    /// no other.
    checking_far: bool,
    far_misses: u32,
    far_backoff_step: u32,
    far_rearm_at_ns: i64,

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
    /// So many drops far over the lowest level without an effect that lasts, and the next waits for
    /// [`Self::BACKOFF_NS`]. One of them may miss only because a picture was held meanwhile.
    pub const MAX_FAR_MISSES: u32 = 3;
    /// Part of a refresh, 0.2 ms at 60 Hz: twice the drift seen, and slow against a growing queue.
    const FLOOR_RISE_PER_SECOND: i64 = 80;
    /// The part of a refresh it may rise in all. With the 3/4 a longer wait has to reach, that is the
    /// one refresh a drop takes back.
    const FLOOR_RISE_MOST: i64 = 4;
    /// In relative-only mode a longer wait has to last this long: enough to see whether it falls.
    const RELATIVE_SUSTAIN_SECONDS: i32 = 4;
    /// A wait that fell by this part of a refresh meanwhile is falling, and needs no drop.
    const FALLING: i64 = 16;

    pub fn new() -> Self {
        Self {
            enabled: false,
            relative_only: false,
            refresh_ns: 0,
            waits: [0; Self::MAX_WAITS],
            handoff_waits: [0; Self::MAX_WAITS],
            count: 0,
            second_start_ns: 0,
            medians: [0; Self::LEVEL_SECONDS],
            handoff_medians: [0; Self::LEVEL_SECONDS],
            median_count: 0,
            floor_ns: i64::MAX,
            lowest_ns: i64::MAX,
            floor_known: false,
            over_seconds: 0,
            over_from_ns: 0,
            steady_seconds: 0,
            steady_level_ns: 0,
            drop_due: false,
            probe: false,
            drop_level_ns: 0,
            checking: false,
            checking_probe: false,
            check_from_ns: 0,
            last_drop_ns: 0,
            relief_level_ns: None,
            drop_times: [0; Self::DROP_WINDOW_MAX],
            drop_time_next: 0,
            drop_time_count: 0,
            consecutive_misses: 0,
            recoveries: 0,
            backoff_step: 0,
            rearm_at_ns: 0,
            off: false,
            checking_far: false,
            far_misses: 0,
            far_backoff_step: 0,
            far_rearm_at_ns: 0,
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
    ///
    /// Its waits run from each picture's plan, so the app's own hold is not in them, and on a screen
    /// that reports times before the plan they are below 0. The clock of the plan and the screen's
    /// can differ a little (nightjar#450, a Fire TV): the floor rises by
    /// [`Self::FLOOR_RISE_PER_SECOND`] up to [`Self::FLOOR_RISE_MOST`], and a wait that is falling by
    /// itself is left alone. A drop after which the wait stayed down for [`Self::MIN_GAP_NS`] does
    /// not count against [`Self::DROP_WINDOW_MAX`]: that Fire TV shows every thousandth picture twice
    /// and so needs one every 17 seconds for the whole stream.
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
        self.on_rendered_waits(wait_ns, wait_ns, render_ns);
    }

    /// The handoff can move a whole refresh against the planned slot at 1:1. Only a
    /// change in the wait from the plan is queue growth. Keep the full handoff wait
    /// for the blind startup probe and for checking whether that probe worked (#7).
    pub fn on_rendered_waits(&mut self, handoff_wait_ns: i64, wait_ns: i64, render_ns: i64) {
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
                    "Display queue: ignored non-increasing render timestamp ({:.1} ms behind last accepted timestamp, wait {:.1} ms) ({} this stream)",
                    (i128::from(self.last_render_ns) - i128::from(render_ns)) as f64 / 1e6,
                    wait_ns as f64 / 1e6,
                    self.replaced
                ));
            }
            return;
        }
        self.last_render_ns = render_ns;
        // A display may report a time before the plan, even with a valid handoff.
        if !(-Self::MAX_WAIT_NS..=Self::MAX_WAIT_NS).contains(&wait_ns)
            || (!self.relative_only && !(0..=Self::MAX_WAIT_NS).contains(&handoff_wait_ns))
        {
            return;
        }
        if self.count == 0 {
            self.second_start_ns = render_ns;
        }
        if self.count < Self::MAX_WAITS {
            self.waits[self.count] = wait_ns;
            self.handoff_waits[self.count] = handoff_wait_ns;
            self.count += 1;
        }
        if i128::from(render_ns) - i128::from(self.second_start_ns) >= i128::from(Self::SECOND_NS) {
            if self.count >= Self::MIN_FRAMES {
                let mid = self.count / 2;
                let wait = *self.waits[..self.count].select_nth_unstable(mid).1;
                let handoff = *self.handoff_waits[..self.count].select_nth_unstable(mid).1;
                self.on_second(wait, handoff, render_ns);
            }
            self.count = 0;
        }
    }

    pub fn take_drop(&mut self, now_ns: i64) -> bool {
        if !self.enabled || !self.drop_due {
            return false;
        }
        self.drop_due = false;
        if !self.checking_far {
            self.drop_times[self.drop_time_next] = now_ns;
            self.drop_time_next = (self.drop_time_next + 1) % Self::DROP_WINDOW_MAX;
            self.drop_time_count = (self.drop_time_count + 1).min(Self::DROP_WINDOW_MAX);
        }
        self.last_drop_ns = now_ns;
        self.relief_level_ns = None;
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
        self.lowest_ns = i64::MAX;
        self.floor_known = false;
        self.over_seconds = 0;
        self.steady_seconds = 0;
        self.steady_level_ns = 0;
        self.drop_due = false;
        self.checking = false;
        self.last_drop_ns = 0;
        self.relief_level_ns = None;
        self.drop_times = [0; Self::DROP_WINDOW_MAX];
        self.drop_time_next = 0;
        self.drop_time_count = 0;
        self.consecutive_misses = 0;
        self.recoveries = 0;
        self.backoff_step = 0;
        self.rearm_at_ns = 0;
        self.off = false;
        self.checking_far = false;
        self.lift_far_limits();
        self.last_render_ns = 0;
        self.replaced = 0;
        self.replaced_logged_ns = 0;
    }

    fn too_soon(&self, now_ns: i64) -> bool {
        self.last_drop_ns != 0
            && i128::from(now_ns) - i128::from(self.last_drop_ns) < i128::from(Self::MIN_GAP_NS)
    }

    /// Almost two refreshes over the lowest level, on a display that has given one back before.
    ///
    /// [`Self::rate_limited`] is there for a display that doesn't answer to a drop, but it also holds
    /// drops back on one that does (nightjar#450). The clock of that Fire TV slides against the plan,
    /// and every six minutes the wait is a refresh longer without anything queued: two drops without
    /// effect, then a minute without any, while the screen goes on showing pictures twice.
    ///
    /// The limits are also there for a wait that goes up and down by itself, so these drops have one
    /// of their own: [`Self::far_miss`].
    fn far_over(&self, level: i64, now_ns: i64) -> bool {
        self.recoveries > 0
            && i128::from(level)
                >= i128::from(self.floor_ns) + (i128::from(self.refresh_ns) * 7) / 4
            && (self.far_rearm_at_ns == 0 || now_ns >= self.far_rearm_at_ns)
    }

    fn rate_limited(&self, now_ns: i64) -> bool {
        if self.rearm_at_ns != 0 && now_ns < self.rearm_at_ns {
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

    fn lift_far_limits(&mut self) {
        self.far_misses = 0;
        self.far_backoff_step = 0;
        self.far_rearm_at_ns = 0;
    }

    /// A drop far over the lowest level had no effect, or none that lasted. Returns the seconds
    /// without another one if this was one too many.
    fn far_miss(&mut self, now_ns: i64) -> Option<i64> {
        self.far_misses += 1;
        if self.far_misses < Self::MAX_FAR_MISSES {
            return None;
        }
        let step = (self.far_backoff_step as usize).min(Self::BACKOFF_NS.len() - 1);
        let backoff_ns = Self::BACKOFF_NS[step];
        self.far_misses = 0;
        self.far_backoff_step = self.far_backoff_step.saturating_add(1);
        self.far_rearm_at_ns = now_ns.saturating_add(backoff_ns);
        Some(backoff_ns / Self::SECOND_NS)
    }

    /// Whether the wait stayed down until [`Self::MIN_GAP_NS`] after the newest drop. A wait that
    /// goes up and down by itself within ten seconds seems to answer to every drop, and would
    /// otherwise cost one every ten seconds without end. In Smoothest a drop that lasted leaves the ten-minute window.
    fn judge_relief(&mut self, level: i64, now_ns: i64) {
        let Some(relief_level_ns) = self.relief_level_ns else {
            return;
        };
        if level > relief_level_ns + self.refresh_ns / 2 {
            self.relief_level_ns = None;
            if self.checking_far
                && let Some(secs) = self.far_miss(now_ns)
            {
                self.event = Some(format!(
                    "Display queue: wait back at {:.1} ms soon after a drop; backing off for {secs} s",
                    level as f64 / 1e6
                ));
            }
        } else if i128::from(now_ns) - i128::from(self.last_drop_ns) >= i128::from(Self::MIN_GAP_NS)
        {
            self.relief_level_ns = None;
            self.lift_far_limits();
            if self.relative_only && !self.checking_far {
                self.drop_time_count -= 1;
                self.drop_time_next =
                    (self.drop_time_next + Self::DROP_WINDOW_MAX - 1) % Self::DROP_WINDOW_MAX;
            }
        }
    }

    /// A level really measured: the lowest one is never above it.
    fn note_level(&mut self, level: i64) {
        self.floor_ns = self.floor_ns.min(level);
        self.lowest_ns = self.lowest_ns.min(level);
    }

    /// This level counts as the lowest from here on.
    fn start_from_level(&mut self, level: i64) {
        self.floor_ns = level;
        self.lowest_ns = level;
    }

    fn on_second(&mut self, second_median_ns: i64, handoff_median_ns: i64, now_ns: i64) {
        let index = self.median_count % Self::LEVEL_SECONDS;
        self.medians[index] = second_median_ns;
        self.handoff_medians[index] = handoff_median_ns;
        self.median_count += 1;
        if self.median_count < Self::LEVEL_SECONDS || self.off {
            return;
        }
        let median = |mut samples: [i64; Self::LEVEL_SECONDS]| {
            samples.sort_unstable();
            samples[Self::LEVEL_SECONDS / 2]
        };
        let level = median(self.medians);
        let handoff_level = median(self.handoff_medians);
        if self.relative_only && self.floor_ns != i64::MAX {
            self.floor_ns = (self.floor_ns + self.refresh_ns / Self::FLOOR_RISE_PER_SECOND)
                .min(self.lowest_ns + self.refresh_ns / Self::FLOOR_RISE_MOST);
        }
        self.judge_relief(level, now_ns);
        if self.checking {
            self.checking = false;
            // Only the verdict uses the probe's clock. Always learn the relative floor.
            let checked = if self.checking_probe {
                handoff_level
            } else {
                level
            };
            if i128::from(checked)
                <= i128::from(self.check_from_ns) - i128::from(self.refresh_ns / 2)
            {
                self.recoveries = self.recoveries.saturating_add(1);
                self.consecutive_misses = 0;
                self.backoff_step = 0;
                self.rearm_at_ns = 0;
                self.event = Some(format!(
                    "Display queue: three-window median wait {:.1} -> {:.1} ms after one dropped frame, down by at least half a refresh",
                    self.check_from_ns as f64 / 1e6,
                    checked as f64 / 1e6
                ));
                // One drop gives one refresh back. A far longer wait that fell by more moved by itself.
                if self.checking_far && checked < self.check_from_ns - self.refresh_ns * 3 / 2 {
                    if let Some(secs) = self.far_miss(now_ns)
                        && let Some(event) = &mut self.event
                    {
                        event.push_str(&format!(
                            ", more than one frame's; backing off for {secs} s"
                        ));
                    }
                } else {
                    self.relief_level_ns = Some(level);
                }
                if self.checking_probe {
                    self.start_from_level(level);
                    self.floor_known = false;
                } else {
                    self.note_level(level);
                }
            } else {
                if self.checking_probe || self.recoveries == 0 {
                    self.start_from_level(level);
                    self.floor_known = true;
                }
                let mut backoff_secs = None;
                if self.checking_far {
                    backoff_secs = self.far_miss(now_ns);
                } else if !self.checking_probe {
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
                    "; no more drops this stream".to_string()
                } else if let Some(secs) = backoff_secs {
                    format!("; backing off for {secs} s")
                } else {
                    String::new()
                };
                self.event = Some(format!(
                    "Display queue: three-window median wait {:.1} -> {:.1} ms after one dropped frame, did not fall by half a refresh{}",
                    self.check_from_ns as f64 / 1e6,
                    checked as f64 / 1e6,
                    suffix
                ));
            }
            self.over_seconds = 0;
            self.steady_seconds = 0;
            self.steady_level_ns = handoff_level;
            return;
        }
        self.note_level(level);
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
        let sustain = if self.relative_only {
            Self::RELATIVE_SUSTAIN_SECONDS
        } else {
            Self::SUSTAIN_SECONDS
        };
        if self.over_seconds == 1 {
            self.over_from_ns = level;
        } else if self.relative_only
            && self.over_seconds >= sustain
            && level < self.over_from_ns - self.refresh_ns / Self::FALLING
        {
            self.over_seconds = 1;
            self.over_from_ns = level;
        }
        if (i128::from(handoff_level) - i128::from(self.steady_level_ns)).abs()
            <= i128::from(self.refresh_ns / 4)
        {
            self.steady_seconds += 1;
        } else {
            self.steady_seconds = 0;
            self.steady_level_ns = handoff_level;
        }

        let (why, as_probe) = if self.over_seconds >= sustain {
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
            && (handoff_level as f64) >= Self::PROBE_REFRESHES * (self.refresh_ns as f64)
        {
            (
                format!(
                    "steady at {:.1} refreshes, its own level not known yet",
                    handoff_level as f64 / self.refresh_ns as f64
                ),
                true,
            )
        } else {
            return;
        };

        if self.drop_due || self.too_soon(now_ns) {
            return;
        }
        let limited = self.rate_limited(now_ns);
        if limited && !self.far_over(level, now_ns) {
            return;
        }
        debug_assert!(
            self.relief_level_ns.is_none(),
            "judged before the next drop"
        );
        self.drop_due = true;
        self.checking_far = limited;
        self.probe = as_probe;
        self.drop_level_ns = if as_probe { handoff_level } else { level };
        self.event = Some(format!(
            "Display queue: wait {:.1} ms ({}; refresh {:.2} ms): dropping one frame to test whether wait decreases",
            self.drop_level_ns as f64 / 1e6,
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
            self.sorted
                .copy_within(remove_at + 1..self.count, remove_at);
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
            self.sorted
                .copy_within(insert_at..self.count, insert_at + 1);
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
    fn balanced_probes_and_checks_startup_from_handoff_even_with_a_plan() {
        // Shield (#7). A constant 25 ms from the plan can neither trigger the probe
        // nor show that it worked. Only the handoff sees the buffers come back.
        for levels in [&[72, 57, 44][..], &[56, 40]] {
            let mut watch = DisplayQueueWatch::new();
            watch.configure(true, REFRESH_NS);
            let mut now = 100_000 * MS;
            let mut drops = 0;
            for &wait in levels {
                for _ in 0..15 * 60 {
                    now += REFRESH_NS;
                    if watch.take_drop(now - wait * MS) {
                        assert!(watch.checking_probe);
                        assert_eq!(watch.check_from_ns, wait * MS);
                        drops += 1;
                        break;
                    }
                    watch.on_rendered_waits(wait * MS, 25 * MS, now);
                }
            }
            assert_eq!(drops, if levels[0] == 72 { 3 } else { 1 });
            assert_eq!(watch.recoveries, levels.len() as u32 - 1);
            assert_eq!(watch.floor_ns, 25 * MS);
        }
    }

    #[test]
    fn balanced_ignores_a_full_45_ppm_phase_cycle_but_recovers_a_real_refresh() {
        use crate::video_pacing::{RefreshSlots, Reserve};

        const T: i64 = 8_333_333;
        const CYCLE: i64 = 22_223; // ceil(1,000,000 / 45) frames at 120 Hz
        for offset in [0, T] {
            let mut watch = DisplayQueueWatch::new();
            watch.configure(true, T);
            let mut slots = RefreshSlots::new();
            let mut drops = 0;
            for i in 0..CYCLE + 20 * 120 {
                let tick = 100_000 * MS + i * T;
                let release = tick + T / 2 - 1 - i * T * 45 / 1_000_000;
                if watch.take_drop(release) {
                    assert!((CYCLE..CYCLE + 8 * 120).contains(&i));
                    assert!(!watch.checking_probe);
                    slots.reset();
                    drops += 1;
                    continue;
                }
                let slot = slots.plan(release, tick - 2 * T, T, T / 2, Reserve::WhileNeeded);
                if i < CYCLE {
                    assert_eq!(
                        slot.target_ns - release - slot.hold_ns,
                        2 + i * T * 45 / 1_000_000
                    );
                }
                let extra = if i >= CYCLE && drops == 0 { T } else { 0 };
                let render = slot.target_ns + offset + extra;
                watch.on_rendered_waits(
                    render - release - slot.hold_ns,
                    render - slot.target_ns,
                    render,
                );
            }
            assert_eq!(drops, 1);
            assert_eq!(watch.recoveries, 1);
            assert_eq!(watch.floor_ns, offset);
        }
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
    fn wait_reduction_after_drop_uses_the_median_of_three_windows() {
        for (samples, expected, verdict) in [
            ([37, 53, 53], 53, "did not fall by half a refresh"),
            ([37, 53, 37], 37, "down by at least half a refresh"),
        ] {
            let mut watch = DisplayQueueWatch::new();
            watch.configure(true, REFRESH_NS);
            let mut t = 100_000 * MS;
            assert!(step_until_drop(&mut watch, 20, 54 * MS, &mut t));
            let _ = watch.take_event();

            // A brief improvement on Shield (#7), and an improvement interrupted by a rebound.
            for wait_ms in samples {
                t += DisplayQueueWatch::SECOND_NS;
                watch.on_second(wait_ms * MS, wait_ms * MS, t);
            }
            let event = watch.take_event().unwrap();
            assert!(
                event.contains(&format!("54.0 -> {expected}.0 ms")),
                "{event}"
            );
            assert!(event.contains(verdict), "{event}");
        }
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
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("down by at least half a refresh")
        );

        // Miss 1 followed by an effective recovery resets consecutive_misses to 0.
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let miss1 = watch.take_event().unwrap();
        assert!(miss1.contains("did not fall by half a refresh"), "{miss1}");
        assert!(!miss1.contains("backing off"), "{miss1}");
        assert!(!miss1.contains("no more drops"), "{miss1}");

        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 5, 30 * MS, &mut t), 0);
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("down by at least half a refresh")
        );

        // Two consecutive misses enter 60 s backoff instead of disabling permanently.
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        let _ = watch.take_event();
        assert_eq!(step_count_drops(&mut watch, 4, 48 * MS, &mut t), 0);
        let after_reset_miss1 = watch.take_event().unwrap();
        assert!(
            !after_reset_miss1.contains("backing off"),
            "{after_reset_miss1}"
        );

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
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("down by at least half a refresh")
        );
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
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("down by at least half a refresh")
        );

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
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("backing off for 120 s")
        );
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
            assert!(
                watch
                    .take_event()
                    .unwrap()
                    .contains("down by at least half a refresh")
            );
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
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("over its lowest level")
        );
        assert_eq!(step_count_drops(&mut watch, 5, 60 * MS, &mut t), 0);
        assert!(
            watch
                .take_event()
                .unwrap()
                .contains("down by at least half a refresh")
        );

        // Healthy again -> zero drops.
        assert_eq!(step_count_drops(&mut watch, 120, 60 * MS, &mut t), 0);
        assert!(watch.take_event().is_none());
    }

    /// A screen with a queue: every picture stands one refresh, `held` says which ones stand two.
    /// Returns the drops and the longest wait in refreshes above the first one.
    fn screen_with_a_queue(
        watch: &mut DisplayQueueWatch,
        pictures: i64,
        held: impl Fn(i64) -> bool,
    ) -> (usize, f64) {
        const WAY_NS: i64 = 30 * MS;
        let (mut plan, mut queued, mut drops, mut worst) = (100_000 * MS, 0_i64, 0, 0_i64);
        for n in 0..pictures {
            plan += REFRESH_NS;
            if watch.take_drop(plan) {
                drops += 1;
                queued = (queued - 1).max(0);
                continue;
            }
            queued += i64::from(held(n));
            let wait = WAY_NS + queued * REFRESH_NS;
            watch.on_rendered(wait, plan + wait);
            worst = worst.max(queued);
        }
        (drops, worst as f64)
    }

    #[test]
    fn smoothest_keeps_up_with_a_screen_that_falls_behind_for_the_whole_stream() {
        // nightjar#450: a Fire TV shows every thousandth picture twice. Twenty minutes of it.
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let (drops, worst) = screen_with_a_queue(&mut watch, 72_000, |n| n % 1000 == 999);
        assert!(worst < 1.5, "the queue grew to {worst:.1} refreshes");
        assert!(
            (68..=72).contains(&drops),
            "{drops} drops for 72 held pictures"
        );
    }

    /// That Fire TV as measured, half an hour of it: every thousandth picture stands twice, and the
    /// wait slides down by a refresh in 383 seconds and is then a refresh longer at once, with
    /// nothing queued for it. Returns the drops, the most pictures queued and the events.
    fn sliding_fire_tv(
        watch: &mut DisplayQueueWatch,
        first_held: i64,
        first_slid: i64,
    ) -> (usize, i64, String) {
        const LOWEST_NS: i64 = 30 * MS;
        let (mut plan, mut queued, mut drops, mut worst) = (100_000 * MS, 0_i64, 0, 0_i64);
        let mut events = String::new();
        for n in 0..108_000_i64 {
            plan += REFRESH_NS;
            if watch.take_drop(plan) {
                drops += 1;
                queued = (queued - 1).max(0);
                continue;
            }
            queued += i64::from(n % 1000 == first_held);
            worst = worst.max(queued);
            let slid = REFRESH_NS - (n + first_slid) % SLIDE * REFRESH_NS / SLIDE;
            let wait = LOWEST_NS + slid + queued * REFRESH_NS;
            watch.on_rendered(wait, plan + wait);
            if let Some(event) = watch.take_event() {
                events += &event;
                events.push('\n');
            }
        }
        (drops, worst, events)
    }
    /// Pictures in which that Fire TV's wait slides by one refresh.
    const SLIDE: i64 = 383 * 60;

    #[test]
    fn a_wait_that_jumps_with_nothing_queued_does_not_stop_the_drops() {
        for relative_only in [true, false] {
            let mut paused = 0;
            for first_held in (0..1000).step_by(100) {
                for first_slid in (0..SLIDE).step_by(SLIDE as usize / 4) {
                    let mut watch = DisplayQueueWatch::new();
                    watch.configure_mode(true, REFRESH_NS, relative_only);
                    let (drops, worst, events) =
                        sliding_fire_tv(&mut watch, first_held, first_slid);
                    paused += events.matches("backing off").count();
                    let most = if relative_only { 3 } else { 4 };
                    assert!(worst <= most, "{worst} pictures queued\n{events}");
                    assert!(
                        (95..=145).contains(&drops),
                        "{drops} drops for 108 held pictures"
                    );
                }
            }
            assert!(
                paused > 0 || !relative_only,
                "the case this is about never came up"
            );
        }
    }

    /// Answered to a drop, then two without effect: no other for a minute, at `level_ns` or below.
    fn paused_at(relative_only: bool, level_ns: i64, t: &mut i64) -> DisplayQueueWatch {
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, relative_only);
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, t), 0);
        assert!(step_until_drop(&mut watch, 15, 48 * MS, t));
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, t), 0);
        for _ in 0..2 {
            assert!(step_until_drop(&mut watch, 15, level_ns, t));
        }
        assert_eq!(step_count_drops(&mut watch, 4, level_ns, t), 0);
        let event = watch.take_event().unwrap();
        assert!(event.contains("backing off for 60 s"), "{event}");
        watch
    }

    #[test]
    fn far_over_the_lowest_level_three_drops_without_effect_are_the_end_of_it() {
        for relative_only in [true, false] {
            // One and a half refreshes over: the pause holds.
            let mut t = 100_000 * MS;
            let mut watch = paused_at(relative_only, 30 * MS + REFRESH_NS * 3 / 2, &mut t);
            assert_eq!(
                step_count_drops(&mut watch, 50, 30 * MS + REFRESH_NS * 3 / 2, &mut t),
                0
            );

            // Three over: three more, not one, and then these pause as well.
            let mut t = 100_000 * MS;
            let mut watch = paused_at(relative_only, 80 * MS, &mut t);
            let counted = watch.drop_time_count;
            assert_eq!(step_count_drops(&mut watch, 40, 80 * MS, &mut t), 3);
            assert!(watch.far_rearm_at_ns > t);
            assert_eq!(watch.drop_time_count, counted, "they are not counted");

            // One that helps for good doesn't take a counted one off either.
            let mut later = paused_at(relative_only, 80 * MS, &mut t);
            assert!(step_until_drop(&mut later, 15, 80 * MS, &mut t));
            assert_eq!(step_count_drops(&mut later, 15, 30 * MS, &mut t), 0);
            assert_eq!(later.relief_level_ns, None, "it lasted");
            assert_eq!(later.drop_time_count, counted);

            // At another refresh rate nothing is left of it.
            watch.configure_mode(true, REFRESH_NS / 2, relative_only);
            assert_eq!(
                (
                    watch.far_rearm_at_ns,
                    watch.far_backoff_step,
                    watch.far_misses
                ),
                (0, 0, 0)
            );
        }
    }

    #[test]
    fn a_long_wait_that_does_not_answer_any_more_stays_limited() {
        // Answered once, then three refreshes longer for good, for example under another overlay.
        for relative_only in [false, true] {
            let mut t = 100_000 * MS;
            let mut watch = paused_at(relative_only, 80 * MS, &mut t);
            let drops = step_count_drops(&mut watch, 3600, 80 * MS, &mut t);
            assert!(drops <= 55, "{drops} drops without effect in an hour");
        }
    }

    #[test]
    fn a_wait_that_moves_by_two_refreshes_by_itself_stays_limited() {
        // Five seconds two refreshes longer and five not, or eight not, for an hour: each fall looks
        // like help. After five it doesn't last, after eight it does and is more than a drop gives.
        for (shorter, relative_only, most) in [(300, true, 80), (300, false, 80), (480, false, 110)]
        {
            let mut watch = DisplayQueueWatch::new();
            watch.configure_mode(true, REFRESH_NS, relative_only);
            let mut t = 100_000 * MS;
            let mut drops = 0;
            for n in 0..216_000_i64 {
                t += REFRESH_NS;
                drops += usize::from(watch.take_drop(t));
                let longer = i64::from(n % (300 + shorter) < 300) * 2 * REFRESH_NS;
                watch.on_rendered(30 * MS + longer, t + longer);
            }
            assert!(
                drops <= most,
                "{drops} drops in an hour, {shorter} pictures shorter"
            );
        }
    }

    #[test]
    fn a_screen_a_little_slower_than_the_plan_does_not_fill_up() {
        // 0.1 ms a second, as measured on that Fire TV, for an hour. The screen shows every picture,
        // so the wait grows by a refresh in under three minutes and only a drop takes it back.
        const WAY_NS: i64 = 30 * MS;
        let slower_refresh = REFRESH_NS + REFRESH_NS / 10_000;
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let (mut plan, mut shown, mut drops) = (100_000 * MS, 0_i64, 0);
        let (mut first, mut worst) = (None, 0_i64);
        for _ in 0..216_000 {
            plan += REFRESH_NS;
            if watch.take_drop(plan) {
                drops += 1;
                continue;
            }
            let earliest = (plan + WAY_NS + slower_refresh - 1) / slower_refresh;
            shown = earliest.max(shown / slower_refresh + 1) * slower_refresh;
            worst = worst.max(shown - plan - *first.get_or_insert(shown - plan));
            watch.on_rendered(shown - plan, shown);
            if let Some(event) = watch.take_event() {
                assert!(!event.contains("did not fall"), "{event}");
            }
        }
        assert!(
            worst < REFRESH_NS * 3 / 2,
            "the wait grew by {} ms",
            worst / MS
        );
        assert!((20..=23).contains(&drops), "{drops} drops in an hour");
    }

    #[test]
    fn a_wait_that_goes_up_and_down_by_itself_stays_limited() {
        // Five seconds a refresh longer, five seconds not, for an hour: each fall looks like help.
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let mut t = 100_000 * MS;
        let mut drops = 0;
        for n in 0..216_000_i64 {
            t += REFRESH_NS;
            drops += usize::from(watch.take_drop(t));
            let longer = n / 300 % 2 * REFRESH_NS;
            watch.on_rendered(30 * MS + longer, t + longer);
        }
        assert!(drops <= 36, "{drops} drops in an hour");
    }

    #[test]
    fn a_screen_that_reports_times_before_the_plan_has_a_lowest_level_too() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let mut t = 100_000 * MS;
        assert_eq!(step_count_drops(&mut watch, 12, -8 * MS, &mut t), 0);
        assert!(step_until_drop(
            &mut watch,
            10,
            -8 * MS + REFRESH_NS,
            &mut t
        ));

        // From the hand-over on there is no such thing: the timestamp is wrong.
        let mut watch = DisplayQueueWatch::new();
        watch.configure(true, REFRESH_NS);
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        assert_eq!(step_count_drops(&mut watch, 12, -8 * MS, &mut t), 0);
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
    }

    #[test]
    fn a_wait_that_falls_by_itself_is_left_alone() {
        // The same Fire TV with the plan at 59.94 Hz: the wait falls by 1 ms a second, and the
        // picture held every 17 seconds only brings it back. Nothing is queued.
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let mut t = 100_000 * MS;
        for n in 0..36_000_i64 {
            t += REFRESH_NS;
            assert!(!watch.take_drop(t), "a drop at picture {n}");
            watch.on_rendered(47 * MS - n % 1000 * REFRESH_NS / 1000, t);
        }
    }

    #[test]
    fn drops_that_do_not_help_stay_limited_in_smoothest() {
        // Shown times that only ever grow, whatever is left out.
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let mut t = 100_000 * MS;
        let mut drops = 0;
        for n in 0..60_000_i64 {
            t += REFRESH_NS;
            drops += usize::from(watch.take_drop(t));
            watch.on_rendered((30 + n / 150) * MS, t);
        }
        assert_eq!(drops, 2, "two without effect are the end of it");

        // A screen that answered once and then no more: never over six in ten minutes.
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        assert!(step_until_drop(&mut watch, 15, 48 * MS, &mut t));
        assert_eq!(step_count_drops(&mut watch, 12, 30 * MS, &mut t), 0);
        let drops = step_count_drops(&mut watch, 600, 48 * MS, &mut t);
        assert!((2..=6).contains(&drops), "{drops} drops without effect");
    }

    #[test]
    fn a_queue_that_grows_at_once_loses_one_picture_in_ten_seconds() {
        let mut watch = DisplayQueueWatch::new();
        watch.configure_mode(true, REFRESH_NS, true);
        let (drops, _) = screen_with_a_queue(&mut watch, 7_200, |n| n % 100 == 99);
        assert!(drops <= 12, "{drops} drops in two minutes");
    }
}
