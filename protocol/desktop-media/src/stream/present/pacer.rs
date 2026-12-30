//! When each picture goes to the screen: the pacing mode a stream gets, what VRR does with the display
//! check's verdict, presenting without waiting for a refresh, and the `Pacer` that holds decoded pictures
//! for their turn.

use super::*;
use nightjar_policy::video_pacing;
pub use rubylight_protocol::present_clock::LinkProfile;

/// RTT threshold (µs) above which a wired-looking connection uses [`LinkProfile::WanWifi`].
pub const WAN_RTT_THRESHOLD_US: i64 = 12_000;

/// Chooses the [`LinkProfile`] for [`PresentClock`] from link telemetry: wireless/cellular/metered
/// links or RTT `>=` [`WAN_RTT_THRESHOLD_US`] select [`LinkProfile::WanWifi`]; wired low-RTT links
/// (or non-errored non-wireless links before the first RTT sample) select [`LinkProfile::Lan`];
/// unreadable links with no RTT sample keep [`LinkProfile::Default`].
pub fn select_link_profile(
    wireless: bool,
    network_error: bool,
    rtt_us: Option<i64>,
) -> LinkProfile {
    if wireless || rtt_us.is_some_and(|rtt| rtt >= WAN_RTT_THRESHOLD_US) {
        LinkProfile::WanWifi
    } else if rtt_us.is_some() || !network_error {
        LinkProfile::Lan
    } else {
        LinkProfile::Default
    }
}

#[path = "skipped_picture.rs"]
mod skipped_picture;
pub use skipped_picture::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacingMode {
    HostTimes,
    Immediate,
    Vsync,
}

impl PacingMode {
    pub fn label(self) -> &'static str {
        match self {
            PacingMode::HostTimes => "VRR, PC frame times",
            PacingMode::Immediate => "Immediate",
            PacingMode::Vsync => "V-Sync",
        }
    }
}

pub fn pacing(settings: &crate::config::Settings, tearing_supported: bool) -> (PacingMode, bool) {
    pacing_for(settings, tearing_supported, false)
}

pub fn pacing_for(
    settings: &crate::config::Settings,
    tearing_supported: bool,
    packed_444: bool,
) -> (PacingMode, bool) {
    let vrr = settings.vrr && tearing_supported;
    let mode = if vrr {
        if !(cfg!(windows) && packed_444) {
            PacingMode::HostTimes
        } else {
            PacingMode::Immediate
        }
    } else {
        without_vrr(settings)
    };
    (mode, vrr)
}

/// The pacing without VRR: follows the user's explicit V-Sync switch (V-Sync on, or immediate
/// when V-Sync is turned off).
pub fn without_vrr(settings: &crate::config::Settings) -> PacingMode {
    if settings.vsync {
        PacingMode::Vsync
    } else {
        PacingMode::Immediate
    }
}

/// The display's refresh grid for the PC's frame times without VRR, from a refresh time on the
/// session clock and the refresh period: a picture goes out a quarter of a refresh before the
/// desktop's deadline for its refresh (`Grid::lead_us`), and a time within half a refresh after
/// a refresh takes that one (`Grid::slack_us`), as Android's grid does.
pub fn refresh_grid(refresh_us: i64, period_ns: i64) -> Grid {
    let interval_us = period_ns / 1000;
    Grid {
        anchor_us: refresh_us,
        interval_us,
        lead_us: interval_us / 4,
        slack_us: interval_us / 2,
    }
}

/// The share of pictures, in percent, that Balanced waits for on the refresh grid, where a late one
/// costs a whole refresh. With the clock's own 60 recorded arrivals came out no evener than with
/// Low latency at 120 Hz (`tests/recorded.rs`).
const BALANCED_PERCENTILE: u8 = 95;

/// How long Balanced counts refreshes on from the last one the display told of.
const GRID_AGE_US: i64 = 1_000_000;
/// How long Balanced holds a picture back for an even beat on a display faster than the stream.
const BALANCED_WAIT_US: u64 = 2_000;

/// Whether a stream asks the GPU renderer for IMMEDIATE before MAILBOX when it presents without
/// V-Sync (`sdl::prefer_immediate`): MAILBOX never tears, so it would hold each picture for the
/// next refresh. moonlight-qt's Vulkan renderer (plvk.cpp) and chiaki-ng take IMMEDIATE with
/// V-Sync off. A VRR stream on a Wayland compositor keeps MAILBOX and gamescope takes IMMEDIATE,
/// as Nonary's moonlight-qt fork does (plvkpresentation.h).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn prefers_immediate(vrr: bool, wayland: bool, gamescope: bool) -> bool {
    !(vrr && wayland && !gamescope)
}

#[path = "gamescope_fifo.rs"]
mod gamescope_fifo;
pub use gamescope_fifo::*;

#[path = "tearing_watch.rs"]
mod tearing_watch;
pub use tearing_watch::*;

/// The longest a picture waits in the in-order frame pacings before a newer due one replaces it:
/// one frame of the stream, at most 250 ms (Android's `FramePacingPolicy.shouldDrainOutput`).
pub fn frame_us(fps: u32) -> u64 {
    (1_000_000 / u64::from(fps.max(1))).min(nightjar_policy::vsync::MAX_QUEUED_FRAME_US)
}

