//! What the Compact overlay shows (nightjar#532): several values from one list.

use nightjar_policy::overlay::{
    COMPACT_METRICS, METRIC_BITRATE, METRIC_DECODE, METRIC_FPS, METRIC_RTT_LOSS,
};

use super::*;

fn streaming(changed: Settings) -> Frames {
    let mut f = settings_with(changed);
    in_section(&mut f, "Streaming");
    open_folds(&mut f);
    f
}

fn compact() -> Settings {
    Settings {
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Compact,
        ..Settings::default()
    }
}

#[test]
fn several_values_are_chosen_from_one_open_list_and_the_last_one_stays() {
    let mut f = streaming(compact());
    assert_eq!(f.l.settings.compact_overlay_metrics, COMPACT_METRICS);
    let todays = "fps, RTT & frame loss";
    assert!(shows(&f, todays), "{:?}", f.drawn);
    click_text(&mut f, todays);
    f.settle();
    click_last(&mut f, "Bitrate");
    f.settle();
    assert_eq!(
        f.l.settings.compact_overlay_metrics,
        METRIC_FPS | METRIC_BITRATE | METRIC_RTT_LOSS
    );
    // Still open: the next one needs no second press on the list.
    click_last(&mut f, "RTT & frame loss");
    f.settle();
    click_last(&mut f, "Bitrate");
    f.settle();
    assert_eq!(f.l.settings.compact_overlay_metrics, METRIC_FPS);
    click_last(&mut f, "fps");
    f.settle();
    assert_eq!(
        f.l.settings.compact_overlay_metrics, METRIC_FPS,
        "an overlay without a value would be empty"
    );
}

/// A controller, a remote and the keyboard choose several in one go too: A or Enter picks and the list
/// stays with the focus in it, B or Escape closes it.
#[test]
fn keys_choose_several_values_before_the_list_closes() {
    let mut f = streaming(compact());
    click_text(&mut f, "fps, RTT & frame loss");
    f.settle();
    f.press(Key::Escape);
    assert!(!shows(&f, "Decode time (ms)"), "closed: {:?}", f.drawn);
    // The focus is on the list's button now.
    f.press(Key::Enter);
    assert!(shows(&f, "Decode time (ms)"), "open: {:?}", f.drawn);
    f.press(Key::ArrowDown);
    f.press(Key::Enter);
    let with_decode = COMPACT_METRICS | METRIC_DECODE;
    assert_eq!(f.l.settings.compact_overlay_metrics, with_decode);
    assert!(shows(&f, "Decode time (ms)"), "still open: {:?}", f.drawn);
    f.press(Key::ArrowDown);
    f.press(Key::Space);
    assert_eq!(
        f.l.settings.compact_overlay_metrics,
        with_decode | METRIC_BITRATE,
        "the focus went on from where it was"
    );
    f.press(Key::Escape);
    assert!(!shows(&f, "Decode time (ms)"), "closed: {:?}", f.drawn);
    assert_eq!(f.l.screen, Screen::Settings, "Escape closed the list alone");
}

#[test]
fn an_lg_tv_whose_overlay_has_no_compact_does_not_offer_its_values() {
    let mut f = streaming(compact());
    // In use for the second screen whatever the overlay is, so only the TV leaves the row out.
    f.l.settings.dual_screen = true;
    f.settle();
    assert!(shows(&f, "Visible metrics"));
    f.l.tv = true;
    f.settle();
    assert!(!shows(&f, "Visible metrics"), "{:?}", f.drawn);
}
