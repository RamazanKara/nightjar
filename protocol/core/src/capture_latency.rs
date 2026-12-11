//! Negotiated capture-to-display latency telemetry: Vibepollo/Nonary Moonlight capture-timing
//! header extension and conservative clock-synced end-to-end latency tracking.
//!
//! Wire interop with Nonary/Vibepollo (`2.24.0`) and Nonary/moonlight-qt (`v6.2.0-daily.203`/`204`):
//! - Host advertises `a=x-ss-video.captureTiming:1` in RTSP `DESCRIBE`.
//! - Client opts in with `a=x-ml-video.captureTiming:1` in RTSP `ANNOUNCE`.
//! - When negotiated, every video short frame header (8 bytes) is immediately followed by an
//!   unsigned little-endian 64-bit host-monotonic capture-start timestamp in microseconds (`0`
//!   when unavailable).
//! - Unsequenced control message `0x5510` (exact 8-byte LE `client_us`) requests a clock sample;
//!   the host answers unsequenced with `0x5511` (24-byte LE: `client_us`, `host_receive_us`,
//!   `host_send_us`) from the same monotonic clock used for video frame capture timestamps.
//!   (`0x5510` is disambiguated from Foundation Sunshine's 12-byte big-endian `FecSummary` by
//!   both RTSP negotiation and exact payload length: 8 vs 12 bytes.)
//!
//! [`CaptureClockTracker`] and [`CaptureLatencyTracker`] unify both Rubylight's `0x5537` clock
//! sync and Vibepollo's `0x5510`/`0x5511` exchanges with conservative half-RTT plus 500 ppm drift
//! uncertainty bounds so displayed latency never understates clock error.

use alloc::vec::Vec;

use crate::control::ClockSyncReply;

/// RTSP `DESCRIBE` attribute advertised by hosts supporting capture-timing headers.
pub const DESCRIBE_ATTRIBUTE: &str = "x-ss-video.captureTiming";
/// RTSP `ANNOUNCE` opt-in attribute sent by clients requesting capture-timing headers.
pub const ANNOUNCE_ATTRIBUTE: &str = "x-ml-video.captureTiming";
/// Size in bytes appended after the 8-byte `NV_VIDEO_SHORT_FRAME_HEADER` when negotiated.
pub const CAPTURE_TIMING_BYTES: usize = 8;

/// Unsequenced control-stream capture clock request (client -> host, 8 bytes LE).
/// Shares ID `0x5510` with Foundation Sunshine's 12-byte `FecSummary`; exact length (`8`) and
/// RTSP opt-in (`x-ml-video.captureTiming:1`) disambiguate them cleanly.
pub const CAPTURE_CLOCK_REQUEST_MESSAGE_TYPE: u16 = 0x5510;
/// Encoded size of [`CaptureClockRequest`].
pub const CAPTURE_CLOCK_REQUEST_BYTES: usize = 8;

/// Unsequenced control-stream capture clock reply (host -> client, 24 bytes LE).
pub const CAPTURE_CLOCK_REPLY_MESSAGE_TYPE: u16 = 0x5511;
/// Encoded size of [`CaptureClockReply`].
pub const CAPTURE_CLOCK_REPLY_BYTES: usize = 24;

/// Number of rapid probes on cold start before dropping to steady cadence.
pub const COLD_PROBES: u32 = 5;
/// Interval between probes during cold start (200 ms).
pub const COLD_PERIOD_US: u64 = 200_000;
/// Interval between probes once warmed up (2 s).
pub const STEADY_PERIOD_US: u64 = 2_000_000;
/// Maximum time to wait for a pending probe reply before retrying (500 ms).
pub const REPLY_TIMEOUT_US: u64 = 500_000;
/// Age past which a clock sample expires (30 s).
pub const SAMPLE_WINDOW_US: u64 = 30_000_000;
/// Conservative maximum relative clock drift (500 ppm = 1 us per 2000 us).
pub const MAX_DRIFT_DIVISOR: u64 = 2_000;
/// Maximum accepted single-probe RTT (1 s).
const MAX_ACCEPTED_RTT_US: i128 = 1_000_000;
/// Number of recent clock samples retained.
const CLOCK_SAMPLE_CAPACITY: usize = 16;

/// Rolling window for capture-to-display latency statistics (5 s).
pub const LATENCY_WINDOW_US: u64 = 5_000_000;
/// Maximum age of a display confirmation before falling back to submission timing (2 s).
pub const DISPLAY_FRESHNESS_US: u64 = 2_000_000;
/// Maximum frame samples kept in the rolling latency ring (covers 5 s up to ~500 FPS).
const LATENCY_CAPACITY: usize = 2560;

