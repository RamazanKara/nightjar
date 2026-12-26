//! Showing frames at the game's own cadence on a variable refresh rate display.
//!
//! With VRR the client's display refreshes when a frame is presented, so the time between
//! two refreshes is the time between two presents. Presenting each frame as soon as it is
//! decoded copies the network's and the decoder's jitter onto the screen: a game running
//! at an even 90 fps arrives, and is shown, at 8, 14, 9, 13 ms intervals.
//!
//! The host stamps every frame with the game's present time (the RTP timestamp, 90 kHz).
//! [`PresentClock`] shows each frame at that time plus a constant delay, so the intervals
//! on screen are the game's intervals. The delay is a high percentile of how late frames
//! have been ready recently, plus a margin; it rises at once when frames get later and
//! falls when they get earlier (by a share of the gap per 100 ms, so a stall is forgotten in
//! seconds). A frame later than the delay is shown at once, and never held more than
//! `max_hold_us` beyond the typical frame.
//!
//! On a display that refreshes when a frame comes ([`Settings::adaptive`]) the delay follows
//! the link instead of one percentile. Its floor is the knee of the recent lateness: the
//! point from which waiting [`KNEE_REACH_US`] longer would bring in no more than
//! [`KNEE_SHARE_PERCENT`] of the frames, so a link whose frames all come within a few
//! milliseconds is covered whole and a long tail is not waited for. Once two or more frames in
//! the recent [`ADAPTIVE_OUTLIER_WINDOW`] arrive later than the delay, a late frame raises it up
//! to the second-highest recent lateness at once and it falls back within a few frames
//! ([`RELEASE_TAU_US`]): link jitter comes in bursts, while an isolated late keyframe is shown
//! when ready without jerking later frames back. Nothing is held more than `max_spread_us` beyond
//! the typical frame.
//!
//! A frame more than [`STILL_STEP_US`] after the one before it is a still picture sent again. It
//! is shown when it is ready and teaches the clock nothing: how late the repeats of a still
//! picture are says little about the moving ones that follow.
//!
//! Scheduling needs no shared clock: the delay is measured against the frames' own
//! timestamps, so any offset between the two clocks cancels and slow drift is followed
//! by the window. [`ClockOffset`] (fed by clock sync, control message 0x5537) adds the
//! absolute numbers, the host present to client present latency, for statistics.

pub mod content_rate;
mod offset;
use content_rate::ContentRate;
pub use offset::ClockOffset;

/// Most frames the lateness window holds.
pub const MAX_WINDOW: usize = 512;

/// How [`PresentClock`] trades latency for even frame times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Frames whose lateness sets the delay (up to [`MAX_WINDOW`]).
    pub window: usize,
    /// Share of frames, in percent, that should be ready before their present time.
    pub percentile: u8,
    /// Added to the delay for the present call itself, in microseconds.
    pub margin_us: i64,
    /// The least the delay falls per frame when it is above the percentile, in microseconds;
    /// it falls faster the further above it is, see [`FALL_TAU_US`].
    pub decay_us: i64,
    /// The longest a frame is held after it is ready, in microseconds.
    pub max_hold_us: i64,
    /// The most the delay may exceed the median lateness, in microseconds; `None` is
    /// `max_hold_us`. Frames later than the typical one by more than this are shown when they
    /// are ready instead of every frame waiting for them: on a link whose lateness has a long
    /// tail (Wi-Fi), the percentile rule otherwise holds every frame for the tail. When set,
    /// and no vsync grid was given, the delay below that ceiling follows the link (the knee of
    /// the lateness and a late frame's own lateness, see the module documentation) instead of
    /// `percentile`.
    pub max_spread_us: Option<i64>,
    /// The display's shortest refresh interval, in microseconds. For slower content this keeps
    /// consecutive presents a refresh apart. A frame is pushed at most one interval
    /// past its own present time, though: content as fast as the display (a 60 fps stream on
    /// a panel that reports 59.97 Hz, or a host clock a little fast) would otherwise push
    /// every later frame back too, and the hold would climb to `max_hold_us` and stay there.
    /// Within half a percent of the display rate, the same allowance lets excess spacing
    /// fall gradually to an eighth of a refresh. A closer frame may replace the one before.
    /// [`schedule_on_grid`](PresentClock::schedule_on_grid) leaves the spacing to its vsync
    /// rule and does not apply this at all.
    pub min_interval_us: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window: 128,
            percentile: 97,
            margin_us: 250,
            decay_us: 25,
            max_hold_us: 50_000,
            max_spread_us: None,
            min_interval_us: 0,
        }
    }
}

/// [`Settings::max_spread_us`] for a display that refreshes when a frame comes (VRR, adaptive
/// refresh rate), where a frame shown late moves only its own refresh: the ceiling of the delay
/// above the median lateness. Replayed over the recorded two-machine legs
/// (client/docs/pyrowave-decode.md, section "Real VRR"): on Wi-Fi the unbounded percentile rule
/// held frames 7.7 ms on average (15.4 ms at p95) with 4% of them more than 1 ms off the game's
/// cadence; a fixed bound of 2 ms, 2.0 ms with 19% off; the knee and the burst hold under this
/// ceiling, 3.5 ms with 10.6% off (67% shown when decoded). A fixed bound needs about 4.3 ms for
/// that share (4 ms above the median: 3.7 ms with 12.2% off; 5 ms: 4.5 ms with 9.8%). On a clean link neither the ceiling nor the burst hold applies.
pub const ADAPTIVE_SPREAD_US: i64 = 6_000;
/// How much longer the knee rule looks: a frame this much later than the delay is a whole
/// hitch however much later it is, so only frames within it count for waiting longer.
pub const KNEE_REACH_US: i64 = 2_000;
/// The delay's floor stops rising once waiting [`KNEE_REACH_US`] longer would bring in no more
/// than this share of the window's frames, in percent. On a link whose lateness is spread
/// evenly over 6 ms the floor then covers all but a few frames (0.1% off the cadence where the
/// 2 ms bound left 4%); behind a long tail it stays near the typical frame.
pub const KNEE_SHARE_PERCENT: usize = 7;
/// Latency vs jitter-absorption tuning profile for [`PresentClock`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkProfile {
    /// Preserves default tuning (`margin_us: 250`, adaptive `max_spread_us: 6_000`,
    /// `release_tau_us: 100_000`).
    #[default]
    Default,
    /// Tight wired/LAN pacing: minimal margin, tight spread ceiling, and fast burst release
    /// (`margin_us: 100`, `max_spread_us: 2_000`, `release_tau_us: 30_000`).
    Lan,
    /// Smooth WAN/Wi-Fi pacing: wider spread ceiling and gentler burst release
    /// (`max_spread_us: 10_000`, `release_tau_us: 150_000`).
    WanWifi,
}

