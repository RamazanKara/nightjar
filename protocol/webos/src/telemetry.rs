//! Stream timing histograms, clock sync (`0x5537` / `0x5510`–`0x5511`), host stage timing
//! (`0x5536`), and host pipeline rates (`0x553D`) for LG webOS TVs.
//!
//! All per-frame stage timing is stored in fixed-size histograms (`[u32; 512]`, 2 KiB per
//! stage) so recording frames on the video decode thread allocates zero heap memory.

use nightjar_desktop_config::strings::{tr, trf};
use std::fmt::Write as _;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use rubylight_protocol::capture_latency::{
    COLD_PERIOD_US, COLD_PROBES, CaptureClockReply, CaptureClockTracker, CaptureLatencyStats,
    CaptureLatencyTracker, STEADY_PERIOD_US, map_host_to_client_us,
};
use rubylight_protocol::control::{ClockSyncReply, HostTiming, HostTimingExtra};
use rubylight_protocol::pipeline_rates::{PipelineRatesReport, UNKNOWN};

/// Periodic timing summary cadence written to `nightjar.log` while statistics are visible.
pub const LOG_INTERVAL: Duration = Duration::from_secs(10);

/// Minimum frames required to flush a trailing timing summary when a stream ends early.
pub const MIN_FINAL_LOG_FRAMES: u32 = 60;

/// Maximum plausible end-to-end capture-to-submit sample (2 seconds), matching desktop's filter.
const MAX_CAPTURE_TO_SUBMIT_US: u64 = 2_000_000;

/// Probe interval for Rubylight `0x5537` clock sync (250 ms, matching desktop's `render/pump.rs`).
/// With `CaptureClockTracker`'s 16-sample ring buffer this keeps the oldest sample within ~4 s so
/// the conservative 500 ppm drift bound stays tight without exceeding the main loop's 200 ms wake
/// budget.
const CLOCK_SYNC_PERIOD_US: u64 = 250_000;

// Piecewise-linear bucket layout (512 buckets = 2 KiB inline):
//   [0,       2_000) us -> 200 buckets x 10 us     (0.01 ms resolution for submit/handoff/send)
//   [2_000,  20_000) us -> 180 buckets x 100 us    (0.1 ms resolution for encode/transfer/e2e)
//   [20_000, 120_000) us -> 100 buckets x 1_000 us (1 ms resolution for stalls)
//   [120_000, 440_000) us -> 32 buckets x 10_000 us (clamped at bucket 511)
const TIER0_BUCKETS: usize = 200;
const TIER0_STEP_US: u64 = 10;
const TIER0_END_US: u64 = TIER0_BUCKETS as u64 * TIER0_STEP_US; // 2_000

const TIER1_BUCKETS: usize = 180;
const TIER1_STEP_US: u64 = 100;
const TIER1_END_US: u64 = TIER0_END_US + TIER1_BUCKETS as u64 * TIER1_STEP_US; // 20_000

const TIER2_BUCKETS: usize = 100;
const TIER2_STEP_US: u64 = 1_000;
const TIER2_END_US: u64 = TIER1_END_US + TIER2_BUCKETS as u64 * TIER2_STEP_US; // 120_000

const TIER3_BUCKETS: usize = 32;
const TIER3_STEP_US: u64 = 10_000;

const BUCKETS: usize = TIER0_BUCKETS + TIER1_BUCKETS + TIER2_BUCKETS + TIER3_BUCKETS; // 512

#[inline]
fn bucket_index(us: u64) -> usize {
    if us < TIER0_END_US {
        (us / TIER0_STEP_US) as usize
    } else if us < TIER1_END_US {
        TIER0_BUCKETS + ((us - TIER0_END_US) / TIER1_STEP_US) as usize
    } else if us < TIER2_END_US {
        TIER0_BUCKETS + TIER1_BUCKETS + ((us - TIER1_END_US) / TIER2_STEP_US) as usize
    } else {
        let offset = (us - TIER2_END_US) / TIER3_STEP_US;
        (TIER0_BUCKETS + TIER1_BUCKETS + TIER2_BUCKETS)
            + offset.min((TIER3_BUCKETS - 1) as u64) as usize
    }
}

