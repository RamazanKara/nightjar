//! Video frame pacing, Balanced vsync cadence, refresh-slot planning (`RefreshSlots`), and
//! display frame-rate / ARR / window-mode policies (`DisplayFrameRatePolicy`), shared with
//! Android via `NightjarPolicyJni` (`client/protocol/android/src/policy_video_pacing.rs`).

use crate::vsync;
pub use crate::vsync::{first_vsync_ns, refreshes_per_frame, report_refreshes};

pub const MAX_OUTPUT_DRAIN: i32 = 64;
pub const PYROWAVE_HOST_TIMES: i32 = 4;
pub const LIMIT_ABOVE_SCREEN: i32 = -1;
pub const LIMIT_BOGUS_SCREEN: i32 = -2;
pub const REFRESH_SLOT_RATE_TOLERANCE_PERCENT: i64 = 2;
pub const MIN_FPS_MILLI_HZ: i32 = 1_000;
pub const MAX_FPS_MILLI_HZ: i32 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum FramePacingMode {
    MinLatency = 0,
    Balanced = 1,
    CapFps = 2,
    MaxSmoothness = 3,
}

impl FramePacingMode {
    pub fn from_ordinal(n: i32) -> Option<Self> {
        match n {
            0 => Some(Self::MinLatency),
            1 => Some(Self::Balanced),
            2 => Some(Self::CapFps),
            3 => Some(Self::MaxSmoothness),
            _ => None,
        }
    }
    pub fn forces_vsync(self) -> bool {
        !matches!(self, Self::MinLatency)
    }
}

/// Java `Math.round(float)`: exact round-half-toward-`+inf`, `NaN -> 0`, saturating to `i32`.
pub fn java_round_f32(x: f32) -> i32 {
    if x.is_nan() {
        0
    } else if x.abs() >= 8_388_608.0 {
        x as i32
    } else {
        (f64::from(x) + 0.5_f64).floor() as i32
    }
}
pub fn pyro_wave_mode(req: i32, vrr: bool, host_times: bool, arr: bool) -> i32 {
    if !vrr {
        req
    } else if host_times && arr {
        PYROWAVE_HOST_TIMES
    } else {
        0
    }
}
pub fn uses_pyro_wave_display_clock(req: i32, vrr: bool, local: bool) -> bool {
    !vrr && local && FramePacingMode::from_ordinal(req).is_some_and(FramePacingMode::forces_vsync)
}
pub fn drop_queued_frames(mode: i32) -> bool {
    !matches!(
        FramePacingMode::from_ordinal(mode),
        Some(FramePacingMode::MaxSmoothness | FramePacingMode::CapFps)
    )
}
/// Open the turn at the nearest refresh. A full refresh of look-ahead puts the
/// previous tick right on the boundary at 2x, 3x and 4x, so a few microseconds
/// of jitter can alternate short and long turns without changing the frame count.
pub fn frame_due_from_ns(due_ns: i64, iv_ns: i64) -> i64 {
    due_ns.saturating_sub(iv_ns.max(0) / 2)
}
pub fn is_frame_due(due_ns: i64, vsync_ns: i64, iv_ns: i64) -> bool {
    vsync_ns >= frame_due_from_ns(due_ns, iv_ns)
}
pub fn frame_interval_ns(fps_mhz: i32) -> Option<i64> {
    (MIN_FPS_MILLI_HZ..=MAX_FPS_MILLI_HZ)
        .contains(&fps_mhz)
        .then(|| 1_000_000_000_000_i64 / i64::from(fps_mhz))
}
/// Whether the stream's frame rate exceeds the display's reported vsync refresh rate by more than
/// 2% (e.g. a 90/120 fps stream on an Android TV whose `Display.getMode()` reports 60 Hz while
/// its video plane scans at the higher rate, nightjar#231).
pub fn stream_exceeds_display_refresh(stream_fps_milli_hz: i32, vsync_interval_ns: i64) -> bool {
    if vsync_interval_ns <= 0 || vsync_interval_ns > 1_000_000_000 {
        return false;
    }
    let Some(frame_iv) = frame_interval_ns(stream_fps_milli_hz) else {
        return false;
    };
    i128::from(frame_iv) * 100 < i128::from(vsync_interval_ns) * 98
}
pub fn balanced_paces_on_vsync(lock: bool, drop_late: bool, mhz: i32, iv: i64) -> Option<bool> {
    if stream_exceeds_display_refresh(mhz, iv) {
        return Some(false);
    }
    if !lock || !drop_late || iv <= 0 || iv > 1_000_000_000 {
        return Some(true);
    }
    Some(i128::from(frame_interval_ns(mhz)?) * 20 > i128::from(iv) * 21)
}
pub fn next_frame_time_ns(due_ns: i64, vsync_ns: i64, fps: i32) -> Option<i64> {
    next_frame_time_ns_milli_hz(due_ns, vsync_ns, fps.saturating_mul(1_000))
}
pub fn next_frame_time_ns_milli_hz(due_ns: i64, vsync_ns: i64, fps_mhz: i32) -> Option<i64> {
    let iv = frame_interval_ns(fps_mhz)?;
    if due_ns == 0 {
        return Some(vsync_ns.saturating_add(iv));
    }
    // Truncating division toward zero matches Java `/`.
    let step = (i128::from(vsync_ns) - i128::from(due_ns)) / i128::from(iv) + 1;
    Some(
        (i128::from(due_ns) + step * i128::from(iv))
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
    )
}
/// Advances `due_ns` after releasing at `vsync_ns` on a display whose refresh period is
/// `vsync_iv_ns`. When `vsync_ns` is already past an earlier vsync where `due_ns` was due (e.g.
/// a 1-refresh-late release at 60 fps on 120 Hz), snaps forward from `vsync_ns` (`vsync_ns + iv`)
/// instead of advancing `due_ns + iv`, preventing a `25.0 ms -> 8.3 ms` double-stutter pair.
pub fn next_frame_time_ns_for_vsync(
    due_ns: i64,
    vsync_ns: i64,
    vsync_iv_ns: i64,
    fps_mhz: i32,
) -> Option<i64> {
    let iv = frame_interval_ns(fps_mhz)?;
    if due_ns == 0 {
        return Some(vsync_ns.saturating_add(iv));
    }
    if vsync_iv_ns > 0
        && i128::from(vsync_ns) - i128::from(due_ns) >= (i128::from(vsync_iv_ns) * 3) / 4
    {
        return Some(vsync_ns.saturating_add(iv));
    }
    next_frame_time_ns_milli_hz(due_ns, vsync_ns, fps_mhz)
}
pub fn limit_refresh_hz(ask: f32, start: f32, fps: i32, sav: bool, hot: bool, peak: f32) -> f32 {
    let rest = java_round_f32(start) == fps
        && refreshes_per_frame(f64::from(ask), f64::from(start), false, true) > 1;
    if rest && !sav && !hot && !(peak > 0.0 && ask > peak + 0.5_f32) {
        ask
    } else {
        start
    }
}
pub fn limited_frame_rate(fps: i32, hz: f32) -> i32 {
    let scr = java_round_f32(hz);
    if fps < scr {
        fps
    } else if fps > scr.saturating_add(3) {
        LIMIT_ABOVE_SCREEN
    } else if scr <= 49 {
        LIMIT_BOGUS_SCREEN
    } else {
        scr - 1
    }
}
pub fn negotiated_frame_rate_milli_hz(req_mhz: i32, neg_fps: i32) -> i32 {
    if (MIN_FPS_MILLI_HZ..=MAX_FPS_MILLI_HZ).contains(&req_mhz)
        && (req_mhz + 500) / 1_000 == neg_fps
    {
        req_mhz
    } else {
        neg_fps.saturating_mul(1_000)
    }
}
pub fn schedules_frames(host_times: bool, pacing: i32) -> bool {
    host_times && !FramePacingMode::from_ordinal(pacing).is_some_and(FramePacingMode::forces_vsync)
}
pub fn recovers_decoder_debt(host_times: bool, pacing: i32) -> bool {
    !schedules_frames(host_times, pacing) && !drop_queued_frames(pacing)
}

/// Whether 1:1 Balanced mode runs display-gated decoder debt recovery (`Debt` + `DisplayGate`)
/// on decoders whose output cadence can lock to a saturated display `BufferQueue` (nightjar#7).
pub fn recovers_balanced_display_debt(scheduled: bool, pacing: i32, watches_display: bool) -> bool {
    !scheduled && pacing == FramePacingMode::Balanced as i32 && watches_display
}

/// Floor on smooth-mode catch-up age so high-refresh streams (120/144/240 fps, where one frame
/// period is 4-8 ms) do not drop healthy hardware-decoded frames whose normal decode latency is
/// 6-12 ms (Rubylight #176).
pub const MIN_SMOOTH_DRAIN_AGE_NS: i64 = 20_000_000;