fn read_u64_le(data: &[u8], at: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&data[at..at + 8]);
    u64::from_le_bytes(bytes)
}

/// Vibepollo / Nonary Moonlight capture-clock request (`0x5510`, 8 bytes LE).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureClockRequest {
    pub client_us: u64,
}

impl CaptureClockRequest {
    pub fn encode(&self) -> [u8; CAPTURE_CLOCK_REQUEST_BYTES] {
        self.client_us.to_le_bytes()
    }

    /// Parses an exact 8-byte request. Rejects other lengths (including 12-byte `FecSummary`).
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() != CAPTURE_CLOCK_REQUEST_BYTES {
            return None;
        }
        let client_us = read_u64_le(data, 0);
        (client_us > 0).then_some(Self { client_us })
    }
}

/// Vibepollo / Nonary Moonlight capture-clock reply (`0x5511`, 24 bytes LE).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureClockReply {
    pub client_us: u64,
    pub host_receive_us: u64,
    pub host_send_us: u64,
}

impl CaptureClockReply {
    pub fn encode(&self) -> [u8; CAPTURE_CLOCK_REPLY_BYTES] {
        let mut out = [0u8; CAPTURE_CLOCK_REPLY_BYTES];
        out[0..8].copy_from_slice(&self.client_us.to_le_bytes());
        out[8..16].copy_from_slice(&self.host_receive_us.to_le_bytes());
        out[16..24].copy_from_slice(&self.host_send_us.to_le_bytes());
        out
    }

    /// Parses an exact 24-byte reply; rejects zero timestamps or host send before receive.
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() != CAPTURE_CLOCK_REPLY_BYTES {
            return None;
        }
        let reply = Self {
            client_us: read_u64_le(data, 0),
            host_receive_us: read_u64_le(data, 8),
            host_send_us: read_u64_le(data, 16),
        };
        (reply.client_us > 0
            && reply.host_receive_us > 0
            && reply.host_send_us >= reply.host_receive_us)
            .then_some(reply)
    }
}

/// Host-to-client clock offset and conservative half-width error bound at a query instant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureClockEstimate {
    /// Offset such that `client_us ≈ host_us + offset_us`.
    pub offset_us: i64,
    /// Conservative half-RTT + 500 ppm drift uncertainty bound, in microseconds.
    pub uncertainty_us: u64,
    /// Monotonic generation bumped whenever history resets due to a clock step or jump.
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct ClockSample {
    client_mid_us: u64,
    client_rx_us: u64,
    host_mid_us: u64,
    offset_us: i64,
    half_rtt_us: u64,
}

/// Conservative clock-offset tracker unifying `0x5510`/`0x5511` and `0x5537` exchanges.
///
/// Follows Nonary/moonlight-qt's conservative bound design:
/// - Never narrows uncertainty below the tightest individual probe's half-RTT (opposing path
///   asymmetry shifts the midpoint but cannot eliminate half-RTT uncertainty).
/// - Adds 500 ppm drift (`distance / 2000`, rounded up) for sample age or capture-time distance.
/// - Detects clock steps on either peer, bumps `generation`, and discards stale history.
#[derive(Clone, Debug)]
pub struct CaptureClockTracker {
    samples: [ClockSample; CLOCK_SAMPLE_CAPACITY],
    len: usize,
    next: usize,
    generation: u64,
    pending_client_tx_us: Option<u64>,
    last_probe_sent_us: Option<u64>,
    last_client_time_us: u64,
    accepted_probes: u32,
}

impl Default for CaptureClockTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureClockTracker {
    pub fn new() -> Self {
        Self {
            samples: [ClockSample::default(); CLOCK_SAMPLE_CAPACITY],
            len: 0,
            next: 0,
            generation: 1,
            pending_client_tx_us: None,
            last_probe_sent_us: None,
            last_client_time_us: 0,
            accepted_probes: 0,
        }
    }