#[inline]
fn bucket_start_us(index: usize) -> u64 {
    if index < TIER0_BUCKETS {
        index as u64 * TIER0_STEP_US
    } else if index < TIER0_BUCKETS + TIER1_BUCKETS {
        TIER0_END_US + (index - TIER0_BUCKETS) as u64 * TIER1_STEP_US
    } else if index < TIER0_BUCKETS + TIER1_BUCKETS + TIER2_BUCKETS {
        TIER1_END_US + (index - TIER0_BUCKETS - TIER1_BUCKETS) as u64 * TIER2_STEP_US
    } else {
        TIER2_END_US
            + (index - TIER0_BUCKETS - TIER1_BUCKETS - TIER2_BUCKETS) as u64 * TIER3_STEP_US
    }
}

/// Summary statistics of one timing stage in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageStats {
    pub count: u32,
    pub mean_ms: f32,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub max_ms: f32,
}

/// Fixed-size microsecond histogram with exact count/mean/max and nearest-rank percentiles.
///
/// The 2 KiB bucket table is heap-allocated once at construction so swapping windows under a lock
/// is O(1) and recording frames allocates zero memory.
#[derive(Clone)]
pub struct Histogram {
    counts: Box<[u32; BUCKETS]>,
    count: u32,
    sum_us: u64,
    max_us: u64,
}

impl Default for Histogram {
    fn default() -> Self {
        let counts: Box<[u32; BUCKETS]> = vec![0u32; BUCKETS]
            .into_boxed_slice()
            .try_into()
            .expect("fixed bucket count");
        Self {
            counts,
            count: 0,
            sum_us: 0,
            max_us: 0,
        }
    }
}

impl Histogram {
    /// Records one microsecond duration in O(1) with zero heap allocations.
    #[inline]
    pub fn record(&mut self, us: u64) {
        let idx = bucket_index(us);
        self.counts[idx] = self.counts[idx].saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.sum_us = self.sum_us.saturating_add(us);
        self.max_us = self.max_us.max(us);
    }

    pub fn clear(&mut self) {
        if self.count == 0 {
            return;
        }
        self.counts.fill(0);
        self.count = 0;
        self.sum_us = 0;
        self.max_us = 0;
    }

    pub fn merge_from(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        for (dst, &src) in self.counts.iter_mut().zip(other.counts.iter()) {
            *dst = dst.saturating_add(src);
        }
        self.count = self.count.saturating_add(other.count);
        self.sum_us = self.sum_us.saturating_add(other.sum_us);
        self.max_us = self.max_us.max(other.max_us);
    }

    #[cfg(test)]
    pub fn storage_ptr(&self) -> *const u32 {
        self.counts.as_ptr()
    }

    /// Nearest-rank percentile over recorded samples (`p` in `0..=100`), matching desktop's
    /// `stage_times::percentile`, returned in microseconds and bounded by exact `max_us`.
    pub fn percentile_us(&self, p: usize) -> u64 {
        let n = self.count as usize;
        if n == 0 {
            return 0;
        }
        let rank = (n - 1).min((p as f64 / 100.0 * (n - 1) as f64).round() as usize);
        let mut seen = 0usize;
        for (bucket, &c) in self.counts.iter().enumerate() {
            seen += c as usize;
            if seen > rank {
                return bucket_start_us(bucket).min(self.max_us);
            }
        }
        self.max_us
    }

    pub fn stats(&self) -> Option<StageStats> {
        if self.count == 0 {
            return None;
        }
        let ms = |us: u64| us as f32 / 1000.0;
        Some(StageStats {
            count: self.count,
            mean_ms: (self.sum_us as f64 / f64::from(self.count) / 1000.0) as f32,
            p50_ms: ms(self.percentile_us(50)),
            p95_ms: ms(self.percentile_us(95)),
            p99_ms: ms(self.percentile_us(99)),
            max_ms: ms(self.max_us),
        })
    }
}