/// Time constant of the fall after a late frame raised the delay, in host microseconds. In the
/// recorded Wi-Fi legs a frame more than 2 ms late was followed by another one 33 to 43% of the
/// time (11 to 17% of all frames were), back to the average three frames on; 50 ms gave the
/// burst away too early and 200 ms held 0.3 ms longer for 0.7 points fewer frames off.
pub const RELEASE_TAU_US: i64 = 100_000;
/// Delay margin on [`LinkProfile::Lan`], in microseconds.
pub const LAN_MARGIN_US: i64 = 100;
/// Adaptive spread ceiling on [`LinkProfile::Lan`], in microseconds.
pub const LAN_SPREAD_US: i64 = 2_000;
/// Adaptive burst release time constant on [`LinkProfile::Lan`], in microseconds.
pub const LAN_RELEASE_TAU_US: i64 = 30_000;
/// Adaptive spread ceiling on [`LinkProfile::WanWifi`], in microseconds.
pub const WAN_WIFI_SPREAD_US: i64 = 10_000;
/// Adaptive burst release time constant on [`LinkProfile::WanWifi`], in microseconds.
pub const WAN_WIFI_RELEASE_TAU_US: i64 = 150_000;
/// Recent frames checked before a late frame raises [`Settings::adaptive`]'s delay: one isolated
/// outlier (such as a periodic keyframe) is ignored while two or more late frames in this window
/// raise the delay at once.
pub const ADAPTIVE_OUTLIER_WINDOW: usize = 32;

impl Settings {
    /// The defaults for a display that refreshes when a frame comes, whose shortest refresh
    /// interval is `min_interval_us`: the delay follows the link, and a frame later than the
    /// typical one by more than [`ADAPTIVE_SPREAD_US`] is shown when it is ready.
    pub fn adaptive(min_interval_us: i64) -> Self {
        Self {
            min_interval_us,
            max_spread_us: Some(ADAPTIVE_SPREAD_US),
            ..Self::default()
        }
    }
}

/// When to show one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Client time to present at; the frame's ready time when it is late.
    pub present_us: u64,
    /// The frame was ready after the time the delay gave it.
    pub late: bool,
    /// How long the frame is held after it is ready.
    pub hold_us: i64,
    /// The host's present of this frame to its present here, when clock sync runs.
    pub latency_us: Option<i64>,
}

/// The display's vsync timeline, for a panel that refreshes on a fixed grid (60, 90, 120 Hz).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    /// Any vsync time, past or future, on the client clock in microseconds.
    pub anchor_us: i64,
    /// The time between vsyncs, in microseconds; zero or less means no grid.
    pub interval_us: i64,
    /// How long before its vsync a frame is released, in microseconds: the compositor's latch
    /// deadline plus a margin. A frame ready later than that is released at once.
    pub lead_us: i64,
    /// A vsync up to this long before the schedule's present time is taken (the frame is
    /// shown a little early). Zero rounds the present time up to the next vsync; half an
    /// interval rounds to the nearest. Never earlier than the first vsync the frame can make.
    pub slack_us: i64,
}

/// When to release one frame so it is shown at a chosen vsync; see [`PresentClock::schedule_on_grid`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSchedule {
    /// Client time to release the frame at: `vsync_us - lead_us`, never before it is ready.
    pub release_us: u64,
    /// The vsync the frame is meant for.
    pub vsync_us: u64,
    /// `vsync_us` as a count of intervals after the grid's anchor (negative before it).
    pub vsync_index: i64,
    /// The frame was ready after its present time (the host time plus the delay): it is
    /// behind the game's cadence.
    pub late: bool,
    /// How far past that present time the frame was ready, in microseconds; zero when on time.
    pub late_by_us: i64,
    /// The frame has the same vsync as the one scheduled before it and would replace it on
    /// screen (or lose to it): content faster than the panel.
    pub shares_vsync: bool,
    /// How long the frame is held after it is ready (`release_us` minus the ready time).
    pub hold_us: i64,
    /// The host's present of this frame to its vsync, when clock sync runs.
    pub latency_us: Option<i64>,
}

/// The first vsync at or after `t_us` on the grid through `anchor_us` with the given interval:
/// its time and its index from the anchor (negative before it). Without an interval (zero or
/// less) the grid is every instant: `t_us` itself.
pub fn snap(t_us: i64, anchor_us: i64, interval_us: i64) -> (i64, i64) {
    if interval_us <= 0 {
        return (t_us, 0);
    }
    let index = ceil_div(t_us - anchor_us, interval_us);
    (anchor_us + index * interval_us, index)
}

fn ceil_div(a: i64, b: i64) -> i64 {
    (a + b - 1).div_euclid(b)
}