/// The pacing once the display check (`race_probe`) has a verdict: a VRR stream on a display that
/// scans at its own rate whatever is presented tears on nearly every present (99% of them on a
/// 120 Hz laptop panel), and a windowed stream is composed by the desktop rather than racing or
/// varying the panel (`Reason::Windowed`), so both take the pacing they would have without VRR
/// (`fallback`, from `without_vrr`): V-Sync, or immediate when the settings turn V-Sync off. Anything
/// else keeps its mode: still checking, VRR seen, or a reason that says nothing about the refresh
/// (no scan line, no restart seen under composition, a stream at the display's own rate).
pub fn after_display_check(
    mode: PacingMode,
    verdict: &super::super::scanline::Verdict,
    fallback: PacingMode,
) -> PacingMode {
    match mode {
        PacingMode::Immediate | PacingMode::HostTimes
            if verdict.fixed_refresh()
                || matches!(
                    verdict,
                    super::super::scanline::Verdict::Off(
                        super::super::scanline::Reason::Windowed,
                        _
                    )
                ) =>
        {
            fallback
        }
        mode => mode,
    }
}

#[path = "vrr.rs"]
mod vrr;
pub use vrr::*;

/// How long a picture a V-Sync present refused tries again before it gives way to the next one.
/// A picture later than the desktop's deadline misses the refresh whatever happens, so it may as
/// well wait for its turn; skipping it would show the last picture twice. Earlier than that, the next
/// picture comes in time for the same refresh, so nothing is lost. A source faster than the stream
/// moves a phase-locked stream a picture at a time, 4.2 ms from a 240 Hz monitor, which at 120 Hz
/// lands up to 5 ms past a refresh: 3 ms repeated up to 1.9% there, 5 ms up to 0.65%.
pub const REFUSED_HOLD: std::time::Duration = std::time::Duration::from_millis(5);

/// How long before a refresh the phase lock aims a stream with no refreshes to spare, ahead of its
/// own margin. A composed window's picture must be ready before the desktop's deadline, not the
/// refresh: 4.5 ms before it at 120 Hz and 5.2 ms at 60 Hz on the 780M laptop, and softer at 60 Hz, so
/// 5 ms at 120 Hz still repeated 0.25% and at 60 Hz 2.7%, where 7 ms repeated 0.2%. At most 3/5 of a
/// refresh: any later and a picture of the lock's whole range comes round behind the one before it.
pub fn deadline_before_refresh(refresh_hz: f32) -> i64 {
    if refresh_hz <= 0.0 {
        return 0;
    }
    let refresh_us = 1_000_000.0 / f64::from(refresh_hz);
    (3_000.0 + refresh_us / 4.0).min(refresh_us * 3.0 / 5.0) as i64
}

/// Whether fractional V-Sync stands aside: VRR is wanted and the display check did not fall back to
/// V-Sync (`fell_back`: a fixed-refresh or windowed display), the pacing shows pictures as they come,
/// or the player picked Ultra low latency, whether VRR is wanted or not.
pub fn fractional_vsync_stands_aside(
    vrr_wanted: bool,
    fell_back: bool,
    mode: PacingMode,
    frame_pacing: FramePacing,
) -> bool {
    vrr_wanted && !fell_back || frame_pacing.never_holds() || mode != PacingMode::Vsync
}

/// The draws a held picture's margin follows (`DrawTime`): 32, half a second at 60 fps.
pub const DRAW_TIMES: usize = 32;

/// How long the draws that come after fractional V-Sync's hold took: with Frame Warp the hold runs
/// before the shift, the upscaler or AI enhancement and the overlay, so their time comes out of
/// the margin unless it is added to it (`held_margin_us`).
#[derive(Clone, Debug, Default)]
pub struct DrawTime {
    times: [u64; DRAW_TIMES],
    largest: [u64; 4],
    len: usize,
    next: usize,
}

impl DrawTime {
    pub fn record(&mut self, us: u64) {
        let expired = self.times[self.next];
        self.times[self.next] = us;
        self.next = (self.next + 1) % DRAW_TIMES;
        if self.len < DRAW_TIMES {
            self.len += 1;
        } else if expired == us {
            return;
        } else if expired >= self.largest[3] {
            // A tracked sample may have left the window. Include its replacement
            // in the rescan, even when several samples tie for fourth.
            let mut largest = [0; 4];
            for &sample in &self.times {
                Self::insert(&mut largest, sample);
            }
            self.largest = largest;
            return;
        }
        Self::insert(&mut self.largest, us);
    }

    fn insert(largest: &mut [u64; 4], mut sample: u64) {
        if sample > largest[3] {
            for slot in largest {
                let smaller = sample.min(*slot);
                *slot = sample.max(*slot);
                sample = smaller;
            }
        }
    }

    /// The 90th percentile of the last `DRAW_TIMES` draws, None before the first.
    pub fn p90_us(&self) -> Option<u64> {
        // Nearest rank from the top is len - ceil(0.9 * len).
        (self.len != 0).then(|| self.largest[self.len / 10])
    }

    pub fn reset(&mut self) {
        if self.len != 0 {
            self.largest = [0; 4];
        }
        self.len = 0;
        self.next = 0;
    }
}

/// The base of a held picture's margin (`held_margin_us`): `set_us`, a measurement run's
/// `NIGHTJAR_HELD_MARGIN_US`, else 2 ms where nothing composes (Windows' exclusive fullscreen, a KMS plane)
/// and the desktop's deadline elsewhere (`deadline_before_refresh`).
pub fn held_base_margin_us(set_us: Option<u64>, uncomposed: bool, refresh_hz: f32) -> u64 {
    set_us.unwrap_or_else(|| {
        if uncomposed {
            2_000
        } else {
            deadline_before_refresh(refresh_hz).max(0) as u64
        }
    })
}