    /// Clears all samples and pending probe state, bumping `generation`.
    pub fn reset(&mut self) {
        self.len = 0;
        self.next = 0;
        self.pending_client_tx_us = None;
        self.last_probe_sent_us = None;
        self.accepted_probes = 0;
        self.generation = self.generation.wrapping_add(1).max(1);
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the active clock generation at `now_us` if a fresh clock estimate exists.
    pub fn active_generation(&self, now_us: u64) -> Option<u64> {
        self.estimate(now_us, 0).map(|estimate| estimate.generation)
    }

    /// Returns whether a Vibepollo `0x5510` probe should be sent at `now_us` and records it.
    pub fn begin_probe(&mut self, now_us: u64) -> bool {
        if now_us == 0 {
            return false;
        }
        if now_us < self.last_client_time_us {
            // Backwards client clock invalidates all history and any in-flight probe.
            self.reset();
            self.last_client_time_us = now_us;
            return false;
        }
        if let Some(pending) = self.pending_client_tx_us {
            if now_us.saturating_sub(pending) < REPLY_TIMEOUT_US {
                return false;
            }
            self.pending_client_tx_us = None;
        }
        let period = if self.accepted_probes < COLD_PROBES {
            COLD_PERIOD_US
        } else {
            STEADY_PERIOD_US
        };
        if let Some(last_sent) = self.last_probe_sent_us
            && now_us.saturating_sub(last_sent) < period
        {
            return false;
        }
        self.last_client_time_us = now_us;
        self.pending_client_tx_us = Some(now_us);
        self.last_probe_sent_us = Some(now_us);
        true
    }

    /// Accepts a Vibepollo `0x5511` reply matching the in-flight probe started by [`Self::begin_probe`].
    pub fn accept_capture_reply(&mut self, reply: &CaptureClockReply, client_rx_us: u64) -> bool {
        let Some(expected_tx) = self.pending_client_tx_us else {
            return false;
        };
        if reply.client_us != expected_tx {
            return false;
        }
        if client_rx_us < reply.client_us
            || client_rx_us.saturating_sub(reply.client_us) > REPLY_TIMEOUT_US
        {
            return false;
        }
        self.pending_client_tx_us = None;
        self.accept_exchange(
            reply.client_us,
            reply.host_receive_us,
            reply.host_send_us,
            client_rx_us,
        )
    }

    /// Accepts a Rubylight `0x5537` clock-sync reply directly (its cadence is managed by the caller).
    pub fn accept_clock_sync_reply(&mut self, reply: &ClockSyncReply, client_rx_us: u64) -> bool {
        self.accept_exchange(
            reply.client_us,
            reply.host_receive_us,
            reply.host_send_us,
            client_rx_us,
        )
    }

    /// Core NTP-style sample ingestion with step detection and conservative half-RTT tracking.
    pub fn accept_exchange(
        &mut self,
        client_tx_us: u64,
        host_rx_us: u64,
        host_tx_us: u64,
        client_rx_us: u64,
    ) -> bool {
        if client_rx_us < client_tx_us || host_tx_us < host_rx_us || client_rx_us == 0 {
            return false;
        }
        if client_rx_us < self.last_client_time_us {
            self.reset();
            self.last_client_time_us = client_rx_us;
            return false;
        }
        self.last_client_time_us = client_rx_us;

        let t1 = i128::from(client_tx_us);
        let t2 = i128::from(host_rx_us);
        let t3 = i128::from(host_tx_us);
        let t4 = i128::from(client_rx_us);

        let rtt128 = (t4 - t1) - (t3 - t2);
        if !(0..=MAX_ACCEPTED_RTT_US).contains(&rtt128) {
            return false;
        }
        let rtt_us = rtt128 as u64;
        // Round upward so odd microsecond RTT never understates half-RTT uncertainty.
        let half_rtt_us = rtt_us.div_ceil(2);

        // Offset = ((t1 - t2) + (t4 - t3)) / 2 without 128-bit division (32-bit Android safe).
        let sum = (t1 - t2) + (t4 - t3);
        let offset128 = (sum + if sum < 0 { sum & 1 } else { 0 }) >> 1;
        let Ok(offset_us) = i64::try_from(offset128) else {
            return false;
        };

        let client_mid_us = client_tx_us + (client_rx_us - client_tx_us) / 2;
        let host_mid_us = host_rx_us + (host_tx_us - host_rx_us) / 2;

        // Detect clock step: if the new sample disagrees with the most recent sample by more than
        // their combined half-RTT bounds plus 500 ppm drift over the elapsed interval, reset
        // history and bump generation so pre-step frames are never blended with post-step frames.
        if self.len > 0 {
            let prev_idx = (self.next + CLOCK_SAMPLE_CAPACITY - 1) % CLOCK_SAMPLE_CAPACITY;
            let prev = self.samples[prev_idx];
            let dt = client_mid_us.abs_diff(prev.client_mid_us);
            let max_drift = dt.div_ceil(MAX_DRIFT_DIVISOR);
            let allowed = prev
                .half_rtt_us
                .saturating_add(half_rtt_us)
                .saturating_add(max_drift);
            let diff = offset_us.abs_diff(prev.offset_us);
            if diff > allowed || client_rx_us.saturating_sub(prev.client_rx_us) >= SAMPLE_WINDOW_US
            {
                self.len = 0;
                self.next = 0;
                self.generation = self.generation.wrapping_add(1).max(1);
            }
        }

        self.samples[self.next] = ClockSample {
            client_mid_us,
            client_rx_us,
            host_mid_us,
            offset_us,
            half_rtt_us,
        };
        self.next = (self.next + 1) % CLOCK_SAMPLE_CAPACITY;
        self.len = (self.len + 1).min(CLOCK_SAMPLE_CAPACITY);
        self.accepted_probes = self.accepted_probes.saturating_add(1);
        true
    }

    /// Selects the least-noisy offset estimate at `now_us` for a frame captured at
    /// `capture_host_us` (pass `0` when querying current clock health without a specific frame).
    ///
    /// The sample with the shortest round trip carries the least path-asymmetry error; its
    /// offset is carried forward by the drift measured between the older and the newer half
    /// of the samples, as [`ClockOffset::offset_at`](crate::present_clock::ClockOffset::offset_at)
    /// does for pacing. The bound stays conservative: that probe's half-RTT plus 500 ppm over
    /// the distance to the frame.
    pub fn estimate(&self, now_us: u64, capture_host_us: u64) -> Option<CaptureClockEstimate> {
        if self.len == 0 || now_us == 0 {
            return None;
        }
        let live = self.samples[..self.len]
            .iter()
            .copied()
            .filter(|sample| {
                // Exclude future or expired samples.
                now_us >= sample.client_rx_us && now_us - sample.client_rx_us < SAMPLE_WINDOW_US
            })
            .filter(|sample| {
                let distance_us = if capture_host_us > 0 {
                    capture_host_us.abs_diff(sample.host_mid_us)
                } else {
                    now_us.saturating_sub(sample.client_mid_us)
                };
                distance_us < SAMPLE_WINDOW_US
            });
        let mut best: Option<ClockSample> = None;
        let (mut oldest, mut newest) = (u64::MAX, 0u64);
        for sample in live.clone() {
            oldest = oldest.min(sample.client_mid_us);
            newest = newest.max(sample.client_mid_us);
            if best.is_none_or(|b| sample.half_rtt_us < b.half_rtt_us) {
                best = Some(sample);
            }
        }
        let best = best?;
        let middle = oldest + (newest - oldest) / 2;
        let older = live
            .clone()
            .filter(|sample| sample.client_mid_us < middle)
            .min_by_key(|sample| sample.half_rtt_us);
        let newer = live
            .filter(|sample| sample.client_mid_us >= middle)
            .min_by_key(|sample| sample.half_rtt_us);
        // Parts per billion, at most 1000 ppm, as `ClockOffset::offset_at` measures it; a span
        // under two seconds is too short to read drift from.
        let drift_ppb = match (older, newer) {
            (Some(a), Some(b)) if b.client_mid_us.saturating_sub(a.client_mid_us) >= 2_000_000 => {
                let dt = i64::try_from(b.client_mid_us - a.client_mid_us).ok()?;
                (b.offset_us
                    .saturating_sub(a.offset_us)
                    .clamp(-1_000_000, 1_000_000)
                    * 1_000_000_000
                    / dt)
                    .clamp(-1_000_000, 1_000_000)
            }
            _ => 0,
        };
        // A day either way keeps the product within an i64.
        let elapsed_us = if capture_host_us > 0 {
            i64::try_from(capture_host_us).ok()? - i64::try_from(best.host_mid_us).ok()?
        } else {
            i64::try_from(now_us).ok()? - i64::try_from(best.client_mid_us).ok()?
        }
        .clamp(-86_400_000_000, 86_400_000_000);
        Some(CaptureClockEstimate {
            offset_us: best
                .offset_us
                .saturating_add(elapsed_us * drift_ppb / 1_000_000_000),
            uncertainty_us: best
                .half_rtt_us
                .saturating_add(elapsed_us.unsigned_abs().div_ceil(MAX_DRIFT_DIVISOR)),
            generation: self.generation,
        })
    }
}

/// Summary statistics over the rolling 5-second capture-to-display window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureLatencyStats {
    /// True when frames have confirmed display-scanout/present timestamps; false when reporting
    /// capture-to-submit latency only.
    pub display_confirmed: bool,
    /// Median end-to-end latency in microseconds.
    pub median_us: u64,
    /// 95th-percentile end-to-end latency in microseconds.
    pub p95_us: u64,
    /// Conservative maximum uncertainty bound (clock + display) across the window, in microseconds.
    pub uncertainty_us: u64,
    /// Total eligible frames submitted inside the window.
    pub eligible: usize,
    /// Frames with confirmed display timestamps inside the window.
    pub displayed: usize,
}