/// The knee of `sorted` lateness values (ascending, not empty): the first value from the median
/// up after which fewer than [`KNEE_SHARE_PERCENT`] of them lie within [`KNEE_REACH_US`], at most
/// the 97th percentile. Waiting for a frame costs every frame the wait, so it is worth it while
/// a little more wait brings many frames in and not for a tail that keeps going.
fn knee(sorted: &[i64]) -> i64 {
    let n = sorted.len();
    let top = (n - 1) * 97 / 100;
    let step = KNEE_SHARE_PERCENT * n / 100 + 1;
    let limit = top.min(n.saturating_sub(step));
    let mut k = (n - 1) / 2;
    while k < limit && sorted[k + step] <= sorted[k] + KNEE_REACH_US {
        k += 1;
    }
    sorted[k]
}

/// Schedules decoded frames by their host timestamps. See the module documentation.
#[derive(Clone, Debug)]
pub struct PresentClock {
    pub offset: ClockOffset,
    pub settings: Settings,
    /// Ready time minus host time, per frame (an arbitrary offset plus the lateness).
    window: [i64; MAX_WINDOW],
    /// Ascending view of `window[..len]`, updated incrementally on each insert/eviction.
    sorted: [i64; MAX_WINDOW],
    len: usize,
    next: usize,
    /// Active ring capacity matching `window[..window_cap]`; any resize rebuilds cleanly.
    window_cap: usize,
    /// Active latency vs jitter-absorption tuning profile.
    link_profile: LinkProfile,
    /// Time constant of the adaptive burst-hold fall, in host microseconds.
    release_tau_us: i64,
    /// The share of frames, in percent, the delay covers on a refresh grid.
    grid_percentile: u8,
    /// The last RTP timestamp and its unwrapped tick count.
    unwrap: Option<(u32, i64)>,
    delay_us: Option<i64>,
    last_present: Option<i64>,
    /// Host time of the first frame and of the previous one, in microseconds.
    start_us: Option<i64>,
    last_host_us: Option<i64>,
    /// Host time of the last frame that was no still picture ([`STILL_STEP_US`]).
    moved_us: i64,
    /// Frames shown late since the clock started.
    pub late_frames: u64,
    pub frames: u64,
    /// The vsync the previous grid schedule chose.
    last_vsync_us: Option<i64>,
    /// That frame was moved to the vsync after its first possible one.
    last_bumped: bool,
    /// Average host time between frames, in microseconds (an exponential average, 1/16 per
    /// frame); 0 until the second frame.
    step_us: i64,
    /// A grid schedule was asked for: the delay covers `grid_percentile`, also for the frames
    /// that are only scheduled (a dropped frame teaches the clock its lateness that way).
    on_grid: bool,
    /// The last frame was scheduled by its host time ([`Self::on_cadence`]).
    on_cadence: bool,
    rate: ContentRate,
    rate_unwrap: Option<(u32, i64)>,
    /// Frames in a row scheduled while others waited in the decode queue.
    queued_streak: u32,
}

impl Default for PresentClock {
    fn default() -> Self {
        Self::new(Settings::default())
    }
}

/// A jump this large between two frames' timestamps is a restarted video clock.
const DISCONTINUITY_TICKS: i64 = 10 * 90_000;
/// Host time after the start (or a restarted clock) in which frames are shown as soon as they
/// are ready and left out of the lateness window. The first pictures wait for the decoder and
/// the GPU to warm up and come in a burst, 90 ms late and falling; with the delay seeded from
/// them and falling at `decay_us` a frame, every picture was held for the longest hold for the
/// first minute of the stream. Counted in host time so the frame rate does not matter.
const WARMUP_US: i64 = 250_000;
/// Time constant of the delay's fall, in host microseconds: the gap between the delay and the
/// lateness percentile shrinks by `dt / TAU` for each `dt` of host time (at least `decay_us`
/// a frame), so a stall's delay is gone in seconds at any frame rate.
const FALL_TAU_US: i64 = 500_000;
/// The longest host time step that counts towards the fall.
const FALL_STEP_MAX_US: i64 = 100_000;
/// A frame this much host time after the one before it is a still picture sent again (Rubylight
/// sends two a second) or a screen that changes now and then: there is no cadence to keep.
/// Learnt, a minute of repeats 3 and 8 ms slower than moving pictures held the next moving ones
/// 3.4 and 8.4 ms for two seconds.
const STILL_STEP_US: i64 = 100_000;
/// Host time without a moving frame after which the lateness learnt before is forgotten, as after
/// a gap of [`DISCONTINUITY_TICKS`]. The two clocks drift apart meanwhile (12 ms in ten minutes at
/// 20 ppm), and a window from before would hold the next moving frames for as long.
const STILL_FORGET_US: i64 = 10_000_000;
/// The share of frames, in percent, that should be ready before their present time when frames
/// go onto a vsync grid. The grid already holds a frame to the next vsync, and a frame ready
/// after its present time still takes the first vsync it can make, so covering the worst
/// frames of the window ([`Settings::percentile`]) only adds latency to all the others.
const GRID_PERCENTILE: u8 = 60;
/// Frames in a row that find others waiting in the decode queue before the decoder counts as
/// behind. Wi-Fi often hands over a few frames at once, which leaves the queue non-empty for all
/// of the burst's frames but the last: those are what host-time pacing spreads out, so they are
/// scheduled as usual. A decoder slower than the stream keeps the queue non-empty frame after
/// frame until it overflows at 15.
pub const BEHIND_AFTER_FRAMES: u32 = 8;

impl PresentClock {
    pub fn new(settings: Settings) -> Self {
        Self {
            offset: ClockOffset::default(),
            settings,
            window: [0; MAX_WINDOW],
            sorted: [0; MAX_WINDOW],
            len: 0,
            next: 0,
            window_cap: 0,
            link_profile: LinkProfile::Default,
            release_tau_us: RELEASE_TAU_US,
            grid_percentile: GRID_PERCENTILE,
            unwrap: None,
            delay_us: None,
            last_present: None,
            start_us: None,
            last_host_us: None,
            moved_us: 0,
            late_frames: 0,
            frames: 0,
            last_vsync_us: None,
            last_bumped: false,
            step_us: 0,
            on_grid: false,
            on_cadence: false,
            rate: ContentRate::new(),
            rate_unwrap: None,
            queued_streak: 0,
        }
    }