/// Whether a window in SDL's fullscreen with a display mode (`exclusive`) is shown without a
/// compositor: on Windows (`windows`) only. SDL emulates that fullscreen on Wayland, where the
/// compositor still schedules each picture and its deadline holds.
pub fn uncomposed_fullscreen(exclusive: bool, windows: bool) -> bool {
    exclusive && windows
}

/// The desktop's deadline a held picture's turn must make: `base_us` (the desktop's deadline, or
/// 2 ms where nothing composes), plus the draws after the hold (`draw_us`, with Frame Warp), since a
/// picture that comes late for its turn may have to draw after its hold. The sum stays under 4/5 of a
/// refresh, and never under `base_us`. The present itself goes out just after the refresh that opens
/// the turn (`phase::held_guard_us`).
pub fn held_margin_us(base_us: u64, draw_us: Option<u64>, refresh_us: u64) -> u64 {
    let Some(draw_us) = draw_us else {
        return base_us;
    };
    (base_us + draw_us).min((refresh_us * 4 / 5).max(base_us))
}

/// The longest a decoded picture lies before the render loop looks for it on a KMS plane, with some
/// room: SDL has no events to wait for there and looks every millisecond. nightjar#412's logs have
/// it spread evenly over 0 to 1.16 ms.
const KMS_WAKE_US: u64 = 1_200;

/// How long before a refresh a picture has to be ready to be shown at it. A desktop needs it
/// `deadline_before_refresh` ahead, measured on a Windows laptop: no Linux desktop has been, and
/// one may need less. Where nothing composes (`uncomposed`) it is 2 ms, and neither is more than 3/5
/// of a refresh. A KMS plane takes what is there at its late commit, `commit_us` before the refresh
/// (`Scanout::commit_margin_us`), so there it is that plus the wait for the render loop, however
/// much of a fast display's refresh they fill.
pub fn path_deadline_us(uncomposed: bool, commit_us: Option<u64>, refresh_hz: f32) -> i64 {
    let deadline_us = match commit_us {
        Some(margin_us) => margin_us + KMS_WAKE_US,
        None => held_base_margin_us(None, uncomposed, refresh_hz)
            .min((600_000.0 / f64::from(refresh_hz.max(1.0))) as u64),
    };
    deadline_us as i64
}

/// How far ahead of the refresh the phase lock aims: at the path's own deadline (`path_deadline_us`).
/// Aimed at the refresh itself, most pictures of a steering host came too late for it and waited for
/// the next one.
///
/// Two keep the refresh itself (`aims_at_the_refresh`): exclusive fullscreen that skips instead of
/// waiting, and Low latency whose presents wait where often nothing composes (`quickest`: a KMS
/// plane, X11). There the earlier aim showed its pictures later, by calculation about 4 ms on a KMS
/// plane. A picture fractional V-Sync holds for its turn is aimed at the hold's own target instead
/// (`phase::held_present_lead_us`, the refresh it is presented in plus the guard
/// `phase::held_guard_us`): aimed at the deadline, a host that steers delivered the picture after the
/// refresh that opens the turn, so the hold never waited.
pub fn phase_lock_aim_us(quickest: bool, skipping: bool, exclusive: bool, deadline_us: i64) -> i64 {
    if aims_at_the_refresh(quickest, skipping, exclusive, cfg!(target_vendor = "apple")) {
        0
    } else {
        deadline_us
    }
}

/// Whether the phase lock aims at the refresh itself and not at a deadline before it. Never on
/// Apple's displays: Metal needs a present some milliseconds before the refresh in any window, and
/// with refreshes to spare too. Aimed at the refresh, half of the pictures of a 60 fps stream could
/// miss it on a 120 Hz Mac.
pub fn aims_at_the_refresh(quickest: bool, skipping: bool, exclusive: bool, apple: bool) -> bool {
    !apple && if skipping { exclusive } else { quickest }
}

/// Whether a stream of `frame_us` a frame on a display of `refresh_hz` skips a picture instead of
/// waiting behind the one before it, at V-Sync with a frame pacing that shows the newest picture.
///
/// A present waits while the last picture has not reached the display. With a picture every
/// refresh that wait never drains: each picture waits behind the last for good, and the wait holds
/// the D3D11 lock, so the decoder's next picture waits as well. 120 fps on a 120 Hz panel took 22 ms
/// from arrival to the display that way, and 7 ms when pictures that would wait are skipped. A
/// slower stream has refreshes to spare, so it never builds this up and keeps every picture. The
/// in-order frame pacings keep theirs too.
pub fn skips_instead_of_waiting(
    mode: PacingMode,
    frame_pacing: FramePacing,
    frame_us: u64,
    refresh_hz: f32,
) -> bool {
    mode == PacingMode::Vsync
        && matches!(
            frame_pacing,
            FramePacing::Ultra | FramePacing::Latency | FramePacing::Balanced
        )
        && refresh_hz > 0.0
        && frame_us as f64 <= 1_020_000.0 / f64::from(refresh_hz)
}

#[path = "no_wait.rs"]
pub(super) mod no_wait;
pub use no_wait::{NoWait, ReadingWait};
#[cfg(any(windows, target_os = "linux"))]
pub use no_wait::{present_without_waiting, presents_at_vsync};