/// Per-frame client-visible timings accumulated over a window with zero heap allocations.
#[derive(Clone, Default)]
pub struct Timing {
    pub frames: u32,
    /// Host processing time from the RTP frame header (`host_processing_latency * 100` us).
    pub host_header: Histogram,
    /// First packet received to frame reassembly complete (network transfer / pacing).
    pub arrive: Histogram,
    /// Frame complete to `NDL_DirectVideoPlay` return (Nightjar queue + submit handoff).
    pub handoff: Histogram,
    /// Time spent inside `NDL_DirectVideoPlay` (blocks while NDL is full).
    pub submit: Histogram,
    /// Clock-synced end-to-end host capture to NDL submit latency, when clock sync is active.
    pub capture_to_submit: Histogram,
}

/// Client-side frame timings in milliseconds.
pub struct Summary {
    pub host_header: Option<StageStats>,
    pub arrive: StageStats,
    pub handoff: StageStats,
    pub submit: StageStats,
    pub capture_to_submit: Option<StageStats>,
}

impl Timing {
    pub fn clear(&mut self) {
        self.frames = 0;
        self.host_header.clear();
        self.arrive.clear();
        self.handoff.clear();
        self.submit.clear();
        self.capture_to_submit.clear();
    }

    pub fn merge_from(&mut self, other: &Self) {
        if other.frames == 0 {
            return;
        }
        self.frames = self.frames.saturating_add(other.frames);
        self.host_header.merge_from(&other.host_header);
        self.arrive.merge_from(&other.arrive);
        self.handoff.merge_from(&other.handoff);
        self.submit.merge_from(&other.submit);
        self.capture_to_submit.merge_from(&other.capture_to_submit);
    }

    pub fn summary(&self) -> Option<Summary> {
        if self.frames == 0 {
            return None;
        }
        Some(Summary {
            host_header: self.host_header.stats(),
            arrive: self.arrive.stats()?,
            handoff: self.handoff.stats()?,
            submit: self.submit.stats()?,
            capture_to_submit: self.capture_to_submit.stats(),
        })
    }
}

/// Host stage timings received via `0x5536` (`HostTiming` + optional `HostTimingExtra`).
#[derive(Clone, Default)]
pub struct HostTimingWindow {
    /// Capture/present to last packet handed to the host socket.
    pub host: Histogram,
    /// Capture/present to encoder input.
    pub queue: Histogram,
    /// Time inside the host encoder.
    pub encode: Histogram,
    /// First packet to last packet handed to the socket (host packet pacing / send).
    pub send: Histogram,
    /// Optional capture present to frame acquired (`HostTimingExtra::capture_us`).
    pub capture: Histogram,
}

/// Summarised host stage timings in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostTimingSummary {
    pub host: StageStats,
    pub queue: StageStats,
    pub encode: StageStats,
    pub send: StageStats,
    pub capture: Option<StageStats>,
}

impl HostTimingWindow {
    pub fn record(&mut self, timing: &HostTiming, extra: Option<&HostTimingExtra>) {
        self.host.record(u64::from(timing.host_us));
        self.queue.record(u64::from(timing.queue_us));
        self.encode.record(u64::from(timing.encode_us));
        self.send.record(u64::from(timing.send_us));
        if let Some(extra) = extra {
            self.capture.record(u64::from(extra.capture_us));
        }
    }

    pub fn clear(&mut self) {
        self.host.clear();
        self.queue.clear();
        self.encode.clear();
        self.send.clear();
        self.capture.clear();
    }

    pub fn merge_from(&mut self, other: &Self) {
        self.host.merge_from(&other.host);
        self.queue.merge_from(&other.queue);
        self.encode.merge_from(&other.encode);
        self.send.merge_from(&other.send);
        self.capture.merge_from(&other.capture);
    }