pub fn should_drain_output(m: i32, enq: i64, now: i64, mhz: i32, drained: i32) -> Option<bool> {
    if drained >= MAX_OUTPUT_DRAIN {
        return Some(false);
    }
    if drop_queued_frames(m) {
        return Some(true);
    }
    let max_age = frame_interval_ns(mhz)?
        .max(MIN_SMOOTH_DRAIN_AGE_NS)
        .min(vsync::MAX_QUEUED_FRAME_NS as i64);
    Some(enq > 0 && now > enq && now - enq > max_age)
}

/// Minimum catch-up output drain budget (4 ms) so 240/480/1000 Hz streams on 60 Hz TVs do not
/// starve OMX/C2 output buffer draining when a single frame interval is only 1.0–2.1 ms.
pub const MIN_OUTPUT_DRAIN_BUDGET_NS: i64 = 4_000_000;

pub fn has_output_drain_time_remaining(elapsed_ns: i64, fps_mhz: i32) -> Option<bool> {
    if elapsed_ns < 0 {
        Some(false)
    } else {
        Some(elapsed_ns < frame_interval_ns(fps_mhz)?.max(MIN_OUTPUT_DRAIN_BUDGET_NS))
    }
}

pub fn apply_output_pacing_fallback(pyro: bool, force: bool, vsync: bool, pacing: i32) -> bool {
    !pyro && !force && !vsync && pacing == FramePacingMode::Balanced as i32
}

pub fn refresh_slots_applies(frame_iv: i64, refresh_iv: i64) -> bool {
    frame_iv > 0
        && refresh_iv > 0
        && (i128::from(frame_iv) - i128::from(refresh_iv)).abs() * 100
            <= i128::from(refresh_iv) * i128::from(REFRESH_SLOT_RATE_TOLERANCE_PERCENT)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshSlot {
    pub vsync_ns: i64,
    pub target_ns: i64,
    pub shared: bool,
    pub hold_ns: i64,
}

/// How long [`RefreshSlots`] keeps the refresh of reserve behind a late picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Reserve {
    /// [`RefreshSlots::SUSTAINED_HOLD_NS`].
    ByClock = 0,
    /// While pictures come close to the latch, once two have used it.
    WhileNeeded = 1,
    /// Until [`RefreshSlots::STAYS_AFTER_USE_NS`] after its last use, once two have used it.
    AfterUse = 2,
}

impl Reserve {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::WhileNeeded,
            2 => Self::AfterUse,
            _ => Self::ByClock,
        }
    }
}

/// Gives each picture of a stream at the display's rate a refresh of its own.
///
/// A picture that comes a refresh late leaves the ones after it a refresh behind the first they
/// could make. That refresh is a reserve: the next late picture still finds its turn. It is also a
/// refresh of delay, so it is given back, which costs one picture nobody sees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshSlots {
    last_vsync_ns: i64,
    interval_ns: i64,
    /// Since when no picture has needed the reserve; `None` without one.
    unused_since_ns: Option<i64>,
    /// Since when it stands; only with one.
    held_since_ns: i64,
    /// The delay it added beyond [`Self::SUSTAINED_HOLD_NS`], less what each picture may cost.
    extra_ns: i64,
    dear: bool,
    /// The first refresh each of the last two pictures could make.
    earliest_ns: [i64; 2],
    /// When the last two pictures came that used the reserve, or would have.
    used_ns: [Option<i64>; 2],
    planned: i64,
    shared: i64,
    given_back: i64,
    late: i64,
    repeated: i64,
}

impl RefreshSlots {
    /// The reserve is given back once it has not been needed for this long: a short burst
    /// (nightjar#194) keeps it, and an offset that stays, such as one early picture's or the drift
    /// past a latch (nightjar#7), does not cost its refresh of delay for the rest of the stream.
    pub const SUSTAINED_HOLD_NS: i64 = 300_000_000;
    /// With [`Reserve::WhileNeeded`], a picture ready this close to the latch of the refresh before its own,
    /// or past it, needed the reserve. Given back by the clock alone, it went while pictures still
    /// came at the latch: the next late one repeated a picture, the reserve came back, and after
    /// 300 ms another picture was thrown away for it, for as long as they came there (#291).
    /// On a screen slower than 120 Hz the reserve costs more delay, so it takes more need to keep
    /// it: 1.5 ms at 60 Hz ([`Self::needed_within_ns`]).
    pub const NEEDED_WITHIN_NS: i64 = 3_000_000;
    /// How close the pictures come only counts once two late ones have used the reserve less than
    /// this apart, and until this long after the last of them. On a calm connection all pictures can
    /// come 2 ms ahead of the latch for minutes: there a late one now and then costs less than a
    /// refresh of delay all the time between.
    pub const USED_AGAIN_WITHIN_NS: i64 = 3_000_000_000;
    /// With [`Reserve::AfterUse`] the reserve stays this long after its last use once two came less
    /// than that apart, however far ahead the pictures come. By their distance it went too early on
    /// a screen that also loses pictures well ahead of the latch (nightjar#450).
    pub const STAYS_AFTER_USE_NS: i64 = 10_000_000_000;
    /// With a reserve that stays, a picture that only comes this much too early for the reserve waits for
    /// its turn too. Taking the turn of the one before it threw that one away and used the reserve
    /// up, so a connection that is as often early as late repeated a picture soon after.
    /// The third picture that could make the same refresh is a burst and catches up as ever.
    pub const EARLY_NS: i64 = 3_000_000;
    /// What a reserve that stays while pictures need it may add to a picture's delay on average where
    /// the caller asks [`Self::affords_reserve`]. Below 120 Hz a game that keeps coming just before the
    /// latch would otherwise wait up to 11 ms more for all of its pictures.
    pub const EXTRA_PER_PICTURE_NS: i64 = 2_000_000;
    /// How far that may run ahead, summed over the pictures: 11 seconds in reserve at 60 Hz. A game
    /// that drifts past the latch has mostly passed it by then, and two minutes cost about 3 ms a
    /// picture at most.
    pub const MOST_EXTRA_NS: i64 = 10_000_000_000;
    /// A longer wait for the next picture is a pause of the stream and no late picture.
    const PAUSE_NS: i64 = 100_000_000;

    pub fn new() -> Self {
        Self::default()
    }

    /// [`Self::NEEDED_WITHIN_NS`] on a screen with this refresh.
    fn needed_within_ns(iv: i64) -> i64 {
        const REFRESH_120_HZ_NS: i64 = 8_333_333;
        (Self::NEEDED_WITHIN_NS * REFRESH_120_HZ_NS / iv).min(Self::NEEDED_WITHIN_NS)
    }

    /// Forgets the grid on a new mode or after a picture dropped for the display's queue. Keeps the
    /// counts of the whole stream and what the reserve has cost: each reset would allow it another
    /// [`Self::MOST_EXTRA_NS`] otherwise.
    pub fn reset(&mut self) {
        self.last_vsync_ns = 0;
        self.interval_ns = 0;
        self.unused_since_ns = None;
        self.used_ns = [None; 2];
    }

    /// The refresh given away last, 0 without one.
    pub fn taken_ns(&self) -> i64 {
        self.last_vsync_ns
    }

    /// Another rule ([`SourceBeat`](crate::source_beat::SourceBeat)) gave this refresh away.
    pub fn claim(&mut self, vsync_ns: i64, iv: i64) {
        self.last_vsync_ns = vsync_ns;
        self.interval_ns = iv;
        self.unused_since_ns = None;
    }

    fn next_claimed_vsync(&self, vsync_ns: i64, iv: i64) -> i64 {
        let (iv128, v128) = (i128::from(iv), i128::from(vsync_ns));
        let off = i128::from(self.last_vsync_ns) + iv128 - v128 + iv128 / 2;
        (v128 + off.div_euclid(iv128) * iv128).clamp(i128::from(i64::MIN), i128::from(i64::MAX))
            as i64
    }

    pub fn earliest_claimed(&self, release: i64, vsync_ns: i64, iv: i64, lead: i64) -> bool {
        if vsync_ns <= 0 || iv <= 0 || self.last_vsync_ns == 0 || iv != self.interval_ns {
            return false;
        }
        let earliest = first_vsync_ns(release, vsync_ns, iv, lead);
        let next = self.next_claimed_vsync(vsync_ns, iv);
        next.saturating_sub(iv) >= earliest
    }