    /// Forgets the frames seen so far, for example after the stream was reconfigured. The
    /// clock sync samples stay.
    pub fn reset(&mut self) {
        self.forget_lateness();
        self.unwrap = None;
        self.last_present = None;
        self.last_host_us = None;
        self.last_vsync_us = None;
        self.last_bumped = false;
        self.step_us = 0;
        self.rate.reset();
        self.rate_unwrap = None;
        self.queued_streak = 0;
        self.on_cadence = false;
        // The next grid schedule says so again.
        self.on_grid = false;
    }

    /// Learns the delay again, from the start of the next moving frames.
    fn forget_lateness(&mut self) {
        self.len = 0;
        self.next = 0;
        self.window_cap = 0;
        self.delay_us = None;
        self.start_us = None;
    }

    /// The current delay from host present to client present, beyond the clocks' offset.
    pub fn delay_us(&self) -> Option<i64> {
        self.delay_us
    }

    /// Whether the last frame was scheduled by its host time. Until the delay is learnt, after a
    /// still picture and with the decoder behind, a frame is shown as soon as it is ready instead.
    pub fn on_cadence(&self) -> bool {
        self.on_cadence
    }

    /// Applies a [`LinkProfile`] (`margin_us`, `max_spread_us`, and `release_tau_us`).
    pub fn with_link_profile(mut self, profile: LinkProfile) -> Self {
        self.set_link_profile(profile);
        self
    }

    /// Updates the active [`LinkProfile`] (`margin_us`, `max_spread_us`, and `release_tau_us`).
    pub fn set_link_profile(&mut self, profile: LinkProfile) {
        match profile {
            LinkProfile::Default => {
                self.settings.margin_us = Settings::default().margin_us;
                if self.settings.max_spread_us.is_some() {
                    self.settings.max_spread_us = Some(ADAPTIVE_SPREAD_US);
                }
                self.release_tau_us = RELEASE_TAU_US;
            }
            LinkProfile::Lan => {
                self.settings.margin_us = LAN_MARGIN_US;
                self.settings.max_spread_us = Some(LAN_SPREAD_US);
                self.release_tau_us = LAN_RELEASE_TAU_US;
            }
            LinkProfile::WanWifi => {
                self.settings.margin_us = Settings::default().margin_us;
                self.settings.max_spread_us = Some(WAN_WIFI_SPREAD_US);
                self.release_tau_us = WAN_WIFI_RELEASE_TAU_US;
            }
        }
        self.link_profile = profile;
    }

    /// Active [`LinkProfile`].
    pub fn link_profile(&self) -> LinkProfile {
        self.link_profile
    }

    /// Overrides the adaptive burst-release time constant, in microseconds (clamped to `>= 1`).
    pub fn with_release_tau_us(mut self, tau_us: i64) -> Self {
        self.release_tau_us = tau_us.max(1);
        self
    }

    /// Covers `percentile` percent of the frames on a refresh grid instead of [`GRID_PERCENTILE`],
    /// at most `Settings::percentile`.
    pub fn with_grid_percentile(mut self, percentile: u8) -> Self {
        self.grid_percentile = percentile;
        self
    }

    /// Updates the display's shortest refresh interval (µs) after a display or mode change.
    pub fn set_min_interval_us(&mut self, min_interval_us: i64) {
        self.settings.min_interval_us = min_interval_us;
    }

    /// Host microseconds of an RTP timestamp, unwrapped against the previous one.
    fn host_us(&mut self, rtp: u32) -> i64 {
        let ticks = match self.unwrap {
            Some((last, ticks)) => {
                let step = i64::from(rtp.wrapping_sub(last) as i32);
                if step.abs() > DISCONTINUITY_TICKS {
                    self.reset();
                    i64::from(rtp)
                } else {
                    ticks + step
                }
            }
            None => i64::from(rtp),
        };
        self.unwrap = Some((rtp, ticks));
        ticks * 100 / 9
    }

    fn latency_us(&self, host: i64, target: i64) -> Option<i64> {
        self.offset
            .offset_at(target)
            .and_then(|offset| host.checked_add(offset).and_then(|h| target.checked_sub(h)))
    }

    fn record_lateness(&mut self, lateness: i64, window: usize) {
        if self.window_cap != window || self.len > window || self.next >= window {
            // The window size changed (grown or shrunk): discard old samples and rebuild cleanly.
            self.len = 0;
            self.next = 0;
            self.window_cap = window;
        }
        if self.len == window {
            let evicted = self.window[self.next];
            if evicted != lateness {
                let n = self.len;
                let rm = self.sorted[..n]
                    .binary_search(&evicted)
                    .expect("evicted sample present in sorted window");
                let ins = self.sorted[..n].partition_point(|&v| v < lateness);
                if lateness > evicted {
                    self.sorted.copy_within(rm + 1..ins, rm);
                    self.sorted[ins - 1] = lateness;
                } else {
                    self.sorted.copy_within(ins..rm, ins + 1);
                    self.sorted[ins] = lateness;
                }
            }
        } else {
            let n = self.len;
            let ins = self.sorted[..n].partition_point(|&v| v < lateness);
            self.sorted.copy_within(ins..n, ins + 1);
            self.sorted[ins] = lateness;
            self.len += 1;
        }
        self.window[self.next] = lateness;
        self.next += 1;
        if self.next == window {
            self.next = 0;
        }
    }

    fn quantile(&self, percentile: u8) -> i64 {
        let rank = (self.len - 1) * usize::from(percentile.min(100)) / 100;
        self.sorted[rank]
    }