    pub fn summary(&self) -> Option<HostTimingSummary> {
        Some(HostTimingSummary {
            host: self.host.stats()?,
            queue: self.queue.stats()?,
            encode: self.encode.stats()?,
            send: self.send.stats()?,
            capture: self.capture.stats(),
        })
    }
}

/// Unwraps 90 kHz RTP timestamps into host microseconds (matching desktop's `RtpClock`).
#[derive(Default)]
struct RtpClock {
    last: Option<(u32, i64)>,
}

impl RtpClock {
    fn host_us(&mut self, rtp: u32) -> i64 {
        let ticks = match self.last {
            Some((last, ticks)) => ticks + i64::from(rtp.wrapping_sub(last) as i32),
            None => i64::from(rtp),
        };
        self.last = Some((rtp, ticks));
        ticks * 100 / 9
    }
}

/// Which host clock-sync protocol is active for this session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockMode {
    #[default]
    None,
    /// Rubylight / Moonshine `0x5537` clock sync (aligned with the 90 kHz RTP timestamp epoch).
    ClockSync,
    /// Vibepollo / Nonary Moonlight `0x5510`/`0x5511` capture-clock sync (aligned with
    /// `Frame::capture_start_host_us`).
    CaptureTiming,
}

/// Which control-stream probe to transmit next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockProbe {
    ClockSync,
    CaptureClock,
}

/// Clock offset and rolling capture-to-submit latency tracker shared across control, video, and UI.
#[derive(Default)]
pub struct ClockSyncState {
    mode: ClockMode,
    tracker: CaptureClockTracker,
    latency: CaptureLatencyTracker,
    rtp_clock: RtpClock,
    last_clock_sync_probe_us: Option<u64>,
    clock_sync_accepted: u32,
}

impl ClockSyncState {
    /// Selects the active clock domain from the host's negotiated control messages and RTSP
    /// capture-timing capability.
    ///
    /// Prefers `0x5537` (`ClockSync`) when offered, and pairs it with the unwrapped 90 kHz RTP
    /// timestamp clock; falls back to `0x5510`/`0x5511` (`CaptureTiming`) paired with
    /// `Frame::capture_start_host_us`. Keeping each probe protocol paired strictly with its own
    /// host timestamp avoids epoch mismatches on hosts whose `0x5537` and `0x5510` clocks use
    /// different origins.
    pub fn configure(&mut self, clock_sync: bool, capture_timing: bool) {
        let mode = if clock_sync {
            ClockMode::ClockSync
        } else if capture_timing {
            ClockMode::CaptureTiming
        } else {
            ClockMode::None
        };
        if mode != self.mode {
            self.mode = mode;
            self.tracker.reset();
            self.latency.clear();
            self.rtp_clock = RtpClock::default();
            self.last_clock_sync_probe_us = None;
            self.clock_sync_accepted = 0;
        }
    }

    #[cfg(test)]
    pub fn mode(&self) -> ClockMode {
        self.mode
    }

    /// Time remaining until the next clock probe should be sent, or `None` when clock sync is
    /// inactive.
    pub fn next_probe_in(&self, now_us: u64) -> Option<Duration> {
        match self.mode {
            ClockMode::None => None,
            ClockMode::ClockSync => {
                let Some(last) = self.last_clock_sync_probe_us else {
                    return Some(Duration::ZERO);
                };
                let elapsed = now_us.saturating_sub(last);
                Some(Duration::from_micros(
                    CLOCK_SYNC_PERIOD_US.saturating_sub(elapsed),
                ))
            }
            ClockMode::CaptureTiming => {
                // `CaptureClockTracker::begin_probe` enforces the exact cold/steady/timeout rules.
                let period = if self.clock_sync_accepted < COLD_PROBES {
                    COLD_PERIOD_US
                } else {
                    STEADY_PERIOD_US
                };
                Some(Duration::from_micros(period))
            }
        }
    }