    /// The refresh for a picture ready at `release`: the first it can make that no picture before
    /// it has. Where that is two refreshes past the first it could make, it replaces the picture
    /// before it instead: pictures that come all at once after a stall catch up that way.
    /// `reserve`: anything but the clock is for pictures released as they come, by a mode that puts
    /// even motion first.
    pub fn plan(
        &mut self,
        release: i64,
        vsync_ns: i64,
        iv: i64,
        lead: i64,
        reserve: Reserve,
    ) -> RefreshSlot {
        if vsync_ns <= 0 || iv <= 0 {
            self.reset();
            return RefreshSlot::default();
        }
        if iv != self.interval_ns {
            self.reset();
            self.interval_ns = iv;
        }
        let earliest = first_vsync_ns(release, vsync_ns, iv, lead);
        let (claimed, vsync) = if self.last_vsync_ns == 0 {
            (0_i64, earliest)
        } else {
            let next = self.next_claimed_vsync(vsync_ns, iv);
            (next.saturating_sub(iv), earliest.max(next))
        };
        let burst = earliest.saturating_sub(self.earliest_ns[0]) < iv / 2;
        self.earliest_ns = [self.earliest_ns[1], earliest];
        let hold_ns = vsync.saturating_sub(earliest).max(0);
        // How much earlier than the latch `refreshes` before its own this picture was ready.
        let ahead = |refreshes: i128| {
            i128::from(vsync) - refreshes * i128::from(iv) - i128::from(lead) - i128::from(release)
        };
        let waits = reserve != Reserve::ByClock && !burst && ahead(2) < i128::from(Self::EARLY_NS);
        self.count_extra(earliest, iv, hold_ns > 0);
        if hold_ns / iv >= 2 && !waits {
            let hold_ns = claimed.saturating_sub(earliest).max(0);
            self.unused_since_ns = Some(self.unused_since_ns.unwrap_or(earliest));
            return self.share(claimed, iv, hold_ns);
        }
        if hold_ns == 0 {
            // Too late for the refresh before its own: without a reserve a picture is shown again.
            let late = self.count_late(claimed, vsync, iv);
            let used = late.is_some() || self.unused_since_ns.is_some();
            // A reserve that stays by its uses alone is not for stalls: one refresh does not hide
            // them, and a stall every few seconds would keep it for good. A long one counts as a
            // pause above, not as late, and would keep it all the same where it stands already.
            let pause = claimed != 0 && vsync.saturating_sub(claimed) > Self::PAUSE_NS;
            let stall = pause || late.is_some_and(|repeats| repeats > 1);
            if used && !(stall && reserve == Reserve::AfterUse) {
                self.note_use(earliest);
            }
            self.unused_since_ns = None;
        } else {
            let needed = match reserve {
                Reserve::ByClock => false,
                Reserve::WhileNeeded => {
                    ahead(1) < i128::from(Self::needed_within_ns(iv))
                        && self.used_within(earliest, Self::USED_AGAIN_WITHIN_NS)
                }
                Reserve::AfterUse => self.used_within(earliest, Self::STAYS_AFTER_USE_NS),
            };
            let since = self
                .unused_since_ns
                .filter(|_| !needed)
                .map_or(earliest, |since| since.min(earliest));
            self.unused_since_ns = Some(since);
            if i128::from(earliest) - i128::from(since) >= i128::from(Self::SUSTAINED_HOLD_NS) {
                self.unused_since_ns = None;
                self.given_back += 1;
                // Never before the refresh of the picture it replaces.
                let vsync = earliest.max(claimed);
                return self.share(vsync, iv, vsync - earliest);
            }
        }
        self.last_vsync_ns = vsync;
        self.planned += 1;
        RefreshSlot {
            vsync_ns: vsync,
            target_ns: vsync - iv / 2,
            shared: false,
            hold_ns,
        }
    }

    /// Books the refresh of delay of a picture that is held longer than by the clock. Never more than
    /// [`Self::MOST_EXTRA_NS`], also where nobody asks for the limit: the next slower mode then has
    /// made up for it within a minute.
    fn count_extra(&mut self, earliest: i64, iv: i64, held: bool) {
        self.extra_ns = (self.extra_ns - Self::EXTRA_PER_PICTURE_NS).max(0);
        if held {
            let since = self
                .unused_since_ns
                .map_or(earliest, |_| self.held_since_ns);
            self.held_since_ns = since.min(earliest);
            if earliest - self.held_since_ns >= Self::SUSTAINED_HOLD_NS {
                self.extra_ns = (self.extra_ns + iv).min(Self::MOST_EXTRA_NS);
            }
        }
        self.dear = self.extra_ns >= Self::MOST_EXTRA_NS
            || self.dear && self.extra_ns > Self::MOST_EXTRA_NS / 2;
    }

    /// Whether the reserve may stay while pictures need it without adding more than
    /// [`Self::EXTRA_PER_PICTURE_NS`] in the long run. Once that is used up it goes by the clock
    /// until half of it is back.
    pub fn affords_reserve(&self) -> bool {
        !self.dear
    }

    /// The picture takes the refresh of the one before it, which nobody sees.
    fn share(&mut self, vsync_ns: i64, iv: i64, hold_ns: i64) -> RefreshSlot {
        self.last_vsync_ns = vsync_ns;
        self.shared += 1;
        RefreshSlot {
            vsync_ns,
            target_ns: vsync_ns - iv / 2,
            shared: true,
            hold_ns,
        }
    }

    /// Counts the refreshes between two pictures that show the first one again, and returns them for
    /// a late picture.
    fn count_late(&mut self, claimed: i64, vsync: i64, iv: i64) -> Option<i64> {
        let behind = vsync.saturating_sub(claimed);
        if claimed == 0 || behind <= iv || behind > Self::PAUSE_NS {
            return None;
        }
        let repeats = (behind + iv / 2) / iv - 1;
        self.late += 1;
        self.repeated += repeats;
        Some(repeats)
    }

    /// Late pictures less than [`Self::SUSTAINED_HOLD_NS`] apart are one use of the reserve, which
    /// stands that long after a late one anyway.
    fn note_use(&mut self, at_ns: i64) {
        let new = |last| at_ns.saturating_sub(last) >= Self::SUSTAINED_HOLD_NS;
        if self.used_ns[1].is_none_or(new) {
            self.used_ns = [self.used_ns[1], Some(at_ns)];
        }
    }

    /// Whether the last two uses of the reserve came less than `within_ns` apart, and the last one
    /// less than that ago: often enough for its refresh of delay.
    fn used_within(&self, now_ns: i64, within_ns: i64) -> bool {
        let [Some(before), Some(last)] = self.used_ns else {
            return false;
        };
        last.saturating_sub(before).max(now_ns.saturating_sub(last)) < within_ns
    }