    /// When to show the frame stamped `rtp` that was ready to present at `ready_us`.
    pub fn schedule(&mut self, rtp: u32, ready_us: u64) -> Schedule {
        self.schedule_frame(rtp, ready_us, true).0
    }

    /// Records one observation of the compressed decode queue's length (once per drained render
    /// batch, rather than once per picture in a batch drained after a render stall) and returns
    /// whether the decoder is currently classified as behind.
    pub fn observe_decode_queue(&mut self, queued: usize) -> bool {
        self.decoder_behind(queued)
    }

    /// Whether the decoder has remained behind for at least [`BEHIND_AFTER_FRAMES`] observations.
    pub fn is_decoder_behind(&self) -> bool {
        self.queued_streak >= BEHIND_AFTER_FRAMES
    }

    /// Schedules a frame using an already-observed `behind` verdict (from [`Self::observe_decode_queue`]).
    pub fn schedule_with_behind(&mut self, rtp: u32, ready_us: u64, behind: bool) -> Schedule {
        if behind {
            self.schedule_behind(rtp, ready_us)
        } else {
            self.schedule(rtp, ready_us)
        }
    }

    /// Schedules a frame onto `grid` using an already-observed `behind` verdict.
    pub fn schedule_on_grid_with_behind(
        &mut self,
        rtp: u32,
        ready_us: u64,
        grid: Grid,
        behind: bool,
    ) -> GridSchedule {
        if behind {
            self.schedule_on_grid_behind(rtp, ready_us, grid)
        } else {
            self.schedule_on_grid(rtp, ready_us, grid)
        }
    }

    /// [`schedule`](Self::schedule) given the frames waiting in the decode queue behind this one:
    /// [`schedule_behind`](Self::schedule_behind) once the queue stayed non-empty for
    /// [`BEHIND_AFTER_FRAMES`] frames in a row, so a network burst keeps normal scheduling.
    pub fn schedule_queued(&mut self, rtp: u32, ready_us: u64, queued: usize) -> Schedule {
        let behind = self.decoder_behind(queued);
        self.schedule_with_behind(rtp, ready_us, behind)
    }

    /// [`schedule_on_grid`](Self::schedule_on_grid) given the decode queue, as
    /// [`schedule_queued`](Self::schedule_queued).
    pub fn schedule_on_grid_queued(
        &mut self,
        rtp: u32,
        ready_us: u64,
        grid: Grid,
        queued: usize,
    ) -> GridSchedule {
        let behind = self.decoder_behind(queued);
        self.schedule_on_grid_with_behind(rtp, ready_us, grid, behind)
    }

    /// Notes the decode queue's length at a frame: the decoder is behind once it stayed non-empty
    /// for [`BEHIND_AFTER_FRAMES`] frames in a row, until it empties.
    fn decoder_behind(&mut self, queued: usize) -> bool {
        self.queued_streak = if queued > 0 {
            self.queued_streak.saturating_add(1)
        } else {
            0
        };
        self.queued_streak >= BEHIND_AFTER_FRAMES
    }

    /// [`schedule`](Self::schedule) for a frame that waited behind others in the decode queue:
    /// shown as soon as it is ready (never before the frame before it) and left out of the
    /// lateness window. Its lateness is this device's decoder falling behind, not the path's or
    /// the game's; learnt, it held every frame up to `max_hold_us` once the decoder caught up
    /// (nightjar#80: 72 ms display p95 behind a decoder at 43 of 100 fps).
    pub fn schedule_behind(&mut self, rtp: u32, ready_us: u64) -> Schedule {
        let ready = ready_us as i64;
        let host = self.host_us(rtp);
        self.on_cadence = false;
        self.start_us.get_or_insert(host);
        self.advance(host);
        let present = self.last_present.map_or(ready, |last| ready.max(last));
        let late = self.delay_us.is_some_and(|delay| ready > host + delay);
        self.last_present = Some(present);
        self.frames += 1;
        self.late_frames += u64::from(late);
        Schedule {
            present_us: present as u64,
            late,
            hold_us: present - ready,
            latency_us: self.latency_us(host, present),
        }
    }

    /// [`schedule_on_grid`](Self::schedule_on_grid) for a frame that waited behind others in the
    /// decode queue, as [`schedule_behind`](Self::schedule_behind): released as soon as it is ready
    /// for the first vsync it can make, and left out of the lateness window.
    pub fn schedule_on_grid_behind(&mut self, rtp: u32, ready_us: u64, grid: Grid) -> GridSchedule {
        let base = self.schedule_behind(rtp, ready_us);
        let host = self.unwrap.map_or(0, |(_, ticks)| ticks * 100 / 9);
        let late_by_us = self
            .delay_us
            .map_or(0, |delay| (ready_us as i64 - (host + delay)).max(0));
        let release = base.present_us as i64;
        if grid.interval_us <= 0 {
            return GridSchedule {
                release_us: base.present_us,
                vsync_us: base.present_us,
                vsync_index: 0,
                late: base.late,
                late_by_us,
                shares_vsync: false,
                hold_us: base.hold_us,
                latency_us: base.latency_us,
            };
        }
        let interval = grid.interval_us;
        let (vsync, index) = snap(release, grid.anchor_us, interval);
        let shares = self.last_vsync_us.is_some_and(|last| {
            (last - grid.anchor_us + interval / 2).div_euclid(interval) >= index
        });
        self.last_vsync_us = Some(vsync);
        self.last_bumped = false;
        GridSchedule {
            release_us: base.present_us,
            vsync_us: vsync as u64,
            vsync_index: index,
            late: base.late,
            late_by_us,
            shares_vsync: shares,
            hold_us: base.hold_us,
            latency_us: self.latency_us(host, vsync),
        }
    }

