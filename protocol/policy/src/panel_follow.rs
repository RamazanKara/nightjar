//! Screen transitions, fold geometry and HDR headroom for foldable devices. The iPhone Duo
//! keeps a native stream at the inner resolution and fits it to the active panel locally.

/// The window's pixel size before and after a resize. True when the screen it stands on changed
/// shape (a fold or an unfold), false for no change, an unknown size or the same screen turned
/// while the stream does not follow turns.
pub fn is_new_panel(before: (u32, u32), after: (u32, u32), follows_rotation: bool) -> bool {
    if before == after || before.0 == 0 || before.1 == 0 || after.0 == 0 || after.1 == 0 {
        return false;
    }
    follows_rotation || edges(before) != edges(after)
}

/// Insets in window points: top, bottom, left, right.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// A rectangle in window points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The insets that keep the picture and the on-screen controls in one pane beside a
/// half-open fold (iPhone Duo's active division region, Android's half-opened
/// `FoldingFeature`): the larger side of the fold within the safe area, as Android's
/// `AdaptiveLayout.usablePane` picks it; the leading side on a tie. A fold that misses the safe
/// area leaves `safe` as it is. A flat phone reports no active fold, so a fully open screen
/// stays one picture.
pub fn pane_beside_fold(window: (f32, f32), safe: Insets, fold: Rect) -> Insets {
    let (left, top) = (safe.left, safe.top);
    let (right, bottom) = (window.0 - safe.right, window.1 - safe.bottom);
    let mut pane = safe;
    // A fold no wider than it is tall runs top to bottom, a zero-width one included.
    if fold.w <= fold.h {
        if fold.x > right || fold.x + fold.w < left || fold.y >= bottom || fold.y + fold.h <= top {
            return safe;
        }
        let left_edge = fold.x.clamp(left, right);
        let right_edge = (fold.x + fold.w).clamp(left, right);
        if right - right_edge > left_edge - left {
            pane.left = right_edge;
        } else {
            pane.right = window.0 - left_edge;
        }
    } else {
        if fold.y > bottom || fold.y + fold.h < top || fold.x >= right || fold.x + fold.w <= left {
            return safe;
        }
        let top_edge = fold.y.clamp(top, bottom);
        let bottom_edge = (fold.y + fold.h).clamp(top, bottom);
        if bottom - bottom_edge > top_edge - top {
            pane.top = bottom_edge;
        } else {
            pane.bottom = window.1 - top_edge;
        }
    }
    pane
}

/// The insets of the pane below a fold that lies across the window: where the controls go while the
/// phone stands half open with the picture above. `None` when the fold does not lie across it.
pub fn pane_below_fold(window: (f32, f32), safe: Insets, fold: Rect) -> Option<Insets> {
    let top = fold.y + fold.h;
    (fold.w > fold.h
        && fold.h >= 0.0
        && fold.y > safe.top
        && top < window.1 - safe.bottom
        && fold.x < window.0 - safe.right
        && fold.x + fold.w > safe.left)
        .then_some(Insets { top, ..safe })
}

/// The insets of the pane above a fold that lies across the window, the picture's while
/// [`pane_below_fold`] is the controls': whichever of the two is larger, they never share one.
pub fn pane_above_fold(window: (f32, f32), safe: Insets, fold: Rect) -> Option<Insets> {
    pane_below_fold(window, safe, fold).map(|_| Insets {
        bottom: window.1 - fold.y,
        ..safe
    })
}

/// Where a picture of `picture` size goes above a fold that lies across the window (iPhone Duo half
/// open): the whole picture, as large as it can be between the top of `pane` and the far edge of the
/// fold, `fold_bottom`. The fold's own strip takes the few rows by which a picture a little taller
/// than the pane would otherwise leave bars beside it; a picture that fits the pane is centred in
/// it. `None` when there is no such pane. All in one unit, pixels or points.
pub fn picture_above_fold(
    picture: (f32, f32),
    window: (f32, f32),
    pane: Insets,
    fold_bottom: f32,
) -> Option<Rect> {
    let (w, h) = (
        window.0 - pane.left - pane.right,
        window.1 - pane.top - pane.bottom,
    );
    let room = fold_bottom - pane.top;
    if !(picture.0 > 0.0 && picture.1 > 0.0 && w > 0.0 && h > 0.0 && room >= h) {
        return None;
    }
    let scale = (w / picture.0).min(room / picture.1);
    let (pw, ph) = ((picture.0 * scale).round(), (picture.1 * scale).round());
    Some(Rect {
        x: pane.left + ((w - pw) / 2.0).trunc(),
        y: pane.top + ((h - ph) / 2.0).trunc().max(0.0),
        w: pw,
        h: ph,
    })
}

