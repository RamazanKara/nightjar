//! HDR10+ on packed 4:4:4 pictures (nightjar#315). The host measures the picture before it packs
//! it and the metadata arrives with the packed one, as FFmpeg side data: the decoder's samples are
//! untouched by it. The shader that unpacks the picture then applies the tone map a 4:2:0
//! picture with the same peak gets (`tone_map::tonemap_factors`), and the statistics overlay says
//! what became of it.

use crate::stream::overlay::Wording;
use crate::strings::en;

/// `packed444.hlsl`'s `Picture` block as the draws pass it.
pub type Parameters = [u32; 12];

/// Where the block holds the tone map: `tonemap1` and `tonemap2`, both 0 for none.
const TONE_MAP: std::ops::Range<usize> = 10..12;

/// Whether a reconstruction made for `made` draws a picture with `next`: the tone map follows
/// every picture and is a uniform only.
pub fn same_layout(made: &Parameters, next: &Parameters) -> bool {
    made[..TONE_MAP.start] == next[..TONE_MAP.start]
}

/// Puts the tone map for a picture with this HDR10+ `peak` in nits into `parameters`, for an
/// output with `headroom` over an SDR white of `white_level` times 80 nits. No peak, or one that
/// fits the output, leaves the picture as it is.
pub fn set(parameters: &mut Parameters, peak: Option<f32>, white_level: f32, headroom: f32) {
    let (a, b) = peak
        .and_then(|peak| {
            super::super::tone_map::tonemap_factors(peak, 80.0 * white_level, headroom)
        })
        .unwrap_or((0.0, 0.0));
    parameters[TONE_MAP].copy_from_slice(&[a.to_bits(), b.to_bits()]);
}

/// Who tone maps a packed HDR picture, as the peak in nits the shader maps it by and the headroom
/// SDL's texture of the result is made with (None: SDL's own, from the static metadata).
/// `own`: a picture of this stream has had an HDR10+ `peak`. From then on the shader does all of
/// it, a picture without a peak by the `stream_peak` (`present::color::stream_peak`), and SDL
/// nothing, since no output has less headroom than 1: SDL reads a texture's headroom only as it
/// makes it, and would map the mapped picture again. Until then SDL maps by the stream's peak, as
/// without HDR10+.
pub fn plan(own: bool, peak: Option<f32>, stream_peak: Option<f32>) -> (Option<f32>, Option<f32>) {
    if own {
        (peak.or(stream_peak), Some(1.0))
    } else {
        (None, None)
    }
}

/// What a 10-bit packed stream asked of its PC, for the statistics overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hdr10Plus {
    /// Not a packed HDR stream: nothing to say.
    #[default]
    Other,
    /// "HDR10 only" is chosen.
    TurnedOff,
    /// The PC offers none: an older host, its setting off, or an encoder that measures nothing.
    NotOffered,
    /// The stream asked for it.
    Asked,
}

impl Hdr10Plus {
    /// `static_only`: the "HDR format" setting is "HDR10 only"; `asked`: the ANNOUNCE had it.
    pub fn of(packed_hdr: bool, static_only: bool, asked: bool) -> Self {
        match (packed_hdr, asked, static_only) {
            (false, ..) => Self::Other,
            (true, true, _) => Self::Asked,
            (true, false, true) => Self::TurnedOff,
            (true, false, false) => Self::NotOffered,
        }
    }