/// Presents with sync interval 1 when `latched` (the scan wait would cost the next picture its
/// turn, `scan_sync::ScanWait::Latch`), else with tearing. Returns whether the present succeeded.
///
/// # Safety
/// `renderer` is the live D3D11 renderer of this thread.
#[cfg(windows)]
pub unsafe fn present_adaptive(renderer: *mut SDL_Renderer, latched: bool) -> bool {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, IDXGISwapChain,
    };
    use windows::core::Interface;
    // SAFETY: caller guarantees `renderer` is the live D3D11 renderer of this thread.
    unsafe {
        let chain = crate::render_device::live_renderer_pointer(
            renderer,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
        );
        let Some(chain) = IDXGISwapChain::from_raw_borrowed(&chain) else {
            return false;
        };
        if !SDL_FlushRenderer(renderer) {
            return false;
        }
        let result = if latched {
            chain.Present(1, DXGI_PRESENT(0))
        } else {
            chain.Present(0, DXGI_PRESENT_ALLOW_TEARING)
        };
        // A present unbinds the back buffer's view: this makes SDL's next draw bind it again.
        SDL_FlushRenderer(renderer);
        result.is_ok()
    }
}

/// Only Windows has this present.
///
/// # Safety
/// Nothing to uphold here; the signature is the Windows one's.
#[cfg(not(windows))]
pub unsafe fn present_adaptive(_renderer: *mut SDL_Renderer, _latched: bool) -> bool {
    false
}

/// The swap chain's flip history: `(predecessor_known, statistics_valid, pending)`. The predecessor
/// is the last present issued; statistics are valid when the last present to reach the display is
/// not after it, and pending when that present is before it.
///
/// # Safety
/// `renderer` is the live D3D11 renderer of this thread.
#[cfg(windows)]
pub unsafe fn flip_statistics(renderer: *mut SDL_Renderer) -> (bool, bool, bool) {
    use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain};
    use windows::core::Interface;
    // SAFETY: caller guarantees `renderer` is the live D3D11 renderer of this thread.
    unsafe {
        let chain = crate::render_device::live_renderer_pointer(
            renderer,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
        );
        let Some(chain) = IDXGISwapChain::from_raw_borrowed(&chain) else {
            return (false, false, false);
        };
        let last = chain.GetLastPresentCount();
        let mut stats = DXGI_FRAME_STATISTICS::default();
        let frames = chain.GetFrameStatistics(&mut stats);
        match (last, frames) {
            (Ok(last), Ok(())) => (true, stats.PresentCount <= last, stats.PresentCount < last),
            (Ok(_), Err(_)) => (true, false, false),
            (Err(_), _) => (false, false, false),
        }
    }
}

/// Only Windows has this flip history.
///
/// # Safety
/// Nothing to uphold here; the signature is the Windows one's.
#[cfg(not(windows))]
pub unsafe fn flip_statistics(_renderer: *mut SDL_Renderer) -> (bool, bool, bool) {
    (false, false, false)
}

/// Finds the refreshes that showed a picture again although the next one was already presented, from
/// the swap chain's statistics. A gap in the stream repeats a picture too, but then the next one came
/// late and reaches the display within a refresh.
#[derive(Debug, Default)]
pub struct MissWatch {
    /// The last presents: their count and when each was issued.
    issued: [(u32, u64); 4],
    pub(super) next: usize,
    /// The picture last seen on the display: its present count and refresh.
    pub(super) shown: Option<(u32, u32)>,
}

impl MissWatch {
    pub fn presented(&mut self, count: u32, issued_us: u64) {
        self.issued[self.next % self.issued.len()] = (count, issued_us);
        self.next += 1;
    }

    /// New statistics: whether they show a picture that missed its refresh.
    pub fn seen(&mut self, flip: crate::timing_csv::Flip, refresh_us: u64) -> bool {
        let (count, refresh) = (flip.stat_present_count, flip.stat_present_refresh);
        if count == 0 || refresh == 0 || flip.stat_sync_us == 0 {
            return false;
        }
        let Some((last_count, last_refresh)) = self.shown.replace((count, refresh)) else {
            return false;
        };
        let pictures = count.wrapping_sub(last_count);
        if pictures == 0 || refresh.wrapping_sub(last_refresh) <= pictures {
            return false;
        }
        let Some(&(_, issued_us)) = self.issued.iter().find(|(issued, _)| *issued == count) else {
            return false;
        };
        let behind = u64::from(flip.stat_sync_refresh.wrapping_sub(refresh)) * refresh_us;
        flip.stat_sync_us
            .saturating_sub(behind)
            .saturating_sub(issued_us)
            > refresh_us
    }
}

/// The picture to draw now, and how many it replaced. A newer one that is due takes the place of the
/// one kept after a refused present; with none, the kept one is drawn once it is overdue.
pub fn take_over_kept<T>(due: Option<T>, kept: &mut Option<T>, overdue: bool) -> (Option<T>, u32) {
    match due {
        Some(newer) => (Some(newer), u32::from(kept.take().is_some())),
        None if overdue => (kept.take(), 0),
        None => (None, 0),
    }
}

/// A picture with its present time.
pub struct Pending {
    pub decoded: Decoded,
    pub present_us: u64,
    pub hold_us: i64,
    pub late: bool,
    /// True once `upload_take` / `scan_out` already consumed this picture into `VideoTexture`
    /// (so retrying a refused `skipped_picture` presents directly without re-uploading a
    /// consumed `GpuPlanes` `Lease` or `Picture::Taken`).
    pub uploaded: bool,
    /// True once this picture's readiness was already fed to `stream::phase::Phase` so a
    /// refused `skipped_picture` retry never double-samples the same frame.
    pub phase_sampled: bool,
    /// A HostTimes picture can remain queued across a change of mode, even with zero hold.
    pub host_timed: bool,
}

