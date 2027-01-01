//! A panel scans from the top of its natural orientation. Fold a constant turn during
//! that scan into the same homography all the presenters already draw.

use super::{Duration, MAX_SCANOUT_LEAD, Model};

/// Half a refresh, capped as on Android and desktop before scanline prediction.
pub const MAX_MIDPOINT: Duration = Duration::from_millis(8);

/// The panel's timing and rotation in counterclockwise quarter turns from its natural
/// orientation (as Android reports it). With no orientation use the centre for every line.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scanout {
    pub lead: Duration,
    pub rotation: Option<u8>,
}

impl Scanout {
    pub fn midpoint(refresh_hz: f32) -> Duration {
        if !refresh_hz.is_finite() || refresh_hz <= 0.0 {
            return Duration::ZERO;
        }
        Duration::from_micros((500_000.0 / refresh_hz) as u64).min(MAX_MIDPOINT)
    }

    /// At output coordinate q relative to the centre, the extra shift is
    /// 2 * q.y * edge (q.x for a turned display). Subtract it in the numerator of
    /// source_homography. This is exact for a flat pan, first order under a lens.
    pub(super) fn apply(
        self,
        model: &Model,
        rate: [f32; 2],
        centre: [f32; 2],
        scale: [f32; 2],
        lens: &mut [f32; 4],
        cross: &mut [f32; 2],
    ) {
        let Some(turns @ 0..=3) = self.rotation else {
            return;
        };
        let half = self
            .lead
            .min(MAX_SCANOUT_LEAD.saturating_sub(self.lead))
            .as_secs_f32();
        let span = if turns < 2 { 2.0 } else { -2.0 };
        let delta = |i: usize, extent: u16| {
            // Keep each edge within the game's limits, on the same side of zero and
            // within one percent of the picture size from the centre prediction. Stop on a reversal.
            if !rate[i].is_finite() || rate[i] * centre[i] <= 0.0 || extent == 0 {
                return 0.0;
            }
            let distance = centre[i].abs();
            let room = (model.max_offset[i] * scale[i] - distance)
                .max(0.0)
                .min(distance);
            let pixels = (rate[i] * scale[i] * half).clamp(-room, room);
            span * (pixels / f32::from(extent)).clamp(-0.01, 0.01)
        };
        let x = delta(0, model.picture_width);
        let y = delta(1, model.picture_height);
        if turns & 1 == 0 {
            cross[0] -= x;
            lens[3] -= y;
        } else {
            lens[2] -= x;
            cross[1] -= y;
        }
    }
}