    /// Returns which probe to send at `now_us` and updates probe cadence state.
    pub fn begin_probe(&mut self, now_us: u64) -> Option<ClockProbe> {
        if now_us == 0 {
            return None;
        }
        match self.mode {
            ClockMode::None => None,
            ClockMode::ClockSync => {
                if self
                    .last_clock_sync_probe_us
                    .is_some_and(|last| now_us.saturating_sub(last) < CLOCK_SYNC_PERIOD_US)
                {
                    return None;
                }
                self.last_clock_sync_probe_us = Some(now_us);
                Some(ClockProbe::ClockSync)
            }
            ClockMode::CaptureTiming => self
                .tracker
                .begin_probe(now_us)
                .then_some(ClockProbe::CaptureClock),
        }
    }

    pub fn accept_clock_sync(&mut self, reply: &ClockSyncReply, client_rx_us: u64) -> bool {
        if self.mode != ClockMode::ClockSync {
            return false;
        }
        let accepted = self.tracker.accept_clock_sync_reply(reply, client_rx_us);
        if accepted {
            self.clock_sync_accepted = self.clock_sync_accepted.saturating_add(1);
        }
        accepted
    }

    pub fn accept_capture_clock(&mut self, reply: &CaptureClockReply, client_rx_us: u64) -> bool {
        if self.mode != ClockMode::CaptureTiming {
            return false;
        }
        let accepted = self.tracker.accept_capture_reply(reply, client_rx_us);
        if accepted {
            self.clock_sync_accepted = self.clock_sync_accepted.saturating_add(1);
        }
        accepted
    }

    /// Records a frame handed to NDL at `submit_end_us` and returns the clock-synced
    /// capture-to-submit duration in microseconds when a valid clock estimate exists.
    pub fn record_submit(
        &mut self,
        frame_number: u32,
        rtp_timestamp: u32,
        capture_start_host_us: u64,
        submit_end_us: u64,
    ) -> Option<u64> {
        let host_capture_us = match self.mode {
            ClockMode::None => return None,
            ClockMode::ClockSync => {
                let host_us = self.rtp_clock.host_us(rtp_timestamp);
                u64::try_from(host_us).ok().filter(|&us| us > 0)?
            }
            ClockMode::CaptureTiming => {
                (capture_start_host_us > 0).then_some(capture_start_host_us)?
            }
        };
        let estimate = self.tracker.estimate(submit_end_us, host_capture_us)?;
        self.latency.record_submit(
            Some(u64::from(frame_number)),
            submit_end_us,
            host_capture_us,
            estimate,
        );
        let capture_client_us = map_host_to_client_us(host_capture_us, estimate.offset_us)?;
        if capture_client_us > submit_end_us {
            return None;
        }
        let e2e_us = submit_end_us - capture_client_us;
        (e2e_us < MAX_CAPTURE_TO_SUBMIT_US).then_some(e2e_us)
    }

    pub fn stats(&self, now_us: u64) -> Option<CaptureLatencyStats> {
        self.latency
            .stats(now_us, self.tracker.active_generation(now_us))
    }
}

/// Formats `0x553D` host pipeline rates for the HUD (matching desktop's `pipeline_rates_line`).
pub fn format_pipeline_rates(report: &PipelineRatesReport) -> String {
    fn rate(mhz: u32) -> String {
        if mhz == UNKNOWN {
            "-".to_owned()
        } else {
            format!("{:.1}", f64::from(mhz) / 1000.0)
        }
    }
    trf(
        "{} source, {} captured, {} encoded, {} sent, {} repeated fps",
        &[
            &rate(report.source_mhz),
            &rate(report.capture_mhz),
            &rate(report.submit_mhz),
            &rate(report.output_mhz),
            &rate(report.repeat_mhz),
        ],
    )
}