/// Fit a whole picture and a two-handed pad inside the safe window. Widths under
/// 114 mm need two rows of thumb controls. Leave at least 25 mm for the picture.
/// A hinge lying across the window fixes the two panes when both are large enough.
/// All lengths use the same units (pixels on Android, points on iOS).
pub fn controls_below(
    window: (f32, f32),
    safe: Insets,
    fold: Option<Rect>,
    picture: (f32, f32),
    per_mm: f32,
) -> Option<(Rect, Rect)> {
    let width = window.0 - safe.left - safe.right;
    let height = window.1 - safe.top - safe.bottom;
    if !(per_mm > 0. && width >= 55. * per_mm && picture.0 > 0. && picture.1 > 0.) {
        return None;
    }
    let minimum = if width >= 114. * per_mm { 32. } else { 65. } * per_mm;
    let full = width * picture.1 / picture.0;
    let panes = fold.and_then(|hinge| {
        let below = pane_below_fold(window, safe, hinge)?.top;
        let room = hinge.y - safe.top;
        (room >= 25. * per_mm && window.1 - safe.bottom - below >= minimum).then_some((room, below))
    });
    let (h, pad_top) = if let Some((room, below)) = panes {
        (full.min(room), below)
    } else {
        let room = height - minimum;
        if room < 25. * per_mm {
            return None;
        }
        (full.min(room), safe.top + full.min(room))
    };
    let w = width * (h / full);
    Some((
        Rect {
            x: safe.left + (width - w) / 2.,
            y: safe.top,
            w,
            h,
        },
        Rect {
            x: safe.left,
            y: pad_top,
            w: width,
            h: window.1 - safe.bottom - pad_top,
        },
    ))
}

/// The size a stream with an automatic resolution starts at: the space above the smallest pad, no
/// wider than 21:9, in even pixels. `sideways` is the way the window is about to turn for the
/// stream, `None` when it stays as it is. Only for the start; a later turn or fold scales the picture.
pub fn controls_below_size(
    mut window: (f32, f32),
    mut safe: Insets,
    mut fold: Option<Rect>,
    sideways: Option<bool>,
    per_mm: f32,
    pixels_per_unit: f32,
) -> Option<(u32, u32)> {
    if sideways.is_some_and(|sideways| sideways != (window.0 > window.1)) {
        window = (window.1, window.0);
        // The camera moves from the top to a side, or back. The gesture bar stays at the bottom.
        let camera = safe.top.max(safe.left).max(safe.right);
        let side = if window.0 > window.1 { camera } else { 0. };
        safe = Insets {
            top: camera - side,
            left: side,
            right: side,
            ..safe
        };
        fold = None;
    }
    let source = (
        window.0 - safe.left - safe.right,
        window.1 - safe.top - safe.bottom,
    );
    let (picture, pad) = controls_below(window, safe, fold, source, per_mm)?;
    let pixels = |length: f32| (length * pixels_per_unit) as u32 & !1;
    // A phone lying on its side leaves a strip above the pad that no game draws for.
    let width = pad.w.min(picture.h * 64. / 27.);
    let (width, height) = (pixels(width), pixels(picture.h));
    (width >= 320 && height >= 240).then_some((width, height))
}

/// Whether the stream's window will stand sideways (landscape): `Some(true)` for landscape,
/// `Some(false)` for portrait, `None` when it stays as it is held now. Matches
/// `nj_ios_request_orientation` on iOS: `Auto` turns a phone sideways unless a foldable stands half
/// open with the hinge across it (`fold_across`), and leaves an iPad as it is.
pub fn stream_sideways(
    orientation: crate::touch_modes::StreamOrientation,
    is_pad: bool,
    fold_across: bool,
) -> Option<bool> {
    use crate::touch_modes::StreamOrientation as Turn;
    match orientation {
        Turn::Portrait => Some(false),
        Turn::Rotate => None,
        // A Duo standing half open turns upright; an iPad keeps its orientation on Auto.
        Turn::Auto if is_pad || fold_across => None,
        Turn::Auto | Turn::Landscape | Turn::ReverseLandscape | Turn::LandscapeFlip => Some(true),
    }
}