    /// Pictures with a refresh of their own.
    pub fn planned(&self) -> i64 {
        self.planned
    }
    /// Pictures that took the refresh of the one before them: that one was never seen.
    pub fn shared(&self) -> i64 {
        self.shared
    }
    /// How many of [`Self::shared`] gave the reserve back.
    pub fn given_back(&self) -> i64 {
        self.given_back
    }
    /// Pictures that came too late for the refresh after the one before them, pauses left out.
    pub fn late(&self) -> i64 {
        self.late
    }
    /// The refreshes that showed a picture again before those.
    pub fn repeated(&self) -> i64 {
        self.repeated
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ArrState {
    NotRequested = 0,
    InUse = 1,
    AndroidTooOld = 2,
    PanelWithoutArr = 3,
}

pub fn use_adaptive_refresh_rate(sdk: i32, vrr: bool, arr: bool) -> bool {
    vrr && sdk >= 36 && arr
}
pub fn adaptive_in_use(arr: bool, vrr: bool, fixed_timing: bool) -> bool {
    arr && (vrr || !fixed_timing)
}

pub fn arr_state(sdk: i32, vrr: bool, arr: bool) -> ArrState {
    if !vrr {
        ArrState::NotRequested
    } else if use_adaptive_refresh_rate(sdk, true, arr) {
        ArrState::InUse
    } else if sdk < 36 {
        ArrState::AndroidTooOld
    } else {
        ArrState::PanelWithoutArr
    }
}

pub fn tracks_content_rate(en: bool, reduce: bool, vrr: bool) -> bool {
    vrr || (en && reduce)
}
pub fn follows_content_rate(sdk: i32, en: bool, sync: bool, arr: bool, vrr: bool) -> bool {
    (en || vrr) && sync && sdk >= 30 && !arr
}
fn rate_tol(hz: f32) -> f32 {
    0.5_f32.max(0.01_f32 * hz)
}

pub fn content_vote(content: f32, base: f32, reduce: bool, max_hz: f32) -> f32 {
    let v = if reduce { content } else { content.max(base) };
    if max_hz > 0.0 { v.min(max_hz) } else { v }
}

pub fn vrr_content_vote(content: f32, max_hz: f32, reduce: bool, seamless: &[f32]) -> f32 {
    if reduce {
        return content_vote(content, max_hz, true, max_hz);
    }
    if content <= 0.0 || max_hz <= 0.0 {
        return max_hz;
    }
    let tol = rate_tol(max_hz);
    let mult = ((max_hz + tol) / content).floor() as i32;
    let vote = content * (mult as f32);
    if mult < 1 || vote >= max_hz - tol {
        return max_hz;
    }
    let vtol = rate_tol(vote);
    seamless
        .iter()
        .copied()
        .find(|&r| (r - vote).abs() <= vtol)
        .unwrap_or(max_hz)
}

pub fn arr_vote(stream_hz: f32, max_hz: f32) -> f32 {
    if stream_hz <= 0.0 {
        max_hz
    } else if max_hz > 0.0 {
        stream_hz.min(max_hz)
    } else {
        stream_hz
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArrHalfRateCheck {
    half_since_ms: i64,
    flagged: bool,
}
impl Default for ArrHalfRateCheck {
    fn default() -> Self {
        Self {
            half_since_ms: -1,
            flagged: false,
        }
    }
}

impl ArrHalfRateCheck {
    pub const HOLD_MS: i64 = 3_000;
    pub const MIN_RENDERED_FPS: f32 = 40.0;
    pub const LOW: f32 = 0.4;
    pub const HIGH: f32 = 0.6;
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_half(rend: f32, pres: f32, disp: f32, stream: f32) -> bool {
        pres >= 0.0
            && rend >= Self::MIN_RENDERED_FPS
            && disp > 0.0
            && stream > 0.0
            && pres >= rend * Self::LOW
            && pres <= rend * Self::HIGH
            && disp <= stream * Self::HIGH
    }

    pub fn update(&mut self, now_ms: i64, rend: f32, pres: f32, disp: f32, stream: f32) -> bool {
        if !Self::is_half(rend, pres, disp, stream) {
            self.reset();
            return false;
        }
        if self.half_since_ms < 0 {
            self.half_since_ms = now_ms;
        }
        self.flagged = now_ms.saturating_sub(self.half_since_ms) >= Self::HOLD_MS;
        self.flagged
    }

    pub fn flagged(&self) -> bool {
        self.flagged
    }
    pub fn reset(&mut self) {
        self.half_since_ms = -1;
        self.flagged = false;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContentRateVote {
    voted: f32,
    voted_at_ms: i64,
    ever_voted: bool,
}

impl ContentRateVote {
    pub const MIN_INTERVAL_MS: i64 = 2_000;
    pub const HYSTERESIS: f32 = 0.03;
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next(&mut self, now_ms: i64, mhz: i32) -> f32 {
        if mhz <= 0 {
            return 0.0;
        }
        let hz = (mhz as f32) / 1000.0;
        if (self.voted > 0.0 && (hz - self.voted).abs() <= self.voted * Self::HYSTERESIS)
            || (self.ever_voted && now_ms.saturating_sub(self.voted_at_ms) < Self::MIN_INTERVAL_MS)
        {
            return 0.0;
        }
        self.voted = hz;
        self.voted_at_ms = now_ms;
        self.ever_voted = true;
        hz
    }

    pub fn withdraw(&mut self, now_ms: i64, mhz: i32) -> bool {
        if mhz > 0
            || self.voted <= 0.0
            || now_ms.saturating_sub(self.voted_at_ms) < Self::MIN_INTERVAL_MS
        {
            return false;
        }
        self.voted = 0.0;
        self.voted_at_ms = now_ms;
        true
    }

    pub fn invalidate(&mut self) {
        self.voted = 0.0;
    }
}

pub fn pins_window_display_mode(
    sdk: i32,
    arr: bool,
    tv: bool,
    ext: bool,
    mod_c: bool,
    res_c: bool,
) -> bool {
    !arr && ((!tv && !ext) || (mod_c && (sdk < 31 || res_c)))
}

pub fn syncs_window_display_mode_with_vote(arr: bool, tv: bool, ext: bool) -> bool {
    !arr && !tv && !ext
}

#[derive(Clone, Copy, Debug)]
pub struct PanelMode<'a> {
    pub id: i32,
    pub width: i32,
    pub height: i32,
    pub hz: f32,
    pub alternatives: &'a [f32],
}

impl PanelMode<'_> {
    pub fn same_size(&self, o: &Self) -> bool {
        self.width == o.width && self.height == o.height
    }
    pub fn switches_seamlessly_to(&self, rate: f32) -> bool {
        self.alternatives
            .iter()
            .any(|&a| (a - rate).abs() < 0.01_f32)
    }
}

pub fn holds_vote(vote_hz: f32, active_hz: f32) -> bool {
    if vote_hz <= 0.0 || active_hz <= 0.0 {
        return false;
    }
    let n = java_round_f32(active_hz / vote_hz).max(1) as f32;
    (active_hz - n * vote_hz).abs() <= 0.5_f32.max(0.01_f32 * n * vote_hz)
}

fn multiple_error(base: f32, rate: f32) -> f32 {
    (rate - (java_round_f32(rate / base).max(1) as f32) * base).abs()
}

fn better_window_mode(cand: f32, best: f32, vote_hz: f32, may_reduce: bool) -> bool {
    if (cand - best).abs() <= 0.5_f32 {
        multiple_error(vote_hz, cand) < multiple_error(vote_hz, best)
    } else if may_reduce {
        cand < best
    } else {
        cand > best
    }
}

pub fn window_mode_for_vote(
    sdk: i32,
    vote: f32,
    red: bool,
    seam: bool,
    act: &PanelMode<'_>,
    modes: &[PanelMode<'_>],
) -> Option<usize> {
    if vote <= 0.0 {
        return None;
    }
    let mut best: Option<(usize, f32)> = None;
    for (i, m) in modes.iter().enumerate() {
        if !m.same_size(act) || !holds_vote(vote, m.hz) {
            continue;
        }
        if seam && m.id != act.id && (sdk < 31 || !act.switches_seamlessly_to(m.hz)) {
            continue;
        }
        if best.is_none_or(|(_, b)| better_window_mode(m.hz, b, vote, red)) {
            best = Some((i, m.hz));
        }
    }
    best.map(|(i, _)| i)
}

pub fn max_refresh_rate(active: &PanelMode<'_>, modes: &[PanelMode<'_>], sw: i32, sh: i32) -> f32 {
    modes
        .iter()
        .filter(|m| mode_fits_stream(m.width, m.height, active.width, active.height, sw, sh))
        .fold(active.hz, |acc, m| {
            m.alternatives.iter().copied().fold(acc.max(m.hz), f32::max)
        })
}

pub fn mode_fits_stream(mw: i32, mh: i32, cw: i32, ch: i32, sw: i32, sh: i32) -> bool {
    (mw == cw && mh == ch)
        || sw <= 0
        || sh <= 0
        || (mw.max(mh) >= sw.max(sh) && mw.min(mh) >= sw.min(sh))
}

pub fn stream_frame_rate(panel_max_hz: f32) -> i32 {
    java_round_f32(panel_max_hz).clamp(1, 1000)
}

/// The rate a VRR stream asks the PC for and votes on the screen: the screen's top rate for this
/// stream, never below the rate chosen in Settings, and never above the screen's top rate at any
/// size. Android's mode list can omit rates the video pipeline takes at the stream's size (Android
/// TV reports the UI resolution), so a 60 Hz current mode must not lower a requested 120 Hz the
/// panel offers at another size: the vote stays 120 and the app's refresh-switch diagnosis reports
/// a screen that did not follow instead of calling 60 Hz success (nightjar#231). `panel_any_max_hz`
/// 0 means unknown: the requested rate then stands.
pub fn vrr_target_hz(requested_hz: f32, panel_max_hz: f32, panel_any_max_hz: f32) -> f32 {
    vrr_target_hz_with_unlock(requested_hz, panel_max_hz, panel_any_max_hz, false)
}

/// Like [`vrr_target_hz`], but when `unlock_fps` is enabled, keeps the user's requested rate even
/// if the display's reported mode list omits higher rates supported by the video plane (nightjar#231).
pub fn vrr_target_hz_with_unlock(
    requested_hz: f32,
    panel_max_hz: f32,
    panel_any_max_hz: f32,
    unlock_fps: bool,
) -> f32 {
    let finite = |hz: f32| if hz.is_finite() { hz.max(0.0) } else { 0.0 };
    let target = finite(requested_hz).max(finite(panel_max_hz));
    if unlock_fps {
        return target;
    }
    let any = finite(panel_any_max_hz);
    if any > 0.0 { target.min(any) } else { target }
}
pub fn fps_follows_display(vrr: bool, fps: i32, panel_max_hz: f32) -> bool {
    vrr || fps == stream_frame_rate(panel_max_hz)
}

#[cfg(test)]
mod tests {
    use super::Reserve::*;
    use super::*;

    #[test]
    fn balanced_uses_even_turns_when_decode_straddles_the_previous_refresh() {
        // A frame can be ready just before or just after the refresh *before* its turn.
        // Counting frames alone misses alternating short and long gaps at the same FPS.
        for (fps, multiple) in [
            (60_000, 2),
            (59_940, 2),
            (45_000, 2),
            (40_000, 3),
            (30_000, 4),
        ] {
            let hz = i64::from(fps) * multiple;
            let period = 1_000_000_000_000_i64;
            let refresh = (period + hz / 2) / hz;
            let at = |tick: i64| 1_000_000_000 + (tick * period + hz / 2) / hz;
            let mut due = 0;
            let mut frame = 0;
            let mut missed = false;
            for tick in 0..1200 {
                let vsync = at(tick) + [0, 2000, 5000, -6000, 8000, -1000, 3000][tick as usize % 7];
                if !is_frame_due(due, vsync, refresh) {
                    continue;
                }
                let ready = at(frame * multiple) - refresh
                    + [350_000, -320_000, -120_000, 210_000, -60_000][frame as usize % 5];
                if ready > vsync {
                    missed = true;
                    continue;
                }
                assert_eq!(tick, frame * multiple, "{fps} mHz, frame {frame}");
                due =
                    next_frame_time_ns_for_vsync(if missed { 0 } else { due }, vsync, refresh, fps)
                        .unwrap();
                missed = false;
                frame += 1;
            }
            assert_eq!(frame, 1200 / multiple);
        }
    }

    fn pm(id: i32, hz: f32, alts: &[f32]) -> PanelMode<'_> {
        PanelMode {
            id,
            width: 1080,
            height: 2400,
            hz,
            alternatives: alts,
        }
    }

    #[test]
    fn frame_pacing_modes_intervals_limits_and_drain_match_java() {
        assert_eq!(pyro_wave_mode(2, false, true, true), 2);
        assert_eq!(pyro_wave_mode(2, true, true, true), PYROWAVE_HOST_TIMES);
        assert_eq!(pyro_wave_mode(2, true, false, true), 0);
        assert!(uses_pyro_wave_display_clock(1, false, true));
        assert!(!uses_pyro_wave_display_clock(0, false, true));
        assert!(!uses_pyro_wave_display_clock(1, true, true));
        assert!(frame_interval_ns(999).is_none() && frame_interval_ns(1_000_001).is_none());
        assert_eq!(frame_interval_ns(60_000), Some(16_666_666));
        let b = balanced_paces_on_vsync;
        assert_eq!(b(false, true, 500, 16_666_666), Some(true));
        assert_eq!(b(true, true, 500, 16_666_666), None);
        assert_eq!(b(true, true, 120_000, 8_333_333), Some(false));
        assert_eq!(b(true, true, 60_000, 8_333_333), Some(true));
        // Stream faster than reported display refresh (e.g. 120 fps on Android TV reporting 60 Hz, #231).
        assert!(stream_exceeds_display_refresh(120_000, 16_666_666));
        assert!(stream_exceeds_display_refresh(90_000, 16_666_666));
        assert!(!stream_exceeds_display_refresh(60_000, 16_666_666));
        assert!(!stream_exceeds_display_refresh(60_000, 8_333_333));
        assert_eq!(b(false, true, 120_000, 16_666_666), Some(false));
        assert_eq!(vrr_target_hz_with_unlock(120.0, 60.0, 60.0, false), 60.0);
        assert_eq!(vrr_target_hz_with_unlock(120.0, 60.0, 60.0, true), 120.0);
        let d = should_drain_output;
        assert_eq!(d(0, 0, 0, 500, 64), Some(false));
        assert_eq!(d(0, 0, 0, 500, 0), Some(true));
        // Healthy 11 ms decode at 120 fps must not drain in Smoothest (Rubylight #176).
        assert_eq!(d(3, 1_000_000_000, 1_011_000_000, 120_000, 0), Some(false));
        assert_eq!(d(3, 1_000_000_000, 1_020_000_000, 120_000, 0), Some(false));
        assert_eq!(d(3, 1_000_000_000, 1_020_000_001, 120_000, 0), Some(true));
        assert_eq!(d(3, 100, 250_000_101, 1_000, 0), Some(true));
        assert_eq!(has_output_drain_time_remaining(-1, 500), Some(false));
        assert_eq!(has_output_drain_time_remaining(0, 500), None);
        let n = next_frame_time_ns_milli_hz;
        assert_eq!(
            next_frame_time_ns(1_000_000_000, 1_250_000_000, 100),
            Some(1_260_000_000)
        );
        assert_eq!(n(1_016_666_666, 1_010_000_000, 60_000), Some(1_033_333_332));
        // 60 fps on 120 Hz: a 1-refresh-late release (with or without callback jitter) must snap
        // forward from vsync_ns by a full 16.67 ms stream period instead of due_ns + 16.67 ms
        // (which would fire 8.33 ms later and create a 25.0 -> 8.3 ms double-judder pair).
        let iv_120 = 8_333_333_i64;
        let due_60 = 1_000_000_000_i64;
        let late_vsync = due_60 + iv_120;
        let next_late = next_frame_time_ns_for_vsync(due_60, late_vsync, iv_120, 60_000).unwrap();
        assert_eq!(next_late, late_vsync + 16_666_666);
        assert!(!is_frame_due(next_late, late_vsync + iv_120, iv_120));
        assert!(is_frame_due(next_late, late_vsync + 2 * iv_120, iv_120));
        let jittered_late = late_vsync - 5_000;
        assert_eq!(
            next_frame_time_ns_for_vsync(due_60, jittered_late, iv_120, 60_000),
            Some(jittered_late + 16_666_666)
        );
        // 60 fps on 144 Hz: 1-refresh-late (6.94 ms) also snaps cleanly.
        let iv_144 = 6_944_444_i64;
        assert_eq!(
            next_frame_time_ns_for_vsync(due_60, due_60 + iv_144, iv_144, 60_000),
            Some(due_60 + iv_144 + 16_666_666)
        );
        // 60 fps on 90 Hz normal 3:2 pulldown keeps due_ns + iv (600 frames in 900 ticks).
        let iv_90 = 11_111_111_i64;
        let mut due_90 = 0_i64;
        let mut rendered_90 = 0_i32;
        for tick in 0..900_i64 {
            let v = 1_000_000_000 + (tick * 1_000_000_000 + 45) / 90;
            if is_frame_due(due_90, v, iv_90) {
                rendered_90 += 1;
                due_90 = next_frame_time_ns_for_vsync(due_90, v, iv_90, 60_000).unwrap();
            }
        }
        assert_eq!(rendered_90, 600);
        // 59.94 fps on 60 Hz with +-5 us jitter keeps exact rate over 10 minutes.
        let iv_60 = 16_666_667_i64;
        let mut due_frac = 0_i64;
        let mut rendered_frac = 0_i32;
        for tick in 0..(60 * 600_i64) {
            let jitter = if tick % 2 == 0 { 5_000 } else { -5_000 };
            let v = 1_000_000_000 + (tick * 1_000_000_000 + 30) / 60 + jitter;
            if is_frame_due(due_frac, v, iv_60) {
                rendered_frac += 1;
                due_frac = next_frame_time_ns_for_vsync(due_frac, v, iv_60, 59_940).unwrap();
            }
        }
        assert_eq!(rendered_frac, 59_940 * 600 / 1000);
        assert_eq!(negotiated_frame_rate_milli_hz(59_940, 60), 59_940);
        assert_eq!(negotiated_frame_rate_milli_hz(59_940, 59), 59_000);
        assert_eq!(limited_frame_rate(60, 60.0), 59);
        assert_eq!(limited_frame_rate(64, 60.0), LIMIT_ABOVE_SCREEN);
        assert_eq!(limited_frame_rate(48, 48.0), LIMIT_BOGUS_SCREEN);
        assert_eq!(limited_frame_rate(0, 0.49999997), LIMIT_BOGUS_SCREEN);
        assert_eq!(limited_frame_rate(4, 0.49999997), LIMIT_ABOVE_SCREEN);
        assert_eq!(java_round_f32(0.49999997_f32), 0);
        assert_eq!(java_round_f32(0.5_f32), 1);
        assert_eq!(java_round_f32(-0.5_f32), 0);
        assert_eq!(java_round_f32(-0.50000006_f32), -1);
        assert_eq!(java_round_f32(8_388_609.0_f32), 8_388_609);
        assert_eq!(java_round_f32(-8_388_609.0_f32), -8_388_609);
        assert_eq!(java_round_f32(f32::NAN), 0);
        assert_eq!(java_round_f32(f32::INFINITY), i32::MAX);
        assert_eq!(java_round_f32(f32::NEG_INFINITY), i32::MIN);
        assert_eq!(limit_refresh_hz(120.0, 60.0, 60, false, false, 0.0), 120.0);
        assert_eq!(limit_refresh_hz(120.0, 60.0, 60, true, false, 0.0), 60.0);
        assert!(apply_output_pacing_fallback(false, false, false, 1));
        assert!(!apply_output_pacing_fallback(true, false, false, 1));
        assert!(!schedules_frames(true, 1) && schedules_frames(true, 0));
        assert!(recovers_decoder_debt(true, 3) && !recovers_decoder_debt(true, 1));
        assert!(recovers_balanced_display_debt(false, 1, true));
        assert!(!recovers_balanced_display_debt(true, 1, true));
        assert!(!recovers_balanced_display_debt(false, 1, false));
        assert!(!recovers_balanced_display_debt(false, 0, true));
        assert!(!recovers_balanced_display_debt(false, 3, true));
    }

    #[test]
    fn refresh_slots_releases_sustained_one_refresh_hold_while_preserving_short_bursts() {
        // 60 Hz panel (Shield TV Balanced, nightjar#7): one early frame latches a 1-refresh
        // (+16.67 ms) hold. Short bursts (< 300 ms) stay unshared; a continuous hold >= 300 ms
        // shares `earliest` once to clear the offset so all subsequent frames return to
        // `hold_ns == 0`.
        let (iv, lead) = (16_666_667_i64, 4_000_000_i64);
        let mut vsync = 1_000_000_000_i64;
        let mut slots = RefreshSlots::new();
        let s0 = slots.plan(vsync + 2_000_000, vsync, iv, lead, WhileNeeded);
        assert_eq!(s0.hold_ns, 0);
        // Same-refresh second output initiates a 1-refresh hold.
        let s1 = slots.plan(vsync + 4_000_000, vsync, iv, lead, WhileNeeded);
        assert!(!s1.shared && s1.hold_ns == iv);

        // The next 16 frames (267 ms): stay held without sharing (nightjar#194 burst preservation).
        for _ in 0..16 {
            vsync += iv;
            let s = slots.plan(vsync + 2_000_000, vsync, iv, lead, WhileNeeded);
            assert!(!s.shared && s.hold_ns == iv);
        }

        // Cross the 300 ms sustained-hold threshold: one frame shares `earliest` (`hold_ns == 0`).
        let mut released = false;
        for _ in 0..5 {
            vsync += iv;
            let s = slots.plan(vsync + 2_000_000, vsync, iv, lead, WhileNeeded);
            if s.shared {
                assert_eq!(s.hold_ns, 0);
                released = true;
                break;
            }
            assert_eq!(s.hold_ns, iv);
        }
        assert!(
            released,
            "sustained 1-refresh hold must release after 300 ms"
        );

        // All subsequent frames stay cleanly at `hold_ns == 0` with zero sharing.
        for _ in 0..180 {
            vsync += iv;
            let s = slots.plan(vsync + 2_000_000, vsync, iv, lead, WhileNeeded);
            assert!(!s.shared && s.hold_ns == 0);
        }
    }

    /// Pictures one refresh apart on a 120 Hz screen, each ready `early` before the latch of the
    /// refresh it is meant for. Returns the slots after `n` pictures, and the holds.
    fn pictures(reserve: Reserve, n: i64, early: impl Fn(i64) -> i64) -> (RefreshSlots, Vec<i64>) {
        pictures_at(8_333_333, reserve, n, early)
    }

    fn pictures_at(
        iv: i64,
        reserve: Reserve,
        n: i64,
        early: impl Fn(i64) -> i64,
    ) -> (RefreshSlots, Vec<i64>) {
        let lead = 10_370_000_i64;
        let mut slots = RefreshSlots::new();
        let holds = (0..n)
            .map(|i| {
                let ready = 1_000_000_000 + (i + 10) * iv - lead - early(i);
                let vsync = 1_000_000_000 + (ready - 1_000_000_000).div_euclid(iv) * iv;
                slots.plan(ready, vsync, iv, lead, reserve).hold_ns
            })
            .collect();
        (slots, holds)
    }

    /// Where the PC puts the pictures: just ahead of the latch, one in 60 a little behind it.
    fn at_the_latch(i: i64) -> i64 {
        const EARLY_US: [i64; 10] = [900, 1500, 400, 1900, 700, 1200, 2300, 100, 1600, 800];
        if i % 60 == 30 {
            -500_000
        } else {
            EARLY_US[(i % 10) as usize] * 1000
        }
    }

    #[test]
    fn a_reserve_the_pictures_still_need_is_kept_and_no_picture_is_thrown_away_for_it() {
        let (slots, holds) = pictures(WhileNeeded, 1200, at_the_latch);
        // The first late picture costs a repeat, and its reserve goes again. The second one, half a
        // second later, brings it back for good: from then on each picture has its own refresh.
        assert_eq!((slots.late(), slots.repeated()), (2, 2));
        assert_eq!((slots.shared(), slots.given_back()), (1, 1));
        assert_eq!(slots.planned(), 1199);
        assert!(holds.iter().all(|&h| h <= 8_333_333));
        // Low latency and the vsync queue still give it back by the clock.
        let (slots, _) = pictures(ByClock, 1200, at_the_latch);
        assert_eq!((slots.given_back(), slots.repeated()), (19, 20));
    }

    #[test]
    fn the_reserve_goes_once_the_pictures_come_well_ahead_of_the_latch() {
        // A second at the latch, then 3.5 ms ahead of it: after 300 ms the refresh of delay is gone for good.
        let (slots, holds) = pictures(WhileNeeded, 1200, |i| {
            if i < 120 {
                at_the_latch(i)
            } else {
                3_500_000 + (i % 3) * 200_000
            }
        });
        assert_eq!(
            (slots.repeated(), slots.shared(), slots.given_back()),
            (2, 2, 2)
        );
        let last = holds.iter().rposition(|&h| h > 0).unwrap();
        assert!((155..160).contains(&last), "held until picture {last}");
    }

    #[test]
    fn a_slower_screen_keeps_its_dearer_reserve_only_for_pictures_closer_to_the_latch() {
        // Two late pictures half a second apart, all others this many microseconds ahead of the latch:
        // the second reserve is kept or given back.
        for (hz, ahead_us, kept) in [
            (240, 2_800, true),
            (120, 2_800, true),
            (120, 3_200, false),
            (90, 2_100, true),
            (90, 2_400, false),
            (60, 1_300, true),
            (60, 1_700, false),
        ] {
            let (slots, _) = pictures_at(1_000_000_000 / hz, WhileNeeded, 2 * hz, |i| {
                if i == 5 || i == 5 + hz / 2 {
                    -500_000
                } else {
                    ahead_us * 1000
                }
            });
            assert_eq!(
                (slots.late(), slots.given_back()),
                (2, if kept { 1 } else { 2 }),
                "{ahead_us} us ahead at {hz} Hz"
            );
        }
    }

    /// A game at the stream's own speed at 60 Hz, `ahead` before the latch and moving by `ppm`, every
    /// 40th picture 2 ms later than the others. `keep` decides for each picture as the app does, and
    /// may reset the slots before it. Returns the slots, the delay the reserve added in all and the
    /// pictures planned.
    fn own_speed(
        secs: i64,
        ahead: i64,
        ppm: i64,
        keep: impl Fn(&mut RefreshSlots, i64) -> bool,
    ) -> (RefreshSlots, i64, Vec<i64>) {
        let (iv, lead) = (16_666_667_i64, 15_700_000_i64);
        let (mut slots, mut held, mut planned) = (RefreshSlots::new(), 0, Vec::new());
        for i in 0..secs * 60 {
            let late = if i % 40 == 20 { 2_000_000 } else { 0 };
            let ready =
                1_000_000_000 + (i + 10) * iv - lead - ahead + late + i * iv / 1_000_000 * ppm;
            let vsync = 1_000_000_000 + (ready - 1_000_000_000).div_euclid(iv) * iv;
            let keeps = keep(&mut slots, i);
            let reserve = if keeps { WhileNeeded } else { ByClock };
            let slot = slots.plan(ready, vsync, iv, lead, reserve);
            held += slot.hold_ns;
            planned.push(slot.vsync_ns);
        }
        (slots, held, planned)
    }

    /// What the reserve with its limit adds to each of ten minutes of pictures, in microseconds, 1 ms
    /// ahead of the latch where a late one comes every 0.7 s; how often the limit changed its mind,
    /// and the slots. Both ways have their slots reset every `reset` pictures.
    fn limited(reset: i64) -> (i64, i32, RefreshSlots) {
        let resets = |slots: &mut RefreshSlots, i: i64| {
            if i % reset == reset - 1 {
                slots.reset();
            }
        };
        let (_, by_clock, _) = own_speed(600, 1_000_000, 0, |slots, i| {
            resets(slots, i);
            false
        });
        let (before, changes) = (std::cell::Cell::new(true), std::cell::Cell::new(0));
        let (slots, held, _) = own_speed(600, 1_000_000, 0, |slots, i| {
            resets(slots, i);
            let affords = slots.affords_reserve();
            changes.set(changes.get() + i32::from(before.replace(affords) != affords));
            affords
        });
        ((held - by_clock) / 36_000 / 1_000, changes.get(), slots)
    }

    #[test]
    fn a_reserve_with_a_limit_adds_no_more_than_that_to_a_picture_however_long_it_is_needed() {
        let (clock, by_clock, _) = own_speed(600, 1_000_000, 0, |_, _| false);
        let (free, held, _) = own_speed(600, 1_000_000, 0, |_, _| true);
        assert_eq!((clock.repeated(), free.repeated()), (900, 2));
        assert!(held - by_clock > 8_000_000 * 36_000);
        let (extra_us, changes, slots) = limited(i64::MAX);
        assert!((1_700..2_280).contains(&extra_us), "{extra_us} us");
        assert!((600..800).contains(&slots.repeated()), "{slots:?}");
        // It stays by the clock until half is made up for, no to and fro at the limit.
        assert!((10..=25).contains(&changes), "{changes} changes");
    }

    #[test]
    fn a_reset_allows_the_reserve_no_more_delay() {
        // The app resets the slots after a picture it drops for the display's queue.
        let (extra_us, _, _) = limited(20 * 60);
        assert!((1_500..2_280).contains(&extra_us), "{extra_us} us");
    }

    #[test]
    fn a_slower_mode_has_made_up_for_the_reserve_of_a_faster_one_within_a_minute() {
        // Ten minutes without the limit, as on a 120 Hz screen, then calm pictures at 90 Hz.
        let (mut slots, _, _) = own_speed(600, 1_000_000, 0, |_, _| true);
        assert!(!slots.affords_reserve());
        let (iv, lead) = (11_111_111_i64, 10_000_000_i64);
        let calm = (1..10_000).find(|i| {
            let vsync = 2_000_000_000_000 + i * iv;
            slots.plan(vsync - 8_000_000, vsync, iv, lead, ByClock);
            slots.affords_reserve()
        });
        // The last late picture of the ten minutes was 19 pictures before their end, and a held one
        // counts from 0.3 seconds on: a little of the 10 seconds was paid back by then.
        assert!(
            calm.is_some_and(|n| (2_450..=2_500).contains(&n)),
            "{calm:?}"
        );
    }

    #[test]
    fn a_game_that_drifts_past_the_latch_has_its_reserve_all_the_way() {
        // From 4 ms ahead of the latch to 4 ms behind it, or the other way round.
        for (secs, ppm) in [(80, 100_i64), (80, -100), (16, 500)] {
            let ahead = 4_000_000 * ppm.signum();
            let (_, held, planned) = own_speed(secs, ahead, ppm, |_, _| true);
            let (_, limited, same) =
                own_speed(secs, ahead, ppm, |slots, _| slots.affords_reserve());
            assert!(held > 0);
            assert_eq!((limited, same), (held, planned), "{ppm} ppm");
        }
    }

    #[test]
    fn pictures_that_stay_close_to_the_latch_cost_repeats_or_delay_but_never_both() {
        // All at a steady 2.5 ms ahead of the latch but the late ones.
        let run = |n: i64, late: &dyn Fn(i64) -> bool| {
            let early = |i| {
                if late(i) {
                    -500_000
                } else {
                    2_500_000 + (i % 3) * 100_000
                }
            };
            let (slots, holds) = pictures(WhileNeeded, n, early);
            let counts = (slots.late(), slots.repeated(), slots.given_back());
            let held = holds.iter().filter(|&&h| h > 0).count();
            (counts, held, holds.iter().rposition(|&h| h > 0).unwrap())
        };
        // Less than 3 seconds apart: the reserve stays from the second one on, and none is shown again.
        for one_in in [120, 240, 340] {
            let (counts, ..) = run(6000, &|i| i % one_in == 100);
            assert_eq!(counts, (2, 2, 1), "one in {one_in}");
        }
        // Further apart: each is shown again as without the rule, and its reserve goes after 300 ms.
        for (one_in, late) in [(372, 16), (480, 13), (1200, 5)] {
            let (counts, held, _) = run(6000, &|i| i % one_in == 100);
            assert_eq!(counts, (late, late, late), "one in {one_in}");
            assert_eq!(held, 37 * late as usize, "one in {one_in}");
        }
        // Two a second apart keep it until 3 seconds after the second one, not for good.
        let (counts, _, last) = run(2400, &|i| i == 100 || i == 220);
        assert_eq!(counts, (2, 2, 2));
        assert!((610..625).contains(&last), "held until picture {last}");
        // Three within a tenth of a second are one hitch.
        let (counts, held, _) = run(2400, &|i| [100, 104, 110].contains(&i));
        assert_eq!(counts, (1, 1, 1));
        assert!(held < 50, "held for {held} pictures");
    }

    #[test]
    fn after_two_uses_the_reserve_stays_ten_seconds_however_far_ahead_pictures_come() {
        // 60 Hz and 8 ms ahead of the latch, but the late ones.
        let run = |reserve, late: &dyn Fn(i64) -> bool| {
            let early = |i| if late(i) { -500_000 } else { 8_000_000 };
            let (slots, holds) = pictures_at(16_666_667, reserve, 60 * 60, early);
            let held = holds.iter().filter(|&&h| h > 0).count();
            (slots.repeated(), held, holds.iter().rposition(|&h| h > 0))
        };
        // One every eight seconds: the reserve stays from the second one on, and none is shown again.
        let every_eight = |i: i64| i % 480 == 100;
        assert_eq!(run(AfterUse, &every_eight).0, 2);
        assert_eq!(run(WhileNeeded, &every_eight).0, 8);
        // One every eleven seconds is shown again each time, and its reserve goes after 300 ms.
        let every_eleven = |i: i64| i % 660 == 100;
        assert_eq!(run(AfterUse, &every_eleven), run(ByClock, &every_eleven));
        // Two keep it until ten seconds after the second one, not for good. One alone does not.
        let (repeated, _, last) = run(AfterUse, &|i| i == 100 || i == 200);
        assert_eq!(repeated, 2);
        let last = last.unwrap();
        assert!((800..=820).contains(&last), "held until picture {last}");
        assert_eq!(run(AfterUse, &|i| i == 100), run(ByClock, &|i| i == 100));
        // Late ones within 0.3 seconds are one hitch.
        let hitch = |i: i64| [100, 104, 110].contains(&i);
        assert_eq!(run(AfterUse, &hitch), run(ByClock, &hitch));
    }

    #[test]
    fn stalls_of_the_network_do_not_keep_the_reserve_that_stays() {
        // Every 5 seconds all pictures stop for 60 ms and come at once: one refresh does not hide that.
        let iv = 16_666_667;
        let stalls = |i: i64| {
            let since = i % 300;
            8_000_000 - (4 - since).max(0) * iv
        };
        let (slots, holds) = pictures_at(iv, AfterUse, 60 * 60, stalls);
        assert!(slots.late() >= 11, "{slots:?}");
        for (n, five_seconds) in holds.chunks(300).enumerate() {
            let held = five_seconds.iter().rposition(|&h| h > 0);
            assert!(held < Some(40), "stall {n} held until picture {held:?}");
        }
    }

    #[test]
    fn long_stalls_do_not_keep_a_reserve_that_stands_already() {
        // Two late pictures two seconds apart bring it. From then on all pictures stop for 130 ms
        // every 8 seconds and come at once, and nothing else is late.
        let iv = 16_666_667;
        let early = |i: i64| match i {
            100 | 220 => -500_000,
            480.. => 8_000_000 - (8 - i % 480).max(0) * iv,
            _ => 8_000_000,
        };
        let (_, holds) = pictures_at(iv, AfterUse, 120 * 60, early);
        assert!(holds[300..460].iter().all(|&h| h > 0), "it stands");
        for (n, eight_seconds) in holds.chunks(480).enumerate().skip(2) {
            let held = eight_seconds.iter().rposition(|&h| h > 0);
            assert!(held < Some(40), "stall {n} held until picture {held:?}");
        }
    }

    #[test]
    fn a_picture_a_little_too_early_waits_and_throws_none_away() {
        // Twice a second one picture is late, the next but four comes 10 ms ahead of its latch and one
        // more is late soon after: as uneven as a real connection.
        let uneven = |i: i64| match i % 60 {
            30 | 40 => -500_000,
            35 => 10_000_000,
            _ => 5_000_000,
        };
        let (slots, holds) = pictures(WhileNeeded, 1200, uneven);
        assert_eq!((slots.late(), slots.repeated()), (20, 20));
        assert_eq!(slots.shared(), slots.given_back(), "only for the reserve");
        assert_eq!(holds[35], 2 * 8_333_333, "it waits for its own turn");
        // Without that wait it takes the turn before it, and the second late one finds no reserve.
        let (slots, _) = pictures(ByClock, 1200, uneven);
        assert_eq!((slots.shared(), slots.repeated()), (39, 40));
        // Much too early is a burst: it replaces the one before it.
        let (slots, _) = pictures(WhileNeeded, 100, |i| {
            if i == 35 { 13_000_000 } else { uneven(i) }
        });
        assert_eq!(slots.shared() - slots.given_back(), 1);
    }

    #[test]
    fn a_stall_of_the_network_leaves_no_reserve_behind() {
        // Every 5 seconds all pictures stop for 60 ms and come at once, the others 4 ms ahead.
        let iv = 8_333_333;
        let (slots, holds) = pictures(WhileNeeded, 6000, |i| {
            let since = i % 600;
            4_000_000
                - if since < 7 {
                    (7 - since) * iv + 1_500_000
                } else {
                    0
                }
        });
        assert_eq!(slots.late(), 9);
        for (n, second) in holds.chunks(600).enumerate() {
            assert!(
                second[60..].iter().all(|&h| h == 0),
                "stall {n} left its reserve"
            );
        }
    }

    #[test]
    fn only_late_pictures_count_as_late_and_no_pause() {
        // 20 ms late: three refreshes show the picture before it again. A second without pictures is a pause.
        let (slots, _) = pictures(WhileNeeded, 400, |i| match i {
            200 => -20_000_000,
            300.. => 5_000_000 - 1_000_000_000,
            _ => 5_000_000,
        });
        assert_eq!((slots.late(), slots.repeated()), (1, 3));
    }

    #[test]
    fn refresh_slots_119_plan_share_reset_drift_and_arr_vrr_off() {
        let (iv, vsync, lead) = (8_333_333_i64, 1_000_000_000_i64, 11_330_000_i64);
        assert!(refresh_slots_applies(8_332_800, iv));
        assert!(!refresh_slots_applies(1_000_000_000 / 144, iv));
        assert!(adaptive_in_use(true, false, false) && !adaptive_in_use(true, false, true));
        let mut slots = RefreshSlots::new();
        assert!(!slots.earliest_claimed(vsync + 1_000_000, vsync, iv, lead));
        let s1 = slots.plan(vsync + 1_000_000, vsync, iv, lead, WhileNeeded);
        assert_eq!(s1.hold_ns, 0);
        assert!(slots.earliest_claimed(vsync + 2_000_000, vsync, iv, lead));
        assert!(!slots.earliest_claimed(vsync + iv + 1_000_000, vsync, iv, lead));
        let s2 = slots.plan(vsync + 2_000_000, vsync, iv, lead, WhileNeeded);
        assert_eq!(s2.hold_ns, iv);
        assert!(slots.earliest_claimed(vsync + 3_000_000, vsync, iv, lead));
        assert!(slots.earliest_claimed(vsync + iv + 1_000_000, vsync, iv, lead));
        assert!(!slots.earliest_claimed(vsync + 2 * iv + 1_000_000, vsync, iv, lead));
        assert!(!slots.earliest_claimed(vsync + 3_000_000, vsync, 16_666_667, lead));
        let s3 = slots.plan(vsync + 3_000_000, vsync, iv, lead, WhileNeeded);
        assert_eq!(s1.vsync_ns, vsync + 2 * iv);
        assert_eq!(s2.vsync_ns, s1.vsync_ns + iv);
        assert!(!s2.shared && s3.shared && s3.vsync_ns == s2.vsync_ns && s3.hold_ns == iv);
        let invalid = slots.plan(vsync + 4_000_000, 0, iv, lead, WhileNeeded);
        assert_eq!(invalid, RefreshSlot::default());
        assert_eq!(invalid.hold_ns, 0);
        assert!(!slots.earliest_claimed(vsync + 4_000_000, vsync, iv, lead));
        assert!(!slots.earliest_claimed(vsync + 4_000_000, 0, iv, lead));
        assert!(!slots.earliest_claimed(vsync + 4_000_000, vsync, 0, lead));
        slots.reset();
        assert!(slots.planned() == 2 && slots.shared() == 1);
        let mut drift = RefreshSlots::new();
        let jitter = [0_i64, 400_000, -350_000, 250_000, -400_000, 150_000];
        for f in 0..120_i64 {
            let live = vsync + f * (iv - 50_000) + jitter[(f as usize) % jitter.len()];
            assert!(!drift.earliest_claimed(live + 1_000_000, live, iv, lead));
            let slot = drift.plan(live + 1_000_000, live, iv, lead, WhileNeeded);
            assert!(
                !slot.shared && slot.hold_ns == 0 && (slot.vsync_ns - live).rem_euclid(iv) == 0
            );
            let shifted = live + 300_000;
            assert!(drift.earliest_claimed(shifted + 1_500_000, shifted, iv, lead));
        }
    }

    #[test]
    fn display_rate_168_window_pinning_content_vote_and_arr_half_rate() {
        assert_eq!(arr_state(35, true, true), ArrState::AndroidTooOld);
        assert_eq!(arr_state(36, true, false), ArrState::PanelWithoutArr);
        assert_eq!(arr_state(36, true, true), ArrState::InUse);
        let p = pins_window_display_mode;
        assert!(p(35, false, false, false, false, false));
        assert!(!p(36, true, false, false, true, true));
        assert!(!p(35, false, true, false, true, false));
        let s = syncs_window_display_mode_with_vote;
        assert!(s(false, false, false) && !s(true, false, false));
        let v = vrr_content_vote;
        assert_eq!(v(90.0, 120.0, false, &[120.0, 60.0, 90.0]), 90.0);
        assert_eq!(v(50.0, 120.0, false, &[120.0, 60.0, 90.0]), 120.0);
        let t = vrr_target_hz;
        // A 1440p VRR stream asked at 120 on a TV whose mode list reports 60 Hz for this size but
        // 120 Hz at 1080p: the request is kept, so the vote cannot settle on the current 60 Hz
        // (nightjar#231).
        assert_eq!(t(120.0, 60.000004, 120.0), 120.0);
        // Nothing proves the screen can take the asked rate anywhere: its own top stands.
        assert_eq!(t(120.0, 60.0, 60.0), 60.0);
        // An unknown top at any size leaves the request standing.
        assert_eq!(t(120.0, 60.0, 0.0), 120.0);
        // The screen's top rate still raises a lower request, as VRR always has.
        assert_eq!(t(60.0, 120.0, 120.0), 120.0);
        assert_eq!(t(30.0, 60.0, 60.0), 60.0);
        // Nothing asked and nothing known stays nothing instead of inventing a rate.
        assert_eq!(t(0.0, 0.0, 0.0), 0.0);
        assert_eq!(t(f32::NAN, 60.0, 60.0), 60.0);
        assert_eq!(t(120.0, f32::NAN, f32::NAN), 120.0);
        // Unlock FPS lets VRR ask for the stream rate even when Android only exposes 60 Hz modes.
        assert_eq!(vrr_target_hz_with_unlock(120.0, 60.0, 60.0, true), 120.0);
        assert_eq!(vrr_target_hz_with_unlock(120.0, 60.0, 60.0, false), 60.0);
        // Bogus/sub-1 Hz refresh intervals (e.g. Long.MAX_VALUE) are unknown, not "slower than stream".
        assert!(stream_exceeds_display_refresh(120_000, 16_666_666));
        assert!(!stream_exceeds_display_refresh(60_000, 16_666_666));
        assert!(!stream_exceeds_display_refresh(120_000, 0));
        assert!(!stream_exceeds_display_refresh(120_000, i64::MAX));
        assert!(!stream_exceeds_display_refresh(120_000, 10_000_000_000));
        assert_eq!(
            balanced_paces_on_vsync(true, true, 120_000, i64::MAX),
            Some(true)
        );
        let modes = [
            pm(1, 60.0, &[90.0, 120.0]),
            pm(2, 90.0, &[60.0, 120.0]),
            pm(3, 120.0, &[60.0, 90.0]),
        ];
        let w = window_mode_for_vote;
        assert_eq!(w(35, 90.0, false, true, &modes[2], &modes), Some(1));
        assert_eq!(w(35, 50.0, true, true, &modes[2], &modes), None);
        assert_eq!(max_refresh_rate(&modes[0], &modes, 1920, 1080), 120.0);
        let frac = [pm(1, 59.94, &[60.0]), pm(2, 60.0, &[59.94])];
        assert_eq!(w(35, 59.94, true, false, &frac[1], &frac), Some(0));
        let mut half = ArrHalfRateCheck::new();
        assert!(!half.update(0, 120.0, 60.0, 60.0, 120.0));
        assert!(half.update(3_000, 120.0, 60.0, 60.0, 120.0));
        assert!(!half.update(4_000, 120.0, 118.0, 120.0, 120.0));
        let mut vote = ContentRateVote::new();
        assert!(vote.next(100, 60_000) == 60.0 && vote.next(300, 59_940) == 0.0);
        vote.invalidate();
        assert!(vote.next(1_000, 60_000) == 0.0 && vote.next(2_100, 60_000) == 60.0);
        assert!(vote.withdraw(4_100, 0));
    }
}
