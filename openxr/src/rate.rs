//! Display refresh rate selection and restore (`XR_FB_display_refresh_rate`).
//!
//! Ported from Moonlight XR (`Gilleece/moonlight-android-xr` commit `c5f4d08`,
//! `app/src/main/jni/xr-renderer/xr_rate.c` and `xr_rate.h`), GPL-3.0-only,
//! Copyright (c) Sean Gilleece and Moonlight Android contributors.
//! Changed by Rubylight, 2027-01-02: adapted to Rust with automatic original-rate
//! restore on session exit so the headset never stays stuck at an altered rate.

use crate::abi::XrSession;
use crate::runtime::{OpenXrError, OpenXrRuntime};

/// Runtimes report 90.0 and 119.88 alike, so rates within this tolerance match.
pub const RATE_TOLERANCE_HZ: f32 = 0.5;
/// Never step display rate below 72 Hz automatically.
pub const RATE_FLOOR_HZ: f32 = 72.0;

/// Returns the matching offered rate if `hz` is within [`RATE_TOLERANCE_HZ`], else `None`.
pub fn rate_offered(hz: f32, rates: &[f32]) -> Option<f32> {
    if !hz.is_finite() || hz <= 0.0 {
        return None;
    }
    rates
        .iter()
        .copied()
        .find(|&r| r.is_finite() && (r - hz).abs() <= RATE_TOLERANCE_HZ)
}

fn is_whole_multiple(hz: f32, fps: f32) -> bool {
    let n = (hz / fps).round();
    n >= 2.0 && (hz - n * fps).abs() <= RATE_TOLERANCE_HZ
}

/// Chooses the best runtime-offered display refresh rate for a stream at `fps`:
/// 1. exact match (within 0.5 Hz);
/// 2. lowest whole multiple `>= 2x` when `allow_multiples` is true (e.g. 120 Hz for 60 fps);
/// 3. nearest rate strictly above `fps`;
/// 4. highest rate the headset offers.
pub fn rate_for_stream(fps: f32, rates: &[f32], allow_multiples: bool) -> Option<f32> {
    if !fps.is_finite() || fps <= 0.0 || rates.is_empty() {
        return None;
    }
    if let Some(exact) = rate_offered(fps, rates) {
        return Some(exact);
    }
    let mut multiple: Option<f32> = None;
    let mut above: Option<f32> = None;
    let mut highest: Option<f32> = None;
    for &hz in rates {
        if !hz.is_finite() || hz <= 0.0 {
            continue;
        }
        if highest.is_none_or(|cur| hz > cur) {
            highest = Some(hz);
        }
        if hz > fps && above.is_none_or(|cur| hz < cur) {
            above = Some(hz);
        }
        if allow_multiples && is_whole_multiple(hz, fps) && multiple.is_none_or(|cur| hz < cur) {
            multiple = Some(hz);
        }
    }
    multiple.or(above).or(highest)
}

/// Steps down one tier from `current_hz` without dropping below `floor_hz`.
pub fn rate_step_down(current_hz: f32, rates: &[f32], floor_hz: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for &r in rates {
        if r.is_finite()
            && r < current_hz - RATE_TOLERANCE_HZ
            && r >= floor_hz - RATE_TOLERANCE_HZ
            && best.is_none_or(|cur| r > cur)
        {
            best = Some(r);
        }
    }
    best
}

/// Tracks the headset's supported refresh rates and original rate so every exit restores it.
#[derive(Clone, Debug, Default)]
pub struct DisplayRateGuard {
    supported: Vec<f32>,
    original_hz: Option<f32>,
    current_hz: Option<f32>,
}

impl DisplayRateGuard {
    /// Queries supported rates and the active rate on session open.
    pub fn probe<R: OpenXrRuntime>(runtime: &R, session: XrSession) -> Self {
        let supported = runtime
            .enumerate_display_refresh_rates(session)
            .unwrap_or_default();
        let original_hz = runtime
            .get_display_refresh_rate(session)
            .ok()
            .filter(|&r| r > 0.0);
        Self {
            supported,
            original_hz,
            current_hz: original_hz,
        }
    }

    pub fn supported_rates(&self) -> &[f32] {
        &self.supported
    }

    pub fn current_hz(&self) -> Option<f32> {
        self.current_hz
    }

    pub fn original_hz(&self) -> Option<f32> {
        self.original_hz
    }

    /// Requests the best supported refresh rate for `stream_fps`. When `passthrough_active` is
    /// true and the runtime offers 72 Hz, prefers 72 Hz if `stream_fps <= 72` (Meta Horizon MR
    /// camera-sync recommendation).
    pub fn apply_for_stream<R: OpenXrRuntime>(
        &mut self,
        runtime: &mut R,
        session: XrSession,
        stream_fps: f32,
        passthrough_active: bool,
    ) -> Result<Option<f32>, OpenXrError> {
        if self.supported.is_empty() {
            return Ok(None);
        }
        let target = if passthrough_active && stream_fps <= RATE_FLOOR_HZ + RATE_TOLERANCE_HZ {
            rate_offered(RATE_FLOOR_HZ, &self.supported)
                .or_else(|| rate_for_stream(stream_fps, &self.supported, true))
        } else {
            rate_for_stream(stream_fps, &self.supported, true)
        };
        let Some(hz) = target else {
            return Ok(None);
        };
        if self
            .current_hz
            .is_some_and(|cur| (cur - hz).abs() <= RATE_TOLERANCE_HZ)
        {
            return Ok(Some(hz));
        }
        runtime.request_display_refresh_rate(session, hz)?;
        self.current_hz = Some(hz);
        Ok(Some(hz))
    }

    /// Restores the headset's original refresh rate before tearing down the session.
    pub fn restore<R: OpenXrRuntime>(&mut self, runtime: &mut R, session: XrSession) {
        if let Some(orig) = self.original_hz
            && self
                .current_hz
                .is_some_and(|cur| (cur - orig).abs() > RATE_TOLERANCE_HZ)
        {
            let _ = runtime.request_display_refresh_rate(session, orig);
            self.current_hz = Some(orig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEST3_RATES: [f32; 4] = [72.0, 80.0, 90.0, 120.0];

    #[test]
    fn picks_exact_then_whole_multiple_then_above_then_highest() {
        assert_eq!(rate_for_stream(90.0, &QUEST3_RATES, true), Some(90.0));
        assert_eq!(rate_for_stream(60.0, &QUEST3_RATES, true), Some(120.0));
        assert_eq!(rate_for_stream(60.0, &QUEST3_RATES, false), Some(72.0));
        assert_eq!(rate_for_stream(75.0, &QUEST3_RATES, true), Some(80.0));
        assert_eq!(rate_for_stream(144.0, &QUEST3_RATES, true), Some(120.0));
        assert_eq!(rate_for_stream(119.88, &QUEST3_RATES, true), Some(120.0));
    }

    #[test]
    fn steps_down_respecting_floor() {
        assert_eq!(rate_step_down(120.0, &QUEST3_RATES, 72.0), Some(90.0));
        assert_eq!(rate_step_down(90.0, &QUEST3_RATES, 72.0), Some(80.0));
        assert_eq!(rate_step_down(72.0, &QUEST3_RATES, 72.0), None);
    }
}