/// `size` oriented the way the stream will stand: on an iPhone, or on an iPad whose window fills
/// the screen, swaps width and height when [`stream_sideways`] says the window will turn. Square,
/// zero and partial-screen iPad sizes stay as they are.
pub fn oriented_stream_size(
    size: (u32, u32),
    orientation: crate::touch_modes::StreamOrientation,
    is_pad: bool,
    fills_screen: bool,
    fold_across: bool,
) -> (u32, u32) {
    let (w, h) = size;
    if w == 0 || h == 0 || w == h || (is_pad && !fills_screen) {
        return size;
    }
    match stream_sideways(orientation, is_pad, fold_across) {
        Some(true) => (w.max(h), w.min(h)),
        Some(false) => (w.min(h), w.max(h)),
        None => size,
    }
}

/// Long edge, short edge.
fn edges((width, height): (u32, u32)) -> (u32, u32) {
    (width.max(height), width.min(height))
}

/// The HDR headroom the renderer should draw for next, or `None` to keep `drawn`: the screen's own
/// `current` headroom once the two are more than 3 % apart, so a brightness ramp takes a few steps
/// and noise none. iOS reports 1 while a screen shows no HDR, which says nothing about a picture
/// about to be shown, so that keeps the last one.
pub fn headroom_to_draw(drawn: f32, current: f32) -> Option<f32> {
    (current.is_finite() && current > 1.0 && (current / drawn.max(1.0) - 1.0).abs() > 0.03)
        .then_some(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    // iPhone Duo's screens in Xcode 27's simulator, portrait: outer and inner.
    const OUTER: (u32, u32) = (1398, 2034);
    const INNER: (u32, u32) = (2007, 2853);

    #[test]
    fn the_controls_take_the_pane_below_a_fold_across_the_window() {
        let safe = Insets {
            bottom: 34.0,
            ..Insets::default()
        };
        let across = Rect {
            x: 0.0,
            y: 455.5,
            w: 669.0,
            h: 40.0,
        };
        assert_eq!(
            pane_below_fold((669.0, 951.0), safe, across),
            Some(Insets { top: 495.5, ..safe })
        );
        let upright = Rect {
            x: 455.5,
            y: 0.0,
            w: 40.0,
            h: 669.0,
        };
        assert_eq!(
            pane_below_fold((951.0, 669.0), safe, upright),
            None,
            "a landscape stream keeps the screen"
        );
        let outside = Rect { x: 700.0, ..across };
        assert_eq!(pane_below_fold((669.0, 951.0), safe, outside), None);
        assert_eq!(pane_above_fold((669.0, 951.0), safe, outside), None);
    }

    #[test]
    fn the_picture_stays_above_the_fold_also_where_the_side_below_is_larger() {
        let window = (669.0, 951.0);
        let across = Rect {
            x: 0.0,
            y: 455.5,
            w: 669.0,
            h: 40.0,
        };
        // A camera or status bar at the top leaves less room there than below.
        let safe = Insets {
            top: 62.0,
            bottom: 34.0,
            ..Insets::default()
        };
        assert_eq!(
            pane_beside_fold(window, safe, across).top,
            495.5,
            "the larger side is below"
        );
        let above = pane_above_fold(window, safe, across).unwrap();
        let below = pane_below_fold(window, safe, across).unwrap();
        assert_eq!(
            above,
            Insets {
                top: 62.0,
                bottom: 495.5,
                ..Insets::default()
            }
        );
        assert!(window.1 - above.bottom <= below.top);
        let upright = Rect {
            x: 455.5,
            y: 0.0,
            w: 40.0,
            h: 669.0,
        };
        assert_eq!(pane_above_fold((951.0, 669.0), safe, upright), None);
    }

    #[test]
    fn opening_and_closing_the_phone_is_a_new_panel() {
        assert!(is_new_panel(OUTER, INNER, false));
        assert!(is_new_panel(INNER, OUTER, false));
        assert!(
            is_new_panel((2034, 1398), INNER, false),
            "closed in landscape, opened in portrait"
        );
    }

    #[test]
    fn turning_the_same_screen_is_not_unless_the_stream_follows_turns() {
        assert!(!is_new_panel(INNER, (2853, 2007), false));
        assert!(is_new_panel(INNER, (2853, 2007), true));
    }

    const WINDOW: (f32, f32) = (669.0, 951.0);

    #[test]
    fn a_fold_across_the_middle_keeps_the_larger_side() {
        let safe = Insets {
            top: 20.0,
            ..Insets::default()
        };
        // A fold across a portrait window, a little below the middle: the top side is larger.
        let fold = Rect {
            x: 0.0,
            y: 480.0,
            w: 669.0,
            h: 12.0,
        };
        assert_eq!(
            pane_beside_fold(WINDOW, safe, fold),
            Insets {
                top: 20.0,
                bottom: 951.0 - 480.0,
                ..Insets::default()
            }
        );
        // Above the middle: the bottom side.
        let fold = Rect {
            x: 0.0,
            y: 400.0,
            w: 669.0,
            h: 12.0,
        };
        assert_eq!(
            pane_beside_fold(WINDOW, safe, fold),
            Insets {
                top: 412.0,
                ..Insets::default()
            }
        );
    }

    #[test]
    fn a_fold_down_the_middle_keeps_the_larger_side_and_the_leading_one_on_a_tie() {
        let window = (951.0, 669.0);
        let fold = Rect {
            x: 475.5,
            y: 0.0,
            w: 0.0,
            h: 669.0,
        };
        assert_eq!(
            pane_beside_fold(window, Insets::default(), fold),
            Insets {
                right: 475.5,
                ..Insets::default()
            }
        );
        let fold = Rect {
            x: 400.0,
            y: 0.0,
            w: 10.0,
            h: 669.0,
        };
        assert_eq!(
            pane_beside_fold(window, Insets::default(), fold),
            Insets {
                left: 410.0,
                ..Insets::default()
            }
        );
    }

    #[test]
    fn a_fold_outside_the_safe_area_changes_nothing() {
        let safe = Insets {
            left: 50.0,
            ..Insets::default()
        };
        let fold = Rect {
            x: 10.0,
            y: 0.0,
            w: 10.0,
            h: 669.0,
        };
        assert_eq!(pane_beside_fold((951.0, 669.0), safe, fold), safe);
    }

    #[test]
    fn no_change_or_an_unknown_size_is_not() {
        assert!(!is_new_panel(INNER, INNER, false));
        assert!(!is_new_panel(INNER, INNER, true));
        assert!(!is_new_panel((0, 0), INNER, false));
        assert!(!is_new_panel(INNER, (0, 2853), false));
    }

    #[test]
    fn a_landscape_picture_fills_the_pane_above_the_fold_uncropped() {
        let window = (2007.0, 2853.0);
        let pane = Insets {
            bottom: 2853.0 - 1367.0,
            ..Default::default()
        };
        let place = |picture| picture_above_fold(picture, window, pane, 1487.0).unwrap();
        // Started on the open screen, on the outer one, and above the fold: edge to edge.
        for picture in [(2854.0, 2008.0), (2034.0, 1398.0), (2008.0, 1368.0)] {
            let r = place(picture);
            assert_eq!((r.x, r.y, r.w), (0.0, 0.0, 2007.0), "{picture:?}");
            assert!((1366.0..=1487.0).contains(&r.h), "{picture:?}: {}", r.h);
        }
        // 16:9 takes the full width, centred in the pane.
        let wide = place((1920.0, 1080.0));
        assert_eq!(
            (wide.x, wide.y, wide.w, wide.h),
            (0.0, 119.0, 2007.0, 1129.0)
        );
        // No pane above the fold.
        assert_eq!(
            picture_above_fold((1920.0, 1080.0), window, pane, 900.0),
            None
        );
    }

    #[test]
    fn the_renderer_draws_for_the_headroom_the_screen_has_now() {
        assert_eq!(
            headroom_to_draw(1.2, 7.84),
            Some(7.84),
            "the value from the app's start is too small"
        );
        assert_eq!(
            headroom_to_draw(7.84, 2.0),
            Some(2.0),
            "a brighter screen leaves less room"
        );
        assert_eq!(headroom_to_draw(7.84, 8.0), None, "noise");
        assert_eq!(headroom_to_draw(4.0, 1.0), None, "no HDR on the screen yet");
        assert_eq!(headroom_to_draw(4.0, f32::NAN), None);
    }

    #[test]
    fn oriented_stream_size_follows_the_way_the_stream_will_stand() {
        use crate::touch_modes::StreamOrientation as Turn;
        let upright_phone = (1206, 2622);
        let lying_phone = (2622, 1206);
        let upright_pad = (1668, 2420);
        let lying_pad = (2420, 1668);

        // Phone held upright: Auto and landscape choices request landscape; Portrait and Rotate stay upright.
        for (orientation, expected_sideways, expected_size) in [
            (Turn::Auto, Some(true), lying_phone),
            (Turn::Landscape, Some(true), lying_phone),
            (Turn::ReverseLandscape, Some(true), lying_phone),
            (Turn::LandscapeFlip, Some(true), lying_phone),
            (Turn::Portrait, Some(false), upright_phone),
            (Turn::Rotate, None, upright_phone),
        ] {
            assert_eq!(
                stream_sideways(orientation, false, false),
                expected_sideways,
                "phone {orientation:?}"
            );
            assert_eq!(
                oriented_stream_size(upright_phone, orientation, false, true, false),
                expected_size,
                "phone upright {orientation:?}"
            );
            assert_eq!(
                oriented_stream_size(upright_phone, orientation, false, false, false),
                expected_size,
                "phone upright (fills_screen=false) {orientation:?}"
            );
        }

        // Phone already lying: landscape choices keep landscape; Portrait flips to portrait; Rotate stays lying.
        for (orientation, expected_size) in [
            (Turn::Auto, lying_phone),
            (Turn::Landscape, lying_phone),
            (Turn::ReverseLandscape, lying_phone),
            (Turn::LandscapeFlip, lying_phone),
            (Turn::Portrait, upright_phone),
            (Turn::Rotate, lying_phone),
        ] {
            assert_eq!(
                oriented_stream_size(lying_phone, orientation, false, true, false),
                expected_size,
                "phone lying {orientation:?}"
            );
        }

        // Half-open foldable with hinge across: Auto stays as held.
        assert_eq!(stream_sideways(Turn::Auto, false, true), None);
        assert_eq!(
            oriented_stream_size(upright_phone, Turn::Auto, false, true, true),
            upright_phone
        );

        // iPad filling its screen: Auto and Rotate stay as held; fixed choices match request_orientation.
        for (orientation, expected_sideways, expected_upright, expected_lying) in [
            (Turn::Auto, None, upright_pad, lying_pad),
            (Turn::Rotate, None, upright_pad, lying_pad),
            (Turn::Landscape, Some(true), lying_pad, lying_pad),
            (Turn::ReverseLandscape, Some(true), lying_pad, lying_pad),
            (Turn::LandscapeFlip, Some(true), lying_pad, lying_pad),
            (Turn::Portrait, Some(false), upright_pad, upright_pad),
        ] {
            assert_eq!(
                stream_sideways(orientation, true, false),
                expected_sideways,
                "pad {orientation:?}"
            );
            assert_eq!(
                oriented_stream_size(upright_pad, orientation, true, true, false),
                expected_upright,
                "pad full upright {orientation:?}"
            );
            assert_eq!(
                oriented_stream_size(lying_pad, orientation, true, true, false),
                expected_lying,
                "pad full lying {orientation:?}"
            );
        }

        // iPad not filling its screen (Split View / Stage Manager): never swapped.
        for orientation in Turn::ALL {
            assert_eq!(
                oriented_stream_size(upright_pad, orientation, true, false, false),
                upright_pad,
                "pad partial upright {orientation:?}"
            );
            assert_eq!(
                oriented_stream_size(lying_pad, orientation, true, false, false),
                lying_pad,
                "pad partial lying {orientation:?}"
            );
        }

        // Square and zero sizes stay unchanged.
        for size in [(1000, 1000), (0, 0), (0, 1206), (1206, 0)] {
            for orientation in Turn::ALL {
                assert_eq!(
                    oriented_stream_size(size, orientation, false, true, false),
                    size,
                    "edge {size:?} {orientation:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod below_tests;