pub struct Pacer {
    pub mode: PacingMode,
    pub clock: PresentClock,
    /// Shared with the decoder thread (`Shared::pacer_backlog`): when every GPU plane set is
    /// held by a picture waiting here, the decoder drops the oldest of them instead of the
    /// newest frame.
    pub(super) pending: std::sync::Arc<std::sync::Mutex<VecDeque<Pending>>>,
    /// Reused across bursts. Returning discarded surfaces to the driver must happen
    /// after releasing the queue shared with the decoder.
    discarded: Vec<Pending>,
    /// The frame pacing setting, which applies while the mode is V-Sync.
    pub(super) frame_pacing: FramePacing,
    /// The pictures go straight to the display (KMS), where each present waits for the refresh.
    kms: bool,
    /// The display's refreshes and how long before one a picture has to be there (µs), for Balanced
    /// (`host_grid`), as last told (`set_grid`).
    grid: Option<Grid>,
    deadline_us: i64,
    /// The display's shortest refresh interval, for a clock made again.
    min_interval_us: i64,
    /// Each present waits for the display's answer to the one before (`glass_turn`), so the clock
    /// need not keep them apart.
    turns: bool,
    /// Whether the clock last learnt its delay on the refresh grid: a Balanced stream that the
    /// display check turns from VRR to V-Sync, or back, starts its delay again.
    clock_on_grid: bool,
    /// One frame of the stream (`frame_us`).
    frame_us: u64,
    fps_millihz: i32,
    /// The FPS limit's last present slot.
    last_slot_us: Option<u64>,
    /// Next stream tick, before rounding to the nearest display refresh. Zero starts a new grid.
    next_balanced_ns: i64,
    /// Refreshes each V-Sync picture is held on the display (fractional V-Sync, 1 when off).
    held_refreshes: u32,
    /// Frames waiting in the decode queue as the next picture is accepted.
    decode_queue: usize,
    decode_queue_observed: bool,
    /// Consecutive refreshes where a blocking KMS late-commit woke with exactly two due pictures
    /// (nightjar#412). Requires a sustained standing queue before replacing the older picture so
    /// single-frame jitter across the commit deadline does not cause 1/s micro-stutter.
    kms_two_deep_streak: u8,
}

impl Pacer {
    /// `min_interval_us`: the display's shortest refresh interval.
    #[cfg(test)]
    pub fn new(mode: PacingMode, min_interval_us: i64) -> Self {
        Self::with_backlog(mode, min_interval_us, Default::default())
    }

    pub fn with_backlog(
        mode: PacingMode,
        min_interval_us: i64,
        pending: std::sync::Arc<std::sync::Mutex<VecDeque<Pending>>>,
    ) -> Self {
        Self {
            mode,
            // The clock schedules in HostTimes, which needs a VRR display, and on Balanced's grid.
            clock: PresentClock::new(ClockSettings::adaptive(min_interval_us))
                .with_grid_percentile(BALANCED_PERCENTILE),
            pending,
            discarded: Vec::with_capacity(2),
            frame_pacing: FramePacing::Latency,
            kms: false,
            grid: None,
            deadline_us: 0,
            min_interval_us,
            turns: false,
            clock_on_grid: false,
            frame_us: frame_us(60),
            fps_millihz: 60_000,
            last_slot_us: None,
            next_balanced_ns: 0,
            held_refreshes: 1,
            decode_queue: 0,
            decode_queue_observed: false,
            kms_two_deep_streak: 0,
        }
    }

    /// How many frames wait in the decode queue now. Once it stays non-empty frame after frame,
    /// the decoder is behind: PC's frame times show each picture as soon as it is ready and do
    /// not learn its lateness, which is the backlog's. A network burst is paced as usual
    /// (`PresentClock::schedule_queued`).
    pub fn set_decode_queue(&mut self, queued: usize) {
        self.decode_queue = queued;
        self.decode_queue_observed = false;
    }

    /// Records one observation of the compressed decode queue for an entire drained render batch
    /// so draining multiple pictures after a render-thread stall does not count one queue sample
    /// multiple times toward `BEHIND_AFTER_FRAMES`.
    pub fn observe_decode_queue(&mut self, queued: usize) {
        self.decode_queue = queued;
        self.decode_queue_observed = true;
        self.clock.observe_decode_queue(queued);
    }

    /// The frame pacing setting and the stream's frame rate, for V-Sync.
    pub fn with_frame_pacing(mut self, frame_pacing: FramePacing, fps: u32) -> Self {
        self.frame_pacing = frame_pacing;
        self.set_fps(fps);
        self
    }

    /// Whether the pictures go straight to the display (KMS), for Balanced.
    pub fn with_kms(mut self, kms: bool) -> Self {
        self.kms = kms;
        self
    }

    /// Whether the stream has a picture for every refresh: the display's own rate, within 2%.
    fn at_display_rate(&self) -> bool {
        let refresh_us = self.min_interval_us.max(0) as u64;
        refresh_us > 0 && self.frame_us.abs_diff(refresh_us) * 50 <= refresh_us
    }

    /// Whether Balanced gives each picture a refresh of its own by the PC's clock now: at V-Sync and
    /// the display's own rate. Straight to the display (KMS) they are shown in turn instead
    /// (`in_order`). Apple's displays keep the newest picture, as their timing has not been measured.
    pub fn host_grid(&self) -> bool {
        !cfg!(target_vendor = "apple")
            && !self.kms
            && self.paced(FramePacing::Balanced)
            && self.at_display_rate()
    }

