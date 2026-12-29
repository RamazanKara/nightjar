//! What this stream knows for the "Picture check" of its diagnostics report
//! ([`nightjar_policy::picture_diagnostics`]), read only when the report is made.

use super::*;
use nightjar_policy::picture_diagnostics::{Facts as Check, Size, section};
use nightjar_policy::video_codec::picture::Picture;

fn size((width, height): (i32, i32)) -> Option<Size> {
    (width > 0 && height > 0).then_some((width as u32, height as u32))
}

/// A picture's place in output pixels, to the nearest pixel.
fn placed(rect: &SDL_FRect) -> Option<Size> {
    size((rect.w.round() as i32, rect.h.round() as i32))
}

/// Frames a second of a rate in millihertz; `None` for one that is not known.
fn fps(millihz: u32) -> Option<f32> {
    (millihz > 0 && millihz != UNKNOWN).then_some(millihz as f32 / 1000.0)
}

impl Streaming {
    pub(super) fn picture_check(&self) -> String {
        // Before a picture, the sizes here are still the requested ones.
        if self.last_arrival.is_none() || self.facts.role == AppRole::InputOnly {
            return String::new();
        }
        // A display plane takes the picture past the renderer, whose last place is then old.
        let drawn = (!self.kms_engaged())
            .then_some(self.mobile.last_video_rect)
            .flatten()
            .and_then(|(rect, _)| placed(&rect));
        // Unlike `facts.fps` it keeps a fraction, and unlike `requested_mode` no edit the menu has not sent.
        let requested_mhz = self.shared.fps_millihz.load(Ordering::Relaxed);
        section(&Check {
            picture: Picture {
                format: self.facts.format,
                packed: self.plan.packed_modes != 0,
                offered_444: self.plan.settings.prefer_yuv444,
                without_444: self.plan.without_444.as_deref(),
                hdr: None,
            },
            requested: size(self.stream_sizes.asked),
            // Kept from each picture, or from its setup where that is packed or PyroWave.
            received: size((self.facts.width, self.facts.height)),
            drawn,
            requested_fps: fps(requested_mhz),
            source_fps: self
                .pipeline_rates
                .and_then(|report| fps(report.source_mhz)),
            received_fps: self.last_measures.received_fps,
            session_kbps: u32::try_from(self.facts.bitrate_kbps)
                .ok()
                .filter(|&kbps| kbps > 0),
            encoder_kbps: self.link_notice.map(|notice| notice.current_kbps),
            received_mbps: self.last_measures.video_mbps,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fitted_with_fractions_is_measured_in_whole_pixels() {
        let rect = |w, h| SDL_FRect {
            x: 0.5,
            y: 0.0,
            w,
            h,
        };
        assert_eq!(placed(&rect(2559.9998, 1440.0)), Some((2560, 1440)));
        assert_eq!(placed(&rect(0.0, 1440.0)), None);
    }

    #[test]
    fn a_fractional_rate_is_not_rounded_and_an_unknown_one_is_left_out() {
        assert_eq!(fps(59_940), Some(59.94));
        assert_eq!(fps(0), None);
        assert_eq!(fps(UNKNOWN), None);
    }
}
