//! Combine the last decoded pair's optical flow with the camera move used for this refresh.
//! Keep the scheduler's phase separate from the draw shader's choice of motion vectors.

use rubylight_protocol::motion_cover::Step;

/// An ordinary draw, or a gap where Motion Cover already supplies the camera movement.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Plan {
    #[default]
    Ordinary,
    CameraOnly,
    Residual(f32),
}

/// First reason a covered draw must use camera motion alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rejection {
    Nonconsecutive,
    Stale,
    Target,
    Pair,
    Perspective,
}

/// Independent movement becomes stale much sooner than measured camera motion.
/// Keep one 30 Hz period at full strength and ease out over the next.
const FULL_US: u64 = 33_333;

impl Plan {
    pub(crate) fn cover(
        age_us: u64,
        gap_us: u64,
        pair: Step,
        target: Step,
    ) -> Result<Self, Rejection> {
        let age = age_us.max(gap_us);
        if age >= 2 * FULL_US {
            return Err(Rejection::Stale);
        }
        if !matches!(target, Step::Moved(_) | Step::Still) {
            return Err(Rejection::Target);
        }
        // The GPU removes the median translation of the *decoded pair*. Don't
        // mistake the change across a strong perspective turn for object motion.
        match pair {
            Step::Still => (),
            Step::Moved(by) => {
                let centre = by.apply([0.0; 2]);
                for p in [[-0.5, -0.5], [0.5, -0.5], [-0.5, 0.5], [0.5, 0.5]] {
                    let source = by.apply(p);
                    if (0..2).any(|i| (source[i] - p[i] - centre[i]).abs() > 0.002) {
                        return Err(Rejection::Perspective);
                    }
                }
            }
            Step::Unknown | Step::Cut => return Err(Rejection::Pair),
        }
        let t = (age.saturating_sub(FULL_US) as f32) / FULL_US as f32;
        // Evaluate from the near-zero end to keep a positive weight right up
        // to the cutoff. Zero is reserved for ordinary draws in the Android ABI.
        let left = 1.0 - t;
        Ok(Self::Residual(left * left * (1.0 + 2.0 * t)))
    }

    /// 0 leaves the normal draw alone, -1 disables optical flow, positive values
    /// scale independent motion. Also used in PyroWave's late-latched uniform.
    pub fn scale(self) -> f32 {
        match self {
            Self::Ordinary => 0.0,
            Self::CameraOnly => -1.0,
            Self::Residual(weight) => weight,
        }
    }

    /// The draw constant in frame_gen/draw.hlsl and draw.glsl. Ordinary phases
    /// occupy [0, 1], residual phases (2, 3]. Never feed this back into timing.
    pub fn shader_phase(self, phase: f32) -> f32 {
        match self {
            Self::Ordinary => phase,
            Self::Residual(weight) if phase > 0.0 => 2.0 + phase * weight,
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_protocol::motion_cover::Move;

    #[test]
    fn only_a_short_measured_gap_uses_residual_motion() {
        let step = Step::Moved(Move([1., 0., 0.01, 0., 1., 0., 0., 0.]));
        let plan = |age, gap| Plan::cover(age, gap, step, step).unwrap_or(Plan::CameraOnly);
        assert_eq!(Plan::default().shader_phase(0.5), 0.5);
        assert_eq!(plan(20_000, 16_667).shader_phase(0.5), 2.5);
        assert_eq!(plan(20_000, 16_667).shader_phase(0.0), 0.0);
        assert!((plan(50_000, 16_667).scale() - 0.5).abs() < 0.001);
        assert!(plan(2 * FULL_US - 1, 16_667).scale() > 0.0);
        assert_eq!(plan(2 * FULL_US, 16_667).scale(), -1.0);
        assert_eq!(plan(70_000, 16_667).shader_phase(1.0), 0.0);
        assert_eq!(
            Plan::cover(20_000, 100_000, step, step),
            Err(Rejection::Stale)
        );
        for bad in [Step::Cut, Step::Unknown] {
            assert_eq!(Plan::cover(1, 1, step, bad), Err(Rejection::Target));
            assert_eq!(Plan::cover(1, 1, bad, step), Err(Rejection::Pair));
        }
        let zoom = Step::Moved(Move([1.1, 0., 0., 0., 1.1, 0., 0., 0.]));
        assert_eq!(Plan::cover(1, 1, zoom, step), Err(Rejection::Perspective));
    }
}

#[cfg(test)]
mod history;