    /// The overlay's HDR line while the stream shows HDR; `peak` is the last picture's.
    pub(crate) fn line(self, say: Wording, peak: Option<f32>) -> Option<String> {
        match (self, peak) {
            (Self::Other, _) => None,
            (Self::TurnedOff, _) => Some(say.word(en("HDR10 (HDR10 only is chosen)")).to_owned()),
            (Self::NotOffered, _) => Some(
                say.word(en("HDR10, this PC sends no HDR10+ with packed 4:4:4"))
                    .to_owned(),
            ),
            (Self::Asked, Some(peak)) => {
                Some(say.fill(en("HDR10+, scene peak {} nits"), &[&format!("{peak:.0}")]))
            }
            (Self::Asked, None) => Some(say.word(en("HDR10, no HDR10+ in the stream")).to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// HDR10+ peaks the host wrote for four scenes: dim, average, bright, and one above any
    /// display here.
    const SCENES: [f32; 4] = [260.0, 620.0, 1500.0, 4000.0];

    /// The tone map this platform's own 4:2:0 code gives a picture with this HDR10+ peak, in a
    /// stream whose static peak is 1000 nits.
    fn plain(peak: f32, white_level: f32, headroom: f32) -> Option<(f32, f32)> {
        #[cfg(windows)]
        {
            use super::super::super::direct::{content_peak, tonemap_factors};
            let (peak, _) = content_peak(None, Some(peak), Some(90.0), Some(1000.0));
            tonemap_factors(peak.unwrap(), 80.0 * white_level, headroom)
        }
        #[cfg(not(windows))]
        {
            use super::super::super::tone_map::{Dynamic, picture_headroom};
            let peaks = Dynamic {
                hdr10_plus: Some(peak),
                ..Default::default()
            };
            super::super::super::planes_gpu::SdlLook {
                texture_headroom: picture_headroom(false, peaks, Some(1000.0), 80.0 * white_level)
                    .unwrap()
                    .0,
                output_headroom: headroom,
                sdr_white: 1.0,
                color_scale: 1.0,
                linear_output: true,
                pq_target: false,
                target_encoding: [0.0; 4],
            }
            .tonemap()
        }
    }

    #[test]
    fn the_same_scene_gets_the_same_curve_in_420_and_packed_444() {
        let mut mapped = 0;
        for peak in SCENES {
            // SDR white at 80, 203 and 480 nits, on outputs from SDR to 1600 nits.
            for white_level in [1.0, 2.5375, 6.0] {
                for headroom in [1.0, 2.0, 4.9, 20.0] {
                    let mut parameters = [7; 12];
                    set(&mut parameters, Some(peak), white_level, headroom);
                    let packed = [10, 11].map(|at| f32::from_bits(parameters[at]));
                    match plain(peak, white_level, headroom) {
                        Some((a, b)) => {
                            mapped += 1;
                            for (packed, plain) in packed.into_iter().zip([a, b]) {
                                assert!((packed - plain).abs() <= plain * 1e-6);
                            }
                            // The scene's peak lands on the output's: 1 is SDR white.
                            let x = peak / (80.0 * white_level);
                            let shown = x * (1.0 + packed[0] * x) / (1.0 + packed[1] * x);
                            assert!((shown - headroom).abs() < headroom * 1e-3);
                        }
                        None => assert_eq!(packed, [0.0; 2]),
                    }
                    assert_eq!(parameters[..10], [7; 10]);
                }
            }
        }
        assert!(mapped > 12, "{mapped}");
    }

    #[test]
    fn a_picture_without_hdr10_plus_stays_as_it_was() {
        let mut parameters = [3; 12];
        for peak in [None, Some(0.0), Some(f32::NAN), Some(-1.0)] {
            set(&mut parameters, peak, 1.0, 1.0);
            assert_eq!(parameters[10..], [0; 2], "{peak:?}");
        }
        set(&mut parameters, Some(4000.0), 0.0, 1.0);
        assert_eq!(parameters[10..], [0; 2], "no SDR white known");
    }

    #[test]
    fn a_picture_is_tone_mapped_once() {
        // Without HDR10+: SDL, by the static metadata.
        assert_eq!(plan(false, None, Some(1000.0)), (None, None));
        // With it: the shader, and SDL's test (texture headroom above the output's) never holds.
        assert_eq!(
            plan(true, Some(600.0), Some(1000.0)),
            (Some(600.0), Some(1.0))
        );
        // A picture that lost its metadata falls back to the static peak, still in the shader.
        assert_eq!(plan(true, None, Some(1000.0)), (Some(1000.0), Some(1.0)));
        assert_eq!(plan(true, None, None), (None, Some(1.0)));
    }

    #[test]
    fn a_new_scene_keeps_the_reconstruction() {
        let made = [1; 12];
        let mut next = made;
        set(&mut next, Some(4000.0), 1.0, 2.0);
        assert_ne!(made, next);
        assert!(same_layout(&made, &next));
        next[7] = 0;
        assert!(!same_layout(&made, &next));
    }

    #[test]
    fn the_overlay_says_what_became_of_hdr10_plus() {
        for (packed_hdr, static_only, asked, peak, line) in [
            (false, false, false, None, None),
            (
                true,
                true,
                false,
                None,
                Some("HDR10 (HDR10 only is chosen)"),
            ),
            (
                true,
                false,
                false,
                None,
                Some("HDR10, this PC sends no HDR10+ with packed 4:4:4"),
            ),
            (
                true,
                false,
                true,
                None,
                Some("HDR10, no HDR10+ in the stream"),
            ),
            (
                true,
                false,
                true,
                Some(620.4),
                Some("HDR10+, scene peak 620 nits"),
            ),
        ] {
            assert_eq!(
                Hdr10Plus::of(packed_hdr, static_only, asked)
                    .line(Wording::English, peak)
                    .as_deref(),
                line
            );
        }
    }
}