    /// How far ahead of its refresh the phase lock aims a picture on the grid: at the time it goes out
    /// (`refresh_grid`). Aimed at the deadline, ordinary jitter moved pictures between two refreshes,
    /// and at 60 Hz most waited for the later one.
    pub fn grid_aim_us(&self) -> Option<i64> {
        let lead_us = self.grid.map_or(0, |grid| grid.lead_us);
        self.host_grid().then_some(self.deadline_us + lead_us)
    }

    /// The display's refreshes and how long before one a picture has to be there, for the pictures
    /// accepted next.
    pub fn set_grid(&mut self, grid: Grid, deadline_us: i64) {
        self.grid = Some(grid);
        self.deadline_us = deadline_us.max(0);
    }

    /// Whether this stream skips a picture that would wait behind the last one, on this display.
    /// Balanced that keeps every picture keeps it as the in-order pacings do.
    pub fn skips_instead_of_waiting(&self, refresh_hz: f32) -> bool {
        !self.keeps_every_picture()
            && skips_instead_of_waiting(self.mode, self.frame_pacing, self.frame_us, refresh_hz)
    }

    /// Whether pictures are shown in turn, one a refresh, instead of the newest due one.
    pub fn keeps_every_picture(&self) -> bool {
        self.mode == PacingMode::Vsync && self.in_order()
    }

    /// Whether this stream's frame pacing shows every picture in turn while the mode is V-Sync: the
    /// FPS limit, the smoothest pacing, and Balanced straight to the display (KMS) at its own rate.
    pub fn in_order(&self) -> bool {
        match self.frame_pacing {
            FramePacing::Ultra | FramePacing::Latency => false,
            FramePacing::Balanced => self.kms && self.at_display_rate(),
            FramePacing::CapFps | FramePacing::Smoothness => true,
        }
    }

    /// Updates the display's shortest refresh interval (µs) after a display change.
    pub fn set_min_interval_us(&mut self, min_interval_us: i64) {
        if self.min_interval_us != min_interval_us {
            self.next_balanced_ns = 0;
        }
        self.min_interval_us = min_interval_us;
        self.space_presents();
    }

    /// Whether each present waits for the display's answer to the one before (`glass_turn`). Kept
    /// apart by the clock as well, pictures can wait up to a whole extra refresh here
    /// (`present_clock::Settings::min_interval_us`).
    pub fn set_turns(&mut self, turns: bool) {
        if std::mem::replace(&mut self.turns, turns) != turns {
            self.space_presents();
        }
    }

    /// Whether the pictures may take turns: not where they do not queue, as every one tears, is
    /// timed to a refresh or is to be shown in turn. With V-Sync only pictures about `as_fast` as
    /// the display queue.
    pub fn may_take_turns(&self, as_fast: bool) -> bool {
        self.mode != PacingMode::Immediate
            && (self.mode != PacingMode::Vsync || as_fast)
            && !self.keeps_every_picture()
            && !self.host_grid()
    }

    /// Whether more than one picture may be on its way for an uneven network, a second one or on fast
    /// screens a third (`GlassTurn::left_out`): with V-Sync, but not where no picture is to be held
    /// for another.
    pub fn bridges_gaps(&self) -> bool {
        self.mode == PacingMode::Vsync && !self.frame_pacing.never_holds()
    }

    fn space_presents(&mut self) {
        let apart_us = if self.turns { 0 } else { self.min_interval_us };
        self.clock.set_min_interval_us(apart_us);
    }

    /// Updates the [`PresentClock`]'s [`LinkProfile`] when changed. The tighter ones are for a display
    /// that refreshes when a picture comes. On Balanced's grid a late one costs a whole refresh, so
    /// there it is the one with the most room whatever the link.
    pub fn set_link_profile(&mut self, profile: LinkProfile) {
        let profile = if self.host_grid() {
            LinkProfile::WanWifi
        } else {
            profile
        };
        if self.clock.link_profile() != profile {
            self.clock.set_link_profile(profile);
        }
    }

    /// Active [`LinkProfile`] on the [`PresentClock`].
    pub fn link_profile(&self) -> LinkProfile {
        self.clock.link_profile()
    }

    /// Updates how many display refreshes fractional V-Sync holds each picture for (1 when off).
    pub fn set_held_refreshes(&mut self, refreshes: u32) {
        let clamped = refreshes.max(1);
        if clamped > 1 || self.mode != PacingMode::Vsync {
            self.next_balanced_ns = 0;
        }
        self.held_refreshes = clamped;
    }

    /// Maximum age of a queued in-order picture before a newer due one replaces it (`take_due`).
    /// When the display turn period (one refresh, or `held_refreshes` refreshes under fractional
    /// V-Sync) is near or slower than one stream frame (e.g. 89.89 Hz @ 90 fps, 59.94 Hz @ 60 fps,
    /// or 119.88 Hz / 120 Hz @ 60 fps holding 2 refreshes), allow one full turn plus 2 ms of
    /// scheduling jitter so steady V-Sync pacing never falsely drops frames (#175).
    pub(super) fn stale_frame_us(&self) -> u64 {
        let refresh_us = self.min_interval_us.max(0) as u64;
        let turn_us = refresh_us.saturating_mul(u64::from(self.held_refreshes.max(1)));
        if turn_us > 0 && turn_us.saturating_mul(100) >= self.frame_us.saturating_mul(98) {
            turn_us.max(self.frame_us).saturating_add(2_000)
        } else {
            self.frame_us
        }
    }

