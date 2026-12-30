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
                if spare < 25. {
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
    // Held like a book, or folded too close to an edge: as on a flat screen.
    for other in [
        Rect {
            x: 68.,
            y: 0.,
            w: 0.,
            h: 151.,
        },
        Rect { y: 130., ..fold },
    ] {
        assert_eq!(place((136., 151.), Some(other)), place((136., 151.), None));
    }
    assert!(place((0., 0.), None).is_none());
    assert!(place((40., 200.), None).is_none());
}

#[test]
fn automatic_requests_the_safe_space_above_the_pad_while_fixed_keeps_its_shape() {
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
    let window = (136., 151.);
    let size = |hinge| controls_below_size(window, safe, hinge, None, 1., 15.);
    assert_eq!(size(None), Some((1994, 1680)));
    assert_eq!(size(Some(fold)), Some((1994, 1004)));
    let (picture, pad) = controls_below(window, safe, None, window, 1.).unwrap();
    assert_eq!((picture.h, pad.h), (112., 32.));
    assert!((picture.w / picture.h - 136. / 151.).abs() < 0.0001);
    assert!(controls_below_size((150., 60.), safe, None, None, 1., 15.).is_none());
}

#[test]
fn a_phone_about_to_turn_asks_for_the_shape_it_will_have() {
    let upright = Insets {
        top: 5.,
        bottom: 2.,
        ..Insets::default()
    };
    let size = |window, safe, sideways| controls_below_size(window, safe, None, sideways, 1., 16.);
    // 70 - 2 - 32 = 36 mm for the picture, and 21:9 instead of the whole 145 mm beside it.
    let lying = Some((1364, 576));
    assert_eq!(size((70., 155.), upright, Some(true)), lying);
    let sideways = Insets {
        left: 5.,
        bottom: 2.,
        ..Insets::default()
    };
    assert_eq!(size((155., 70.), sideways, Some(true)), lying);
    assert_eq!(size((155., 70.), sideways, None), lying);
    // 155 - 5 - 2 - 65 = 83 mm.
    let standing = Some((1120, 1328));
    assert_eq!(size((70., 155.), upright, None), standing);
    assert_eq!(size((155., 70.), sideways, Some(false)), standing);
}