    /// Moves the host clock on to `host`: the step since the previous frame, also into the
    /// average frame step.
    fn advance(&mut self, host: i64) -> i64 {
        let step = self
            .last_host_us
            .replace(host)
            .map_or(0, |last| host - last);
        if step <= STILL_STEP_US {
            self.moved_us = host;
        }
        if step > 0 && step <= FALL_STEP_MAX_US {
            self.step_us = if self.step_us == 0 {
                step
            } else {
                self.step_us + (step - self.step_us) / 16
            };
        }
        step
    }

    /// Notes a frame with RTP timestamp `rtp` for the content rate. Call it for every frame in
    /// presentation order as it arrives, whether or not frames are scheduled.
    pub fn observe(&mut self, rtp: u32) {
        let ticks = match self.rate_unwrap {
            Some((last, ticks)) => {
                let step = i64::from(rtp.wrapping_sub(last) as i32);
                if step.abs() > DISCONTINUITY_TICKS {
                    self.rate.reset();
                    i64::from(rtp)
                } else {
                    ticks + step
                }
            }
            None => i64::from(rtp),
        };
        self.rate_unwrap = Some((rtp, ticks));
        self.rate.observe(ticks * 100 / 9);
    }

    /// The rate the game presents at, in millihertz, once it held steady for two seconds.
    pub fn content_rate_mhz(&self) -> Option<u32> {
        self.rate.rate_mhz()
    }

    /// When to release the frame stamped `rtp`, ready at `ready_us`, so it is shown at a vsync of
    /// `grid`. The frame's present time is [`schedule`](Self::schedule)'s (the delay is learned
    /// the same way); it is then moved onto the grid:
    ///
    /// - the vsync is the first one at or after the present time (less `slack_us`), but never
    ///   before the first vsync at or after the ready time, which is the earliest the panel
    ///   could show the frame whatever is done; so a frame is never held past the vsync it
    ///   would have had if released at once, unless the one before it has that vsync;
    /// - a frame that would share its vsync with the previous one goes to the next vsync if that
    ///   is one after its first possible one and the previous frame was not moved either,
    ///   otherwise it shares and says so;
    /// - release is `lead_us` before the vsync, and at once for a frame ready later than that.
    ///
    /// Once a grid was given the delay covers [`GRID_PERCENTILE`] of the window (or
    /// [`with_grid_percentile`](Self::with_grid_percentile)'s), not `Settings::percentile`, for
    /// [`schedule`](Self::schedule) too.
    ///
    /// Without an interval this is [`schedule`](Self::schedule) with the extra fields.
    pub fn schedule_on_grid(&mut self, rtp: u32, ready_us: u64, grid: Grid) -> GridSchedule {
        self.on_grid |= grid.interval_us > 0;
        // On a grid the vsync rule below spaces the frames, and it moves a frame at most one
        // vsync past its first possible one. The display interval floor would move it further:
        // with the stream as fast as the panel it pushed each frame past the one before, and
        // the hold climbed by a refresh at a time (three vsyncs late, 30 ms on average for a
        // 60 fps stream on a 59.97 Hz panel).
        let (base, late_by_us, host) = self.schedule_frame(rtp, ready_us, grid.interval_us <= 0);
        let ready = ready_us as i64;
        let present = base.present_us as i64;
        if grid.interval_us <= 0 {
            return GridSchedule {
                release_us: base.present_us,
                vsync_us: base.present_us,
                vsync_index: 0,
                late: base.late,
                late_by_us,
                shares_vsync: false,
                hold_us: base.hold_us,
                latency_us: base.latency_us,
            };
        }
        let interval = grid.interval_us;
        let first = ceil_div(ready - grid.anchor_us, interval);
        let mut index = first.max(ceil_div(
            present - grid.slack_us.max(0) - grid.anchor_us,
            interval,
        ));
        let mut shares = false;
        let mut bumped = false;
        if let Some(last) = self.last_vsync_us {
            // The previous frame's vsync as an index on this call's grid (the anchor moves).
            let taken = (last - grid.anchor_us + interval / 2).div_euclid(interval);
            if index <= taken {
                // Content no faster than the panel (within 5%) has a frame for every vsync:
                // two frames meet when capture jitter puts their times on either side of a
                // rounding boundary, which a slow drift between the two clocks keeps doing for
                // seconds at a time. A frame due at most an eighth of a refresh before the taken
                // vsync belongs on the next one, so it moves even right after a move. Refusing
                // that dropped one frame in 30 at 60 fps on a panel 0.1% off 60 Hz either way;
                // a wider tolerance only carries a vsync of delay on while the content is faster.
                let keeps_pace = self.step_us > 0 && self.step_us * 20 >= interval * 19;
                let belongs_after = present + interval / 8 >= grid.anchor_us + taken * interval;
                if taken == first && (!self.last_bumped || (keeps_pace && belongs_after)) {
                    // One vsync past its first possible one is the most a frame is moved. A
                    // second move in a row is only for a frame that belongs after (above):
                    // content faster than the panel would otherwise run one vsync behind for good.
                    index = first + 1;
                    bumped = true;
                } else {
                    index = taken;
                    shares = true;
                }
            }
        }
        let vsync = grid.anchor_us + index * interval;
        self.last_vsync_us = Some(vsync);
        self.last_bumped = bumped;
        let release = (vsync - grid.lead_us.max(0)).max(ready);
        GridSchedule {
            release_us: release as u64,
            vsync_us: vsync as u64,
            vsync_index: index,
            late: base.late,
            late_by_us,
            shares_vsync: shares,
            hold_us: release - ready,
            latency_us: self.latency_us(host, vsync),
        }
    }