/// Formats `0x553D` host GPU drawing wait percentiles when reported by the host.
pub fn format_drawing_wait(report: &PipelineRatesReport) -> Option<String> {
    let ms = |us: u32| (us != UNKNOWN).then(|| f64::from(us) / 1000.0);
    let (half, most) = (ms(report.drawing_p50_us)?, ms(report.drawing_p95_us)?);
    Some(trf(
        "50% under {} ms, 95% under {} ms",
        &[&format!("{half:.1}"), &format!("{most:.1}")],
    ))
}

/// Accumulates 1-second windows on the UI thread and emits periodic `nightjar.log` summaries.
pub struct LogAccumulator {
    window_start: Instant,
    timing: Timing,
    host: HostTimingWindow,
    capture_bound_tenths_ms: Option<u64>,
    pipeline_rates: Option<PipelineRatesReport>,
}

impl Default for LogAccumulator {
    fn default() -> Self {
        Self::new(Instant::now())
    }
}

impl LogAccumulator {
    pub fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            timing: Timing::default(),
            host: HostTimingWindow::default(),
            capture_bound_tenths_ms: None,
            pipeline_rates: None,
        }
    }

    pub fn add(
        &mut self,
        timing: &Timing,
        host: &HostTimingWindow,
        capture_latency: Option<CaptureLatencyStats>,
        pipeline_rates: Option<PipelineRatesReport>,
    ) {
        self.timing.merge_from(timing);
        self.host.merge_from(host);
        if let Some(stats) = capture_latency {
            let tenths = stats.bound_tenths_ms();
            self.capture_bound_tenths_ms = Some(
                self.capture_bound_tenths_ms
                    .map_or(tenths, |prev| prev.max(tenths)),
            );
        }
        if pipeline_rates.is_some() {
            self.pipeline_rates = pipeline_rates;
        }
    }

    /// Returns a formatted `video: timing ...` line once [`LOG_INTERVAL`] has elapsed and resets
    /// the accumulator for the next window.
    pub fn take_if_due(&mut self, now: Instant) -> Option<String> {
        if self.timing.frames == 0
            || now.saturating_duration_since(self.window_start) < LOG_INTERVAL
        {
            return None;
        }
        let line = self.format_line();
        self.reset(now);
        line
    }

    /// Flushes a trailing summary on stream teardown if at least [`MIN_FINAL_LOG_FRAMES`] frames
    /// were recorded since the last periodic log.
    pub fn take_final(&mut self, now: Instant) -> Option<String> {
        if self.timing.frames < MIN_FINAL_LOG_FRAMES {
            self.reset(now);
            return None;
        }
        let line = self.format_line();
        self.reset(now);
        line
    }

    fn reset(&mut self, now: Instant) {
        self.window_start = now;
        self.timing.clear();
        self.host.clear();
        self.capture_bound_tenths_ms = None;
        self.pipeline_rates = None;
    }

    fn format_line(&self) -> Option<String> {
        let summary = self.timing.summary()?;
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "video: timing ({} frames, ms p50/p95/p99): transfer {:.2}/{:.2}/{:.2}, nightjar {:.2}/{:.2}/{:.2}, submit {:.2}/{:.2}/{:.2}",
            self.timing.frames,
            summary.arrive.p50_ms,
            summary.arrive.p95_ms,
            summary.arrive.p99_ms,
            summary.handoff.p50_ms,
            summary.handoff.p95_ms,
            summary.handoff.p99_ms,
            summary.submit.p50_ms,
            summary.submit.p95_ms,
            summary.submit.p99_ms,
        );
        if let Some(host) = self.host.summary() {
            let _ = write!(
                out,
                ", host {:.2}/{:.2}/{:.2} (encode {:.2}/{:.2}/{:.2}, send {:.2}/{:.2}/{:.2})",
                host.host.p50_ms,
                host.host.p95_ms,
                host.host.p99_ms,
                host.encode.p50_ms,
                host.encode.p95_ms,
                host.encode.p99_ms,
                host.send.p50_ms,
                host.send.p95_ms,
                host.send.p99_ms,
            );
        } else if let Some(hdr) = summary.host_header {
            let _ = write!(
                out,
                ", host_hdr {:.2}/{:.2}/{:.2}",
                hdr.p50_ms, hdr.p95_ms, hdr.p99_ms
            );
        }
        if let Some(c2s) = summary.capture_to_submit {
            let _ = write!(
                out,
                ", capture_to_submit {:.2}/{:.2}/{:.2}",
                c2s.p50_ms, c2s.p95_ms, c2s.p99_ms
            );
            if let Some(tenths) = self.capture_bound_tenths_ms {
                let _ = write!(out, " (±{}.{})", tenths / 10, tenths % 10);
            }
        }
        if let Some(r) = self.pipeline_rates {
            let fmt_rate = |mhz: u32| -> String {
                if mhz == UNKNOWN {
                    "-".to_owned()
                } else {
                    format!("{:.1}", f64::from(mhz) / 1000.0)
                }
            };
            let _ = write!(
                out,
                ", host_fps {}/{}/{}/{}/{}",
                fmt_rate(r.source_mhz),
                fmt_rate(r.capture_mhz),
                fmt_rate(r.submit_mhz),
                fmt_rate(r.output_mhz),
                fmt_rate(r.repeat_mhz),
            );
        }
        Some(out)
    }
}