    /// Balanced uses the stream clock on faster displays when fractional V-Sync is not
    /// already spacing turns (e.g. 60 fps on 90/144 Hz, or without flip timestamps).
    fn balanced_on_clock(&self) -> bool {
        let refresh_us = self.min_interval_us.max(0) as u64;
        self.paced(FramePacing::Balanced)
            && self.held_refreshes == 1
            && refresh_us > 0
            && self.frame_us.saturating_mul(100) > refresh_us.saturating_mul(102)
    }

    /// The latest due time after a picture ready at `ready_us`: the next one, a frame later, waits
    /// at most [`BALANCED_WAIT_US`]. A late picture moves the due time back, and without this limit
    /// every picture after it waited as long. Apple's displays go without, as their timing has not
    /// been measured.
    fn latest_balanced_ns(&self, ready_us: u64) -> i64 {
        /// From the decoder thread to the render loop.
        const HANDOFF_US: u64 = 100;
        if cfg!(target_vendor = "apple") {
            return i64::MAX;
        }
        // The turn opens half a refresh before the due time.
        let half_refresh_us = self.min_interval_us.max(0) as u64 / 2;
        let next_us = ready_us + HANDOFF_US + self.frame_us;
        ((next_us + half_refresh_us + BALANCED_WAIT_US) as i64).saturating_mul(1000)
    }

    fn balanced_due_at(&self) -> Option<u64> {
        if self.next_balanced_ns == 0 || !self.balanced_on_clock() {
            return None;
        }
        let from = video_pacing::frame_due_from_ns(
            self.next_balanced_ns,
            self.min_interval_us.saturating_mul(1000),
        );
        Some(from.max(0) as u64 / 1000)
    }

    /// One frame of the stream.
    pub fn frame_us(&self) -> u64 {
        self.frame_us
    }

    /// The stream's frame rate changed.
    pub fn set_fps(&mut self, fps: u32) {
        self.set_fps_millihz(fps.saturating_mul(1000));
    }

    /// Keep a fractional rate across a live stream change, e.g. 59.94 fps.
    pub fn set_fps_millihz(&mut self, fps_millihz: u32) {
        let rate = fps_millihz.clamp(
            video_pacing::MIN_FPS_MILLI_HZ as u32,
            video_pacing::MAX_FPS_MILLI_HZ as u32,
        ) as i32;
        if self.fps_millihz != rate {
            self.next_balanced_ns = 0;
            self.last_slot_us = None;
            self.fps_millihz = rate;
            self.frame_us =
                (1_000_000_000 / rate as u64).min(nightjar_policy::vsync::MAX_QUEUED_FRAME_US);
        }
    }

    /// Whether the frame pacing setting shapes this stream's presents now.
    pub fn paced(&self, pacing: FramePacing) -> bool {
        self.mode == PacingMode::Vsync && self.frame_pacing == pacing
    }

    /// The FPS limit's slot for a picture ready at `ready_us`: a frame after the last slot, but
    /// never before the picture is ready nor more than a frame after (a late picture starts the
    /// slots again), so it holds a picture at most one frame.
    fn cap_slot(&mut self, ready_us: u64) -> u64 {
        let slot = self.last_slot_us.map_or(ready_us, |last| {
            (last + self.frame_us).clamp(ready_us, ready_us + self.frame_us)
        });
        self.last_slot_us = Some(slot);
        slot
    }

    /// Rejoin the live stream after Windows' move timer, without carrying its
    /// queue, synthetic lateness or old refresh grid into normal playback.
    #[cfg(any(target_os = "windows", test))]
    pub(in crate::stream) fn resume_after_move(&mut self, skipped: &mut Option<Pending>) -> u32 {
        self.clock.reset();
        self.grid = None;
        self.next_balanced_ns = 0;
        self.last_slot_us = None;
        let mut queue = super::super::pipeline::lock(&self.pending);
        if let Some(mut newest) = queue.pop_back().or_else(|| skipped.take()) {
            self.discarded.extend(queue.drain(..));
            newest.present_us = newest.decoded.ready_us;
            newest.hold_us = 0;
            newest.late = false;
            queue.push_back(newest);
        }
        drop(queue);
        let dropped = self.discarded.len() as u32 + u32::from(skipped.take().is_some());
        self.discarded.clear();
        dropped
    }

    /// Takes newly decoded pictures, scheduling each once, in order.
    pub fn accept(&mut self, decoded: Decoded) {
        if self.host_grid() != self.clock_on_grid {
            // A grid's lateness under the desktop's deadline is no VRR delay, nor the other way
            // round: the clock forgets the frames it saw (its clock sync stays).
            self.clock.reset();
            self.clock_on_grid = self.host_grid();
            if self.decode_queue_observed {
                self.clock.observe_decode_queue(self.decode_queue);
            }
        }
        let (present_us, hold_us, late) = match self.mode {
            PacingMode::HostTimes => {
                let s = if self.decode_queue_observed {
                    let behind = self.clock.is_decoder_behind();
                    self.clock
                        .schedule_with_behind(decoded.rtp, decoded.ready_us, behind)
                } else {
                    self.clock
                        .schedule_queued(decoded.rtp, decoded.ready_us, self.decode_queue)
                };
                (s.present_us, s.hold_us, s.late)
            }
            _ if self.host_grid() => self.schedule_on_grid(&decoded),
            _ if self.paced(FramePacing::CapFps) => {
                let slot = self.cap_slot(decoded.ready_us);
                (slot, (slot - decoded.ready_us) as i64, false)
            }
            _ => (decoded.ready_us, 0, false),
        };
        super::super::pipeline::lock(&self.pending).push_back(Pending {
            decoded,
            present_us,
            hold_us,
            late,
            uploaded: false,
            phase_sampled: false,
            host_timed: self.mode == PacingMode::HostTimes,
        });
    }