    /// The delay as a percentile of the window: it rises at once and falls by a share of the gap
    /// for each step of host time. Never more than `max_spread_us` (or `max_hold_us`) above the
    /// median.
    fn percentile_delay(&self, step: i64) -> i64 {
        let percentile = if self.on_grid {
            self.grid_percentile.min(self.settings.percentile)
        } else {
            self.settings.percentile
        };
        let wanted = self.quantile(percentile) + self.settings.margin_us;
        let delay = match self.delay_us {
            Some(held) if wanted < held => {
                let dt = step.clamp(0, FALL_STEP_MAX_US);
                let fall = (held - wanted) * dt / FALL_TAU_US;
                let fall = fall.max(self.settings.decay_us.max(0));
                (held - fall).max(wanted)
            }
            _ => wanted,
        };
        // However long the frames were late, a frame is held at most `max_hold_us` beyond
        // the typical one, or `max_spread_us` when set.
        let spread = self
            .settings
            .max_spread_us
            .unwrap_or(self.settings.max_hold_us)
            .max(0);
        delay.min(self.quantile(50) + spread)
    }

    /// Second-highest lateness in the last [`ADAPTIVE_OUTLIER_WINDOW`] frames of the window
    /// (or `lateness` before two frames are in it), so one isolated late keyframe does not
    /// jerk [`Self::follow_link`]'s delay up while two or more late frames still raise it at once.
    fn second_recent_lateness(&self, lateness: i64) -> i64 {
        let window = self.settings.window.clamp(1, MAX_WINDOW);
        let recent = self.len.min(ADAPTIVE_OUTLIER_WINDOW);
        if recent < 2 || self.window_cap != window {
            return lateness;
        }
        let (mut highest, mut second) = (i64::MIN, i64::MIN);
        let mut scan = |slice: &[i64]| {
            for &v in slice {
                if v >= highest {
                    second = highest;
                    highest = v;
                } else if v > second {
                    second = v;
                }
            }
        };
        let tail = recent.min(self.next);
        scan(&self.window[self.next - tail..self.next]);
        let wrap = recent - tail;
        if wrap > 0 {
            scan(&self.window[window - wrap..window]);
        }
        second
    }

    /// The delay `step` after the frame before, and how far this frame's `lateness` raised it (it is
    /// in the window already). A still picture has none to learn: it only lets the delay fall.
    fn next_delay(&self, lateness: Option<i64>, step: i64) -> (i64, i64) {
        match self.settings.max_spread_us {
            Some(ceiling) if !self.on_grid => self.follow_link(lateness, step, ceiling.max(0)),
            _ => (self.percentile_delay(step), 0),
        }
    }

    /// [`next_delay`](Self::next_delay) for a display that refreshes when a frame comes.
    ///
    /// The floor is the knee of the window ([`knee`]) plus the margin, at most `ceiling` above
    /// the median. A delay above the floor falls towards it by a share of the gap for each step
    /// of host time ([`RELEASE_TAU_US`]). Once two or more frames in the recent
    /// [`ADAPTIVE_OUTLIER_WINDOW`] are late, a frame later than the delay raises it up to the
    /// second-highest recent lateness (at most to the ceiling): an isolated late keyframe is
    /// shown when ready without stepping the delay up for the frames after it, while genuine link
    /// jitter bursts keep their cadence.
    fn follow_link(&self, lateness: Option<i64>, step: i64, ceiling: i64) -> (i64, i64) {
        let values = &self.sorted[..self.len];
        let top = values[(values.len() - 1) / 2] + ceiling + self.settings.margin_us;
        let floor = (knee(values) + self.settings.margin_us).min(top);
        let delay = match self.delay_us {
            Some(held) if held > floor => {
                let dt = step.clamp(0, FALL_STEP_MAX_US);
                let fall = ((held - floor) * dt / self.release_tau_us.max(1))
                    .max(self.settings.decay_us.max(0));
                (held - fall).max(floor)
            }
            _ => floor,
        };
        let Some(lateness) = lateness.filter(|lateness| *lateness > delay && delay < top) else {
            return (delay, 0);
        };
        let burst = lateness.min(self.second_recent_lateness(lateness));
        let raised = (burst.min(top) - delay).max(0);
        (delay + raised, raised)
    }