// Allocate the complete sample and clock state only while statistics are visible.
// The control thread can never block the decoder: omit a contended diagnostic sample.
#[derive(Default)]
pub struct Collector {
    enabled: AtomicBool,
    capture_header: AtomicBool,
    active: Mutex<Option<Box<Active>>>,
}

#[derive(Default)]
struct Active {
    clock: ClockSyncState,
    timing: Timing,
    host: HostTimingWindow,
    rates: Option<PipelineRatesReport>,
}

impl Collector {
    pub fn capture_timing(&self, negotiated: bool) {
        self.capture_header.store(negotiated, Ordering::Release);
    }

    /// Sent once per visibility transition, only for host-advertised extensions.
    pub fn sync(
        &self,
        display: &mut Option<Box<Display>>,
        enabled: bool,
        offers: impl Fn(u16) -> bool,
        mut send: impl FnMut(nightjar_core::control::ClientMessage),
    ) {
        use nightjar_core::control::ClientMessage;
        use rubylight_protocol::{control, pipeline_rates};
        if enabled == display.is_some() {
            return;
        }
        *display = enabled.then(Box::default);
        self.set_enabled(enabled, enabled && offers(control::CLOCK_SYNC_MESSAGE_TYPE));
        if offers(control::HOST_TIMING_MESSAGE_TYPE) {
            send(ClientMessage::HostTimingRequest(
                control::HostTimingRequest {
                    enabled,
                    slower_games: control::SlowerGames::Unsaid,
                },
            ));
        }
        if offers(pipeline_rates::PIPELINE_RATES_MESSAGE_TYPE) {
            send(ClientMessage::PipelineRatesRequest(
                pipeline_rates::PipelineRatesRequest {
                    enabled,
                    interval_ms: 1000,
                },
            ));
        }
    }

