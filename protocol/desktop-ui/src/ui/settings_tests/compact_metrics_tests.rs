//! What the Compact overlay shows (nightjar#532): several values from one list.

use nightjar_policy::overlay::{
    COMPACT_METRICS, METRIC_BITRATE, METRIC_DECODE, METRIC_FPS, METRIC_HOST_HW, METRIC_RTT_LOSS,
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

/// All five names in a long language: the button keeps to its width and its row's name in sight, in
/// the Control Center and in the settings, on a phone too.
#[test]
fn a_long_choice_leaves_its_name_in_sight() {
    use crate::config::Language;
    use crate::ui::control_center_cards as cards;
    const LEFT: f32 = 100.0;
    let all = METRIC_FPS | METRIC_DECODE | METRIC_BITRATE | METRIC_RTT_LOSS | METRIC_HOST_HW;
    let all_chosen = |language| Settings {
        compact_overlay_metrics: all,
        language,
        ..compact()
    };
    for language in [Language::English, Language::German, Language::Spanish] {
        // The Control Center: a phone's, and beside the picture on a wide screen.
        for width in [300.0, 360.0, 412.0, 480.0] {
            let mut f = settings_with(all_chosen(language));
            let (mut button, mut name) = (Rect::NOTHING, "");
            for _ in 0..3 {
                f.frame_with(Vec::new(), |ctx| {
                    egui::Area::new(egui::Id::unique("control-center"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(egui::pos2(LEFT, 50.0))
                        .show(ctx, |ui| {
                            ui.set_width(width);
                            name = tr("Visible metrics");
                            let mut chosen = all;
                            cards::choice(ui, name, |ui, width| {
                                button = crate::ui::overlay_metrics_list(
                                    ui,
                                    "m",
                                    Some(width),
                                    &mut chosen,
                                )
                                .rect;
                            });
                        });
                });
            }
            let at = format!("{language:?} {width}: {button:?}");
            assert!(
                button.left() >= LEFT && button.right() <= LEFT + width,
                "{at}"
            );
            let words = f.placed.iter().rev().find(|(t, ..)| t == name).unwrap().1;
            assert!(words.left() >= LEFT, "{at}: {words:?}");
            assert!(
                words.right() <= button.left() || words.bottom() <= button.top(),
                "{at}: {words:?}"
            );
        }
        for size in [vec2(360.0, 9000.0), vec2(1280.0, 4000.0)] {
            let mut f = settings_with(all_chosen(language));
            f.size = size;
            f.ctx.enable_accesskit();
            in_section(&mut f, "Streaming");
            open_folds(&mut f);
            let chosen = f.placed.iter().find(|(t, ..)| t.starts_with("fps, "));
            let chosen = chosen.unwrap_or_else(|| panic!("{:?}", f.drawn)).1;
            assert!(
                chosen.left() >= 0.0 && chosen.right() <= size.x,
                "{language:?} {size}: {chosen:?}"
            );
            let name = tr("Visible metrics");
            let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
            assert!(
                nodes
                    .iter()
                    .any(|(_, node)| node.role() == egui::Role::ComboBox
                        && node.label() == Some(name)),
                "a screen reader says which list it is"
            );
            let words = f.placed.iter().find(|(t, ..)| t == name);
            let words = words.unwrap_or_else(|| panic!("{:?}", f.drawn)).1;
            assert!(
                !words.intersects(chosen),
                "{language:?} {size}: {words:?} {chosen:?}"
            );
        }
    }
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
