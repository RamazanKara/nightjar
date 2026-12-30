//! Two thumb groups anchored to the bottom corners of the space below the picture.
//! Distances are millimetres. A narrow phone stacks the two large controls on each side.

use super::ControlId;
use crate::panel_follow::Rect;

/// Centre and size, in the caller's units. The centre is relative to the pad's top left.
pub fn button(id: ControlId, width: f32, height: f32, per_mm: f32) -> Rect {
    use ControlId::*;
    let w = width / per_mm;
    let h = height / per_mm;
    let right = matches!(id, FaceCluster | RightStick | Rt | Rb | R3 | Start);
    let (x, up, size, tall) = if w >= 114. {
        // A short strip fits two rows. Grow the outer thumb targets first, stopping
        // at a large phone's overlay size. Extra tablet height stays above the thumbs.
        let span = (w / 2.).min(78.);
        let grow = ((span - 57.) * 0.8).min((h - 32.) * 0.75).clamp(0., 12.);
        let primary = (20. + grow).max(21.1);
        let click = 8. + grow / 12.;
        // The knob travels to the rim and reaches another fifth of the stick beyond it.
        // Leave that room between the large controls, and a gap beside the stick clicks.
        let reach = primary * 0.2;
        let secondary = (18. + grow * 0.5).min(span - primary - reach - click - 4.5);
        let shoulder = 8. + grow / 4.;
        let gap = (span - primary - reach - secondary - click) / 3.;
        let space = (h.min(53.) - primary - shoulder) / 3.;
        let lower = space + primary / 2.;
        let upper = space * 2. + primary + shoulder / 2.;
        match id {
            LeftStick | FaceCluster => (gap + primary / 2., lower, primary, primary),
            Dpad | RightStick => (
                gap + primary + reach + secondary / 2.,
                lower,
                secondary,
                secondary,
            ),
            Lt | Rt => (span * 0.19, upper, span * 0.31, shoulder),
            Lb | Rb => (span * 0.53, upper, span * 0.31, shoulder),
            L3 | R3 => (span - gap - click / 2., lower, click, click),
            Select | Start => (w / 2. - click - 3., upper, click, click),
            Guide => (w / 2., upper, click, click),
        }
    } else {
        let edge = (w * 0.20).min(16.);
        let shift = (h - 65.).clamp(0., 18.) / 2.;
        let (x, up, size, tall) = match id {
            LeftStick | FaceCluster => (edge, 43., 21.1, 21.1),
            Dpad | RightStick => (edge, 22., 18., 18.),
            Lt | Rt => (7., 59., 12., 8.),
            Lb | Rb => (20., 59., 12., 8.),
            L3 | R3 => (edge, 6., 8., 8.),
            Select | Start => (w / 2., 43., 8., 8.),
            Guide => (w / 2., 32., 8., 8.),
        };
        (x, if id == Start { 21. } else { up } + shift, size, tall)
    };
    Rect {
        x: if right {
            width - x * per_mm
        } else {
            x * per_mm
        },
        y: height - up * per_mm,
        w: size * per_mm,
        h: tall * per_mm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_the_folds_spare_height_before_leaving_a_gap() {
        let thumb = |w, h| button(ControlId::LeftStick, w, h, 1.);
        assert_eq!(thumb(151., 32.).w, 21.1);
        assert!(thumb(151., 47.).w >= 31.);
        assert!(thumb(136., 70.).w >= 28.);
        assert_eq!(thumb(200., 120.).w, 32.);
        for (w, h) in [(125., 64.), (138., 42.), (136., 70.), (151., 47.)] {
            let stick = thumb(w, h);
            let dpad = button(ControlId::Dpad, w, h, 1.);
            assert!(stick.x + stick.w * 0.7 <= dpad.x - dpad.w / 2. + 0.001);
        }
    }

    #[test]
    fn thumbs_fit_without_overlaps_at_the_limits_and_on_a_tablet() {
        for (w, h) in [
            (55., 65.),
            (70., 100.),
            (114., 32.),
            (136., 70.),
            (151., 47.),
            (140., 44.),
            (200., 120.),
        ] {
            for id in ControlId::ALL {
                let a = button(id, w, h, 1.);
                assert!(
                    a.x >= a.w / 2.
                        && a.x + a.w / 2. <= w
                        && a.y >= a.h / 2.
                        && a.y + a.h / 2. <= h
                );
                for other in ControlId::ALL.into_iter().filter(|&b| b > id) {
                    let b = button(other, w, h, 1.);
                    assert!(
                        (a.x - b.x).abs() >= (a.w + b.w) / 2.
                            || (a.y - b.y).abs() >= (a.h + b.h) / 2.,
                        "{w} {id:?} {other:?}"
                    );
                }
            }
        }
    }
}
