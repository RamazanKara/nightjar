//! Window sizes in millimetres, independent of pixel density and interface scale.
use super::*;

#[test]
fn flat_windows_keep_the_picture_or_overlay_when_space_runs_out() {
    // Fold inner, cover, 16:10 and 3:2 tablets, phone and a free-form window.
    for (w, h) in [
        (136., 151.),
        (65., 149.),
        (240., 150.),
        (240., 160.),
        (70., 152.),
        (95., 140.),
    ] {
        for window in [(w, h), (h, w)] {
            for aspect in [16. / 9., 16. / 10., 4. / 3., 21. / 9., 32. / 9.] {
                let safe = Insets {
                    bottom: 4.,
                    ..Insets::default()
                };
                let pair = controls_below(window, safe, None, (aspect, 1.), 1.);
                let full = window.0 / aspect;
                let spare = window.1 - safe.bottom - if window.0 >= 114. { 32. } else { 65. };
                if spare < full * 0.85 {
                    assert_eq!(pair, None, "{window:?} {aspect}");
                    continue;
                }
                let (picture, pad) = pair.unwrap();
                assert_eq!(picture.y, 0.);
                assert!((picture.w - full.min(spare) * aspect).abs() < 0.01);
                assert!(picture.y + picture.h <= pad.y);
                assert!(pad.y + pad.h <= window.1 - safe.bottom + 0.01);
                if window.1 >= 136. && window.0 <= 151. && window.0 >= 136. && aspect >= 16. / 9. {
                    assert_eq!(picture.w, window.0);
                }
            }
        }
    }
}

#[test]
fn half_open_and_unusable_windows() {
    let safe = Insets {
        top: 3.,
        bottom: 4.,
        left: 2.,
        right: 1.,
    };
    let fold = Rect {
        x: 0.,
        y: 70.,
        w: 136.,
        h: 2.,
    };
    let place = |window, fold| controls_below(window, safe, fold, (16., 9.), 1.);
    let (picture, pad) = place((136., 151.), Some(fold)).unwrap();
    assert!(picture.y + picture.h <= fold.y);
    assert_eq!(
        pad,
        Rect {
            x: 2.,
            y: 72.,
            w: 133.,
            h: 75.
        }
    );
    assert!(
        place(
            (136., 151.),
            Some(Rect {
                w: 0.,
                h: 151.,
                ..fold
            })
        )
        .is_none()
    );
    assert!(place((0., 0.), None).is_none());
    assert!(place((40., 200.), None).is_none());
}