impl CaptureLatencyStats {
    /// Conservative uncertainty bound rounded **upward** to tenths of a millisecond so `±X.X ms`
    /// never understates the bound (matching Nonary/moonlight-qt `b7557cb8`).
    pub fn bound_tenths_ms(&self) -> u64 {
        self.uncertainty_us.div_ceil(100)
    }

    /// HUD row label paired with [`Self::format_hud`].
    pub fn label(&self) -> &'static str {
        "Latency"
    }

    /// Formats the median latency and conservative bound for HUD display, e.g.
    /// `"12.4 ms (±0.4 ms)"` (or with p95 when `include_p95` is true).
    pub fn format_hud(&self, include_p95: bool) -> alloc::string::String {
        use core::fmt::Write;
        let mut out = alloc::string::String::new();
        let med_tenths = (self.median_us + 50) / 100;
        let bound_tenths = self.bound_tenths_ms();
        let _ = write!(
            out,
            "{}.{} ms (±{}.{} ms)",
            med_tenths / 10,
            med_tenths % 10,
            bound_tenths / 10,
            bound_tenths % 10
        );
        if include_p95 {
            let p95_tenths = (self.p95_us + 50) / 100;
            let _ = write!(out, " · p95 {}.{} ms", p95_tenths / 10, p95_tenths % 10);
        }
        if self.display_confirmed {
            out.push_str(" capture to display");
        } else {
            out.push_str(" capture to submit");
        }
        out
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct LatencySample {
    submission_us: u64,
    id: u64,
    capture_client_us: u64,
    clock_uncertainty_us: u64,
    display_us: u64,
    display_uncertainty_us: u64,
    id_valid: bool,
}

/// Maps a host monotonic microsecond timestamp to the client clock, rejecting underflow/overflow.
pub fn map_host_to_client_us(host_us: u64, offset_us: i64) -> Option<u64> {
    if host_us == 0 {
        return None;
    }
    if offset_us < 0 {
        let magnitude = offset_us.unsigned_abs();
        (host_us > magnitude).then(|| host_us - magnitude)
    } else {
        host_us.checked_add(offset_us as u64)
    }
}

/// Rolling 5-second end-to-end capture-to-display latency tracker.
#[derive(Clone, Debug)]
pub struct CaptureLatencyTracker {
    samples: Vec<LatencySample>,
    next: usize,
    last_id: u64,
    have_id: bool,
    clock_generation: u64,
    last_clock_at_us: u64,
    last_clock_offset_us: i64,
    last_clock_uncertainty_us: u64,
    last_clock_capture_us: u64,
}

impl Default for CaptureLatencyTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureLatencyTracker {
    pub fn new() -> Self {
        Self {
            samples: Vec::new(),
            next: 0,
            last_id: 0,
            have_id: false,
            clock_generation: 0,
            last_clock_at_us: 0,
            last_clock_offset_us: 0,
            last_clock_uncertainty_us: 0,
            last_clock_capture_us: 0,
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.next = 0;
        self.last_id = 0;
        self.have_id = false;
        self.last_clock_at_us = 0;
    }

    /// Records a frame submitted for presentation/display at `submission_us`, captured on the
    /// host at `capture_host_us` (mapped via `estimate`). Pass `submission_id = None` if this
    /// presenter cannot report asynchronous display completion callbacks.
    pub fn record_submit(
        &mut self,
        submission_id: Option<u64>,
        submission_us: u64,
        capture_host_us: u64,
        estimate: CaptureClockEstimate,
    ) {
        if let Some(id) = submission_id
            && self.have_id
            && id < self.last_id
        {
            self.clear();
        }
        if capture_host_us == 0 || submission_us == 0 {
            if let Some(id) = submission_id {
                self.last_id = id;
                self.have_id = true;
            }
            return;
        }
        // Reset history if clock generation changed, clock stepped backwards, or consecutive
        // estimates disagree beyond their combined conservative bounds + 500 ppm drift.
        if self.last_clock_at_us != 0 {
            let capture_distance = capture_host_us.abs_diff(self.last_clock_capture_us);
            let allowed = estimate
                .uncertainty_us
                .saturating_add(self.last_clock_uncertainty_us)
                .saturating_add(capture_distance.div_ceil(MAX_DRIFT_DIVISOR));
            let offset_diff = estimate.offset_us.abs_diff(self.last_clock_offset_us);
            if estimate.generation != self.clock_generation
                || submission_us < self.last_clock_at_us
                || offset_diff > allowed
            {
                self.clear();
            }
        }
        if let Some(id) = submission_id {
            self.last_id = id;
            self.have_id = true;
        }
        self.clock_generation = estimate.generation;
        self.last_clock_at_us = submission_us;
        self.last_clock_offset_us = estimate.offset_us;
        self.last_clock_uncertainty_us = estimate.uncertainty_us;
        self.last_clock_capture_us = capture_host_us;

        let Some(capture_client_us) = map_host_to_client_us(capture_host_us, estimate.offset_us)
        else {
            return;
        };
        if capture_client_us > submission_us {
            return;
        }
        let sample = LatencySample {
            submission_us,
            id: submission_id.unwrap_or(0),
            capture_client_us,
            clock_uncertainty_us: estimate.uncertainty_us,
            display_us: 0,
            display_uncertainty_us: 0,
            id_valid: submission_id.is_some(),
        };
        if self.samples.len() < LATENCY_CAPACITY {
            self.samples.push(sample);
            self.next = self.samples.len() % LATENCY_CAPACITY;
        } else {
            self.samples[self.next] = sample;
            self.next = (self.next + 1) % LATENCY_CAPACITY;
        }
    }

    /// Attaches a confirmed display/scanout timestamp (`display_us`, with optional presenter
    /// uncertainty `display_uncertainty_us`) to a previously submitted frame.
    pub fn record_display(
        &mut self,
        submission_id: u64,
        display_us: u64,
        display_uncertainty_us: u64,
    ) {
        if display_us == 0 || self.samples.is_empty() {
            return;
        }
        let len = self.samples.len();
        for i in 0..len {
            let idx = (self.next + len - 1 - i) % len;
            let sample = &mut self.samples[idx];
            if sample.id_valid && sample.id < submission_id {
                break;
            }
            if sample.id_valid
                && sample.id == submission_id
                && sample.display_us == 0
                && display_us >= sample.submission_us
                && display_us - sample.submission_us < DISPLAY_FRESHNESS_US
            {
                sample.display_us = display_us;
                sample.display_uncertainty_us = display_uncertainty_us;
                break;
            }
        }
    }

    /// Computes rolling 5-second statistics at `now_us` if the clock estimate is currently valid.
    pub fn stats(
        &self,
        now_us: u64,
        active_generation: Option<u64>,
    ) -> Option<CaptureLatencyStats> {
        let generation = active_generation?;
        if self.last_clock_at_us != 0 && self.clock_generation != generation {
            return None;
        }
        let in_window = |sample_us: u64, window: u64| {
            sample_us != 0 && now_us >= sample_us && now_us - sample_us < window
        };

        let display_confirmed = self
            .samples
            .iter()
            .any(|s| in_window(s.display_us, DISPLAY_FRESHNESS_US));

        let mut durations = Vec::new();
        let mut eligible = 0usize;
        let mut displayed = 0usize;
        let mut max_uncertainty_us = 0u64;

        for sample in &self.samples {
            if !in_window(sample.submission_us, LATENCY_WINDOW_US) {
                continue;
            }
            eligible += 1;
            let is_displayed = in_window(sample.display_us, LATENCY_WINDOW_US);
            if is_displayed {
                displayed += 1;
            }
            if display_confirmed && !is_displayed {
                continue;
            }
            let end_us = if display_confirmed {
                sample.display_us
            } else {
                sample.submission_us
            };
            durations.push(end_us.saturating_sub(sample.capture_client_us));
            let sample_unc = sample
                .clock_uncertainty_us
                .saturating_add(if display_confirmed {
                    sample.display_uncertainty_us
                } else {
                    0
                });
            max_uncertainty_us = max_uncertainty_us.max(sample_unc);
        }

        if durations.is_empty() {
            return None;
        }
        durations.sort_unstable();
        let count = durations.len();
        let median_us = durations[(count - 1) / 2];
        let p95_idx = (count * 95).div_ceil(100) - 1;
        let p95_us = durations[p95_idx.min(count - 1)];

        Some(CaptureLatencyStats {
            display_confirmed,
            median_us,
            p95_us,
            uncertainty_us: max_uncertainty_us,
            eligible,
            displayed,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_request_and_reply_roundtrip_and_disambiguate_fec_summary() {
        let req = CaptureClockRequest {
            client_us: 0x0102_0304_0506_0708,
        };
        let encoded = req.encode();
        assert_eq!(encoded.len(), CAPTURE_CLOCK_REQUEST_BYTES);
        assert_eq!(CaptureClockRequest::decode(&encoded), Some(req));
        // Zero timestamp or 12-byte Foundation FecSummary must be rejected.
        assert_eq!(CaptureClockRequest::decode(&[0u8; 8]), None);
        assert_eq!(CaptureClockRequest::decode(&[1u8; 12]), None);
        assert_eq!(CaptureClockRequest::decode(&[1u8; 7]), None);

        let reply = CaptureClockReply {
            client_us: 100_000,
            host_receive_us: 500_000,
            host_send_us: 500_120,
        };
        let enc_reply = reply.encode();
        assert_eq!(enc_reply.len(), CAPTURE_CLOCK_REPLY_BYTES);
        assert_eq!(CaptureClockReply::decode(&enc_reply), Some(reply));
        // Host send before receive is rejected.
        let bad_reply = CaptureClockReply {
            client_us: 100_000,
            host_receive_us: 500_120,
            host_send_us: 500_119,
        }
        .encode();
        assert_eq!(CaptureClockReply::decode(&bad_reply), None);
        assert_eq!(CaptureClockReply::decode(&enc_reply[..23]), None);
    }

    #[test]
    fn tracker_cadence_asymmetry_steps_and_drift_stay_conservative() {
        let mut tracker = CaptureClockTracker::new();
        let deliver =
            |t: &mut CaptureClockTracker, tx: u64, up_us: u64, down_us: u64, true_offset: i64| {
                assert!(t.begin_probe(tx));
                let host_rx = (tx as i64 - true_offset + up_us as i64) as u64;
                let host_tx = host_rx + 100;
                let client_rx = tx + up_us + 100 + down_us;
                assert!(t.accept_capture_reply(
                    &CaptureClockReply {
                        client_us: tx,
                        host_receive_us: host_rx,
                        host_send_us: host_tx,
                    },
                    client_rx
                ));
            };

        // Cold cadence: 5 probes at 200 ms, then 2 s steady cadence.
        let mut tx = 100_000_000u64;
        for i in 0..COLD_PROBES {
            deliver(&mut tracker, tx, 300, 400, -10_000);
            assert!(!tracker.begin_probe(tx + COLD_PERIOD_US - 1));
            if i + 1 < COLD_PROBES {
                tx += COLD_PERIOD_US;
            }
        }
        assert!(!tracker.begin_probe(tx + STEADY_PERIOD_US - 1));
        tx += STEADY_PERIOD_US;
        deliver(&mut tracker, tx, 300, 400, -10_000);

        // Estimate is conservative: half-RTT = 350 us + drift.
        let est = tracker.estimate(tx + 1_000, 0).unwrap();
        assert!(est.uncertainty_us >= 350);
        assert!(est.offset_us.abs_diff(-10_000) <= est.uncertainty_us);

        // Opposing asymmetry cannot narrow below single-probe half-RTT (3000 us).
        let mut asym = CaptureClockTracker::new();
        deliver(&mut asym, 100_000_000, 5_200, 800, -10_000);
        deliver(&mut asym, 100_200_000, 800, 5_200, -10_000);
        let est = asym.estimate(100_210_000, 100_216_000).unwrap();
        assert!(est.uncertainty_us >= 3_000);
        assert!(est.offset_us.abs_diff(-10_000) <= est.uncertainty_us);

        // Clock step bumps generation and discards old history.
        let gen_before = asym.generation();
        deliver(&mut asym, 100_400_000, 300, 400, -16_000_000);
        assert_ne!(asym.generation(), gen_before);
        let est_after = asym.estimate(100_402_000, 0).unwrap();
        assert!(est_after.offset_us.abs_diff(-16_000_000) <= est_after.uncertainty_us);

        // Backwards client clock resets history and rejects probe.
        assert!(!asym.begin_probe(100_399_999));
        assert_eq!(asym.estimate(100_400_000, 0), None);
    }

    #[test]
    fn latency_tracker_matches_display_confirmations_and_rounds_bound_up() {
        let mut latency = CaptureLatencyTracker::new();
        let est = CaptureClockEstimate {
            offset_us: 50_000,
            uncertainty_us: 301, // Must round UP to 0.4 ms, never 0.3 ms.
            generation: 1,
        };
        // Submit 3 frames: capture at 1_000_000 -> client 1_050_000; submit at 1_060_000 (10 ms);
        // display confirmed at 1_064_000 (14 ms).
        for i in 0..3u64 {
            let cap_host = 1_000_000 + i * 16_000;
            let submit = cap_host + 50_000 + 10_000 + i * 1_000;
            latency.record_submit(Some(i + 1), submit, cap_host, est);
        }
        // Before display confirmations arrive, reports capture-to-submit.
        let sub_stats = latency.stats(1_100_000, Some(1)).unwrap();
        assert!(!sub_stats.display_confirmed);
        assert_eq!(sub_stats.median_us, 11_000);
        assert_eq!(sub_stats.p95_us, 12_000);
        assert_eq!(sub_stats.bound_tenths_ms(), 4);
        assert_eq!(
            sub_stats.format_hud(false),
            "11.0 ms (±0.4 ms) capture to submit"
        );

        // Confirm display for frame 1 and 2 (+4 ms display wait, +50 us display uncertainty).
        latency.record_display(1, 1_064_000, 50);
        latency.record_display(2, 1_081_000, 50);
        let disp_stats = latency.stats(1_100_000, Some(1)).unwrap();
        assert!(disp_stats.display_confirmed);
        assert_eq!(disp_stats.eligible, 3);
        assert_eq!(disp_stats.displayed, 2);
        assert_eq!(disp_stats.median_us, 14_000);
        assert_eq!(disp_stats.p95_us, 15_000);
        assert_eq!(disp_stats.uncertainty_us, 351);
        assert_eq!(disp_stats.bound_tenths_ms(), 4);
        assert_eq!(
            disp_stats.format_hud(true),
            "14.0 ms (±0.4 ms) · p95 15.0 ms capture to display"
        );

        // Generation mismatch invalidates stale stats.
        assert_eq!(latency.stats(1_100_000, Some(2)), None);
    }

    #[test]
    fn clock_sync_0x5537_feeds_capture_clock_tracker() {
        let mut tracker = CaptureClockTracker::new();
        let reply = ClockSyncReply {
            sequence: 1,
            client_us: 2_000_000,
            host_receive_us: 500_400,
            host_send_us: 500_500,
        };
        assert!(tracker.accept_clock_sync_reply(&reply, 2_000_900));
        // RTT = (2_000_900 - 2_000_000) - 100 = 800 us -> half_rtt = 400 us.
        // Offset = ((2_000_000 - 500_400) + (2_000_900 - 500_500)) / 2 = 1_500_000 us.
        let est = tracker.estimate(2_001_000, 500_500).unwrap();
        assert_eq!(est.offset_us, 1_500_000);
        assert!(est.uncertainty_us >= 400);
    }

    #[test]
    fn estimate_extrapolates_the_least_noisy_probe_by_drift() {
        // 100 ppm of drift: the true offset is 400 us at 14 s and 800 us at 18 s.
        // The 14 s probe is the closest to the frame being measured, but its 4 ms round trip
        // leaves a 400 us midpoint bias; picking it by lowest uncertainty would report 300 us.
        // The two 0.2 ms probes bound the drift, so the 10 s one extrapolates to the truth.
        let mut tracker = CaptureClockTracker::new();
        let deliver = |t: &mut CaptureClockTracker, tx: u64, up_us: u64, down_us: u64, off: i64| {
            let host_rx = (tx as i64 - off + up_us as i64) as u64;
            let host_tx = host_rx + 100;
            let client_rx = (host_tx as i64 + off + down_us as i64) as u64;
            assert!(t.accept_clock_sync_reply(
                &ClockSyncReply {
                    sequence: 1,
                    client_us: tx,
                    host_receive_us: host_rx,
                    host_send_us: host_tx,
                },
                client_rx
            ));
        };
        deliver(&mut tracker, 10_000_000, 100, 100, 0);
        deliver(&mut tracker, 14_000_000, 2_100, 1_900, 400);
        deliver(&mut tracker, 18_000_000, 100, 100, 800);
        let est = tracker.estimate(18_000_300, 14_001_750).unwrap();
        assert_eq!(est.offset_us, 400);
        // Half of the best probe's 200 us round trip plus drift over 4 s.
        assert_eq!(est.uncertainty_us, 2_101);
        assert_eq!(est.generation, tracker.generation());
    }

    #[test]
    fn record_submit_preserves_submission_id_after_generation_change() {
        let mut latency = CaptureLatencyTracker::new();
        let gen1 = CaptureClockEstimate {
            offset_us: 10_000,
            uncertainty_us: 200,
            generation: 1,
        };
        let gen2 = CaptureClockEstimate {
            offset_us: 20_000,
            uncertainty_us: 200,
            generation: 2,
        };
        latency.record_submit(Some(10), 1_020_000, 1_000_000, gen1);
        // Generation changes on frame 11: history clears, but have_id/last_id must record 11.
        latency.record_submit(Some(11), 1_046_000, 1_016_000, gen2);
        assert!(latency.have_id);
        assert_eq!(latency.last_id, 11);
        // Confirming display for frame 11 works, and an out-of-order lower ID (9) resets cleanly.
        latency.record_display(11, 1_050_000, 0);
        let stats = latency.stats(1_060_000, Some(2)).unwrap();
        assert!(stats.display_confirmed);
        assert_eq!(stats.median_us, 14_000);
        latency.record_submit(Some(9), 1_070_000, 1_032_000, gen2);
        let after_reset = latency.stats(1_080_000, Some(2)).unwrap();
        assert!(!after_reset.display_confirmed);
        assert_eq!(after_reset.eligible, 1);
    }
}