    /// [`schedule`](Self::schedule), with how far past its present time the frame was ready and
    /// its host time.
    fn schedule_frame(&mut self, rtp: u32, ready_us: u64, spaced: bool) -> (Schedule, i64, i64) {
        let ready = ready_us as i64;
        let host = self.host_us(rtp);
        let lateness = ready - host;
        let step = self.advance(host);
        // How far this frame's own lateness raised the delay (`follow_link`).
        let mut raised = 0;
        self.on_cadence = false;
        let mut present = if step > STILL_STEP_US {
            if host - self.moved_us > STILL_FORGET_US {
                self.forget_lateness();
            } else if self.delay_us.is_some() {
                self.delay_us = Some(self.next_delay(None, step).0);
            }
            ready
        } else if host - *self.start_us.get_or_insert(host) < WARMUP_US {
            ready + self.settings.margin_us
        } else {
            let window = self.settings.window.clamp(1, MAX_WINDOW);
            self.record_lateness(lateness, window);
            let (delay, by) = self.next_delay(Some(lateness), step);
            raised = by;
            self.delay_us = Some(delay);
            self.on_cadence = true;
            host + delay
        };
        if let Some(last) = self.last_present {
            // A missing refresh rate adds no spacing. Limit a bad one before adding it
            // and never push a frame more than one refresh past its own time.
            let min = if spaced {
                self.settings.min_interval_us.clamp(0, 1_000_000)
            } else {
                0
            };
            let mut spaced_at = (last + min).min(present + min);
            // At matching rates a late frame can hold every later one back. Give back 0.5%
            // per refresh above a small reserve, except on irregular steps near that average.
            if (self.step_us - min).abs() * 200 <= min && (step - min).abs() * 20 <= min {
                spaced_at = spaced_at.min((last + min - min / 200).max(present + min / 8));
            }
            present = present.max(spaced_at).max(last);
        }
        // A frame that raised the delay was due before it did.
        let due = present - raised;
        let late = due < ready;
        let late_by = (ready - due).max(0);
        present = present.clamp(ready, ready + self.settings.max_hold_us.max(0));
        self.last_present = Some(present);
        self.frames += 1;
        self.late_frames += u64::from(late);
        let schedule = Schedule {
            present_us: present as u64,
            late,
            hold_us: present - ready,
            latency_us: self.latency_us(host, present),
        };
        (schedule, late_by, host)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod grid_tests;

#[cfg(test)]
mod w4b_tests {
    use super::*;
    use alloc::vec::Vec;

    fn rtp(host_us: i64) -> u32 {
        (host_us * 9 / 100) as u64 as u32
    }

    #[test]
    fn incremental_sorted_window_matches_sort_unstable_exactly() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next_sample = |range: i64| -> i64 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) % range as u64) as i64 - range / 2
        };

        for window in [1usize, 7, 64, MAX_WINDOW] {
            let mut clock = PresentClock::new(Settings {
                window,
                ..Settings::default()
            });
            let total = window * 3 + 25;
            for step in 0..total {
                // Mix duplicates, evict-equals-insert, negative values, and wide jumps.
                let sample = match step % 11 {
                    0 => 0,
                    3 => 42,
                    7 => -17,
                    _ => next_sample(50_000),
                };
                clock.record_lateness(sample, window);
                let mut expected: Vec<i64> = clock.window[..clock.len].to_vec();
                expected.sort_unstable();
                assert_eq!(
                    &clock.sorted[..clock.len],
                    expected.as_slice(),
                    "window={window}, step={step}"
                );
                for p in [0u8, 1, 50, 60, 97, 100] {
                    let rank = (expected.len() - 1) * usize::from(p) / 100;
                    assert_eq!(clock.quantile(p), expected[rank], "p={p}, step={step}");
                }
            }
            // Verify window shrink resets cleanly and stays sorted.
            let smaller = (window / 2).max(1);
            clock.record_lateness(123, smaller);
            assert_eq!(clock.len, 1);
            assert_eq!(clock.sorted[0], 123);
        }
    }

    #[test]
    fn link_profiles_configure_tight_lan_and_smooth_wan_wifi() {
        let lan = PresentClock::new(Settings::adaptive(8_333)).with_link_profile(LinkProfile::Lan);
        assert_eq!(lan.link_profile(), LinkProfile::Lan);
        assert_eq!(lan.settings.margin_us, LAN_MARGIN_US);
        assert_eq!(lan.settings.max_spread_us, Some(LAN_SPREAD_US));
        assert_eq!(lan.release_tau_us, LAN_RELEASE_TAU_US);

        let wan =
            PresentClock::new(Settings::adaptive(8_333)).with_link_profile(LinkProfile::WanWifi);
        assert_eq!(wan.link_profile(), LinkProfile::WanWifi);
        assert_eq!(wan.settings.margin_us, Settings::default().margin_us);
        assert_eq!(wan.settings.max_spread_us, Some(WAN_WIFI_SPREAD_US));
        assert_eq!(wan.release_tau_us, WAN_WIFI_RELEASE_TAU_US);

        let mut restored = wan.clone();
        restored.set_link_profile(LinkProfile::Default);
        assert_eq!(restored.link_profile(), LinkProfile::Default);
        assert_eq!(restored.settings.margin_us, Settings::default().margin_us);
        assert_eq!(restored.settings.max_spread_us, Some(ADAPTIVE_SPREAD_US));
        assert_eq!(restored.release_tau_us, RELEASE_TAU_US);

        // Drive both clocks through steady baseline + a 6 ms jitter burst (two late frames).
        // Use 10 ms (900 RTP ticks at 90 kHz) so host timestamps round-trip exactly.
        let base = 1_000_000i64;
        let mut lan = lan;
        let mut wan = wan;
        let mut host = 0i64;
        for _ in 0..80 {
            host += 10_000;
            let ready = (host + base) as u64;
            lan.schedule(rtp(host), ready);
            wan.schedule(rtp(host), ready);
        }
        // Baseline LAN delay is strictly lower than WAN by the tighter margin (100 vs 250 us).
        assert_eq!(lan.delay_us().unwrap(), base + LAN_MARGIN_US);
        assert_eq!(
            wan.delay_us().unwrap(),
            base + Settings::default().margin_us
        );

        // Two +6 ms late frames raise delay: LAN clamps to LAN_SPREAD_US (2 ms), WAN absorbs full 6 ms.
        for _ in 0..2 {
            host += 10_000;
            let ready = (host + base + 6_000) as u64;
            lan.schedule(rtp(host), ready);
            wan.schedule(rtp(host), ready);
        }
        assert_eq!(
            lan.delay_us().unwrap(),
            base + LAN_MARGIN_US + LAN_SPREAD_US,
            "LAN clamps hold to tight ceiling"
        );
        assert!(
            wan.delay_us().unwrap() >= base + 6_000,
            "WAN absorbs the full 6 ms burst"
        );

        // After 10 clean frames (100 ms), LAN has released far more of its burst than WAN.
        let lan_peak = lan.delay_us().unwrap();
        let wan_peak = wan.delay_us().unwrap();
        for _ in 0..10 {
            host += 10_000;
            let ready = (host + base) as u64;
            lan.schedule(rtp(host), ready);
            wan.schedule(rtp(host), ready);
        }
        let lan_frac_left = (lan.delay_us().unwrap() - (base + LAN_MARGIN_US)) as f64
            / (lan_peak - (base + LAN_MARGIN_US)) as f64;
        let wan_frac_left = (wan.delay_us().unwrap() - (base + Settings::default().margin_us))
            as f64
            / (wan_peak - (base + Settings::default().margin_us)) as f64;
        assert!(
            lan_frac_left < wan_frac_left,
            "LAN ({lan_frac_left:.3}) releases faster than WAN ({wan_frac_left:.3})"
        );
    }
}