    /// When a picture on Balanced's grid goes out: its time on the PC's clock plus the learnt delay,
    /// moved onto the refresh grid. The clock sees each picture ready the deadline later than it is,
    /// so the refresh it picks is one the picture can still make; it is presented that much before
    /// the clock's release (`lead_us` ahead of the deadline), never before it is ready.
    ///
    /// Shown at once instead, as with Low latency: a picture with no cadence to keep
    /// (`PresentClock::on_cadence`), like the first ones after a still screen, and each one while the
    /// display has told no refresh for a second. Counted from an old one, a refresh could be off.
    fn schedule_on_grid(&mut self, decoded: &Decoded) -> (u64, i64, bool) {
        let ready_us = decoded.ready_us;
        let at_once = (ready_us, 0, false);
        let Some(grid) = self
            .grid
            .filter(|grid| ready_us as i64 - grid.anchor_us < GRID_AGE_US)
        else {
            return at_once;
        };
        let deadline_us = self.deadline_us as u64;
        let ready_us = ready_us + deadline_us;
        let s = if self.decode_queue_observed {
            let behind = self.clock.is_decoder_behind();
            self.clock
                .schedule_on_grid_with_behind(decoded.rtp, ready_us, grid, behind)
        } else {
            self.clock
                .schedule_on_grid_queued(decoded.rtp, ready_us, grid, self.decode_queue)
        };
        if !self.clock.on_cadence() {
            return at_once;
        }
        (s.release_us - deadline_us, s.hold_us, s.late)
    }

    /// When the next picture is due, if one is waiting.
    pub fn next_due(&self) -> Option<u64> {
        let front = super::super::pipeline::lock(&self.pending)
            .front()
            .map(|p| p.present_us)?;
        Some(match self.balanced_due_at() {
            Some(gate) => front.max(gate),
            None => front,
        })
    }

    /// The newest picture due at `now_us`; older due ones are dropped (counted in the
    /// return's second value). A pacing that shows pictures in turn (`in_order`) takes the oldest due
    /// one instead, one a refresh: an older one is dropped only once it is more than a frame old and
    /// a newer one is due.
    pub fn take_due(&mut self, now_us: u64) -> (Option<Pending>, u32) {
        self.take_due_for_kms(now_us, false)
    }

    /// Like [`Self::take_due`], with sustained-queue hysteresis when blocking fixed-refresh KMS
    /// late-commit is active (`kms_late_commit == true`, nightjar#412): a single transient two-deep
    /// arrival across the commit deadline shows both frames in turn, while a genuine standing
    /// queue (`>= 4` consecutive refreshes, a stale front frame, or `>= 3` due frames) drains
    /// immediately to keep display latency low. Ultra low latency takes the newer of every pair.
    pub fn take_due_for_kms(
        &mut self,
        now_us: u64,
        kms_late_commit: bool,
    ) -> (Option<Pending>, u32) {
        self.take_due_releasing(now_us, kms_late_commit, drop)
    }

    pub(super) fn take_due_releasing(
        &mut self,
        now_us: u64,
        kms_late_commit: bool,
        release: impl FnMut(Pending),
    ) -> (Option<Pending>, u32) {
        const KMS_SUSTAINED_QUEUE_REFRESHES: u8 = 4;
        let keeps_every_picture = self.keeps_every_picture();
        if !keeps_every_picture && self.balanced_due_at().is_some_and(|gate| now_us < gate) {
            return (None, 0);
        }
        let stale_us = self.stale_frame_us();
        let stale = |p: &Pending| now_us.saturating_sub(p.decoded.ready_us) > stale_us;
        let due = |p: &Pending| p.present_us <= now_us;
        let mut pending = super::super::pipeline::lock(&self.pending);
        let transient_pair = !keeps_every_picture
            && kms_late_commit
            && !self.frame_pacing.never_holds()
            && self.kms_two_deep_streak < KMS_SUSTAINED_QUEUE_REFRESHES - 1
            && pending.iter().take(3).take_while(|p| due(p)).count() == 2
            && !pending.front().is_some_and(stale);
        if transient_pair {
            self.kms_two_deep_streak += 1;
        } else {
            self.kms_two_deep_streak = 0;
            // Keep the last due picture. In-order modes also keep a fresh front picture.
            while pending.get(1).is_some_and(due)
                && let Some(old) = pending.pop_front_if(|p| {
                    if keeps_every_picture {
                        stale(p)
                    } else {
                        due(p)
                    }
                })
            {
                self.discarded.push(old);
            }
        }
        let chosen = pending.pop_front_if(|p| due(p));
        drop(pending);
        let dropped = self.discarded.len() as u32;
        self.discarded.drain(..).for_each(release);
        if !keeps_every_picture
            && let Some(shown) = &chosen
            && self.balanced_on_clock()
            // A picture timed by the host clock can still be queued when V-Sync
            // takes over. A second wait can let the next picture be replaced.
            && !shown.host_timed
        {
            self.next_balanced_ns = video_pacing::next_frame_time_ns_for_vsync(
                self.next_balanced_ns,
                (now_us as i64).saturating_mul(1000),
                self.min_interval_us.saturating_mul(1000),
                self.fps_millihz,
            )
            .unwrap_or(0)
            .min(self.latest_balanced_ns(shown.decoded.ready_us));
        }
        (chosen, dropped)
    }
}