    fn set_enabled(&self, enabled: bool, clock_sync: bool) {
        let active = enabled.then(|| {
            let mut active = Box::<Active>::default();
            active
                .clock
                .configure(clock_sync, self.capture_header.load(Ordering::Acquire));
            active
        });
        *self.active.lock().unwrap_or_else(|p| p.into_inner()) = active;
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    fn with_active<T>(&self, f: impl FnOnce(&mut Active) -> T) -> Option<T> {
        if !self.enabled() {
            return None;
        }
        self.active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_deref_mut()
            .map(f)
    }

    pub fn next_probe_in(&self, now_us: u64) -> Option<Duration> {
        self.with_active(|a| a.clock.next_probe_in(now_us))
            .flatten()
    }

    pub fn begin_probe(&self, now_us: u64) -> Option<ClockProbe> {
        self.with_active(|a| a.clock.begin_probe(now_us)).flatten()
    }

    pub fn accept_clock_sync(&self, reply: &ClockSyncReply, rx: u64) {
        self.with_active(|a| a.clock.accept_clock_sync(reply, rx));
    }

    pub fn accept_capture_clock(&self, reply: &CaptureClockReply, rx: u64) {
        self.with_active(|a| a.clock.accept_capture_clock(reply, rx));
    }

    pub fn record_host_timing(&self, records: &[(HostTiming, Option<HostTimingExtra>)]) {
        self.with_active(|a| {
            for (record, extra) in records {
                a.host.record(record, extra.as_ref());
            }
        });
    }

    pub fn set_pipeline_rates(&self, report: PipelineRatesReport) {
        self.with_active(|a| a.rates = Some(report));
    }

    pub fn record_frame(&self, frame: &nightjar_core::video::Frame, start: u64, end: u64) {
        if !self.enabled() {
            return;
        }
        let Ok(mut guard) = self.active.try_lock() else {
            return;
        };
        let Some(active) = guard.as_mut() else { return };
        let t = &mut active.timing;
        t.frames += 1;
        if frame.host_processing_latency > 0 {
            t.host_header
                .record(u64::from(frame.host_processing_latency) * 100);
        }
        t.arrive
            .record(frame.enqueue_time_us.saturating_sub(frame.receive_time_us));
        t.handoff.record(end.saturating_sub(frame.enqueue_time_us));
        t.submit.record(end.saturating_sub(start));
        if let Some(duration) = active.clock.record_submit(
            frame.number,
            frame.rtp_timestamp,
            frame.capture_start_host_us,
            end,
        ) {
            t.capture_to_submit.record(duration);
        }
    }
}

#[derive(Default)]
pub struct Display {
    timing: Timing,
    host: HostTimingWindow,
    rates: Option<PipelineRatesReport>,
    latency: Option<CaptureLatencyStats>,
    log: LogAccumulator,
}

impl Display {
    pub fn sample(&mut self, collector: &Collector, last: bool) {
        self.timing.clear();
        self.host.clear();
        collector.with_active(|active| {
            std::mem::swap(&mut self.timing, &mut active.timing);
            std::mem::swap(&mut self.host, &mut active.host);
            self.rates = active.rates.take();
            self.latency = active.clock.stats(nightjar_core::session::now_us());
        });
        self.log
            .add(&self.timing, &self.host, self.latency, self.rates);
        let now = Instant::now();
        if let Some(line) = if last {
            self.log.take_final(now)
        } else {
            self.log.take_if_due(now)
        } {
            crate::logf!("{line}");
        }
    }

    pub fn lines(&self, lines: &mut Vec<(String, String)>) -> Option<()> {
        let summary = self.timing.summary()?;
        let mut stage = |label: &str, s: StageStats| {
            lines.push((
                label.into(),
                format!(
                    "p50/p95/p99  {:.2} / {:.2} / {:.2} ms",
                    s.p50_ms, s.p95_ms, s.p99_ms
                ),
            ));
        };
        if let Some(header) = summary.host_header {
            stage(tr("Host processing"), header);
        }
        if let Some(host) = self.host.summary() {
            stage(tr("Video encoder"), host.encode);
            stage(tr("Host to network"), host.host);
        }
        stage(tr("Receive"), summary.arrive);
        stage("Nightjar", summary.handoff);
        if let Some(latency) = summary.capture_to_submit {
            stage(tr("Capture to submit"), latency);
            if let Some(bounds) = self.latency {
                let bound = bounds.bound_tenths_ms();
                lines
                    .last_mut()?
                    .1
                    .push_str(&format!(" ±{}.{} ms", bound / 10, bound % 10));
            }
        }
        if let Some(rates) = self.rates {
            lines.push((tr("Host pipeline").into(), format_pipeline_rates(&rates)));
            if let Some(wait) = format_drawing_wait(&rates) {
                lines.push((tr("Host waits for drawing").into(), wait));
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests;
