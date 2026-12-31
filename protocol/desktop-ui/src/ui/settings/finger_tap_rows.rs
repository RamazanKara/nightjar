//! The rows for three- and four-finger taps: on an iPhone or iPad, and on a Windows or Linux
//! computer with a touch screen.

use nightjar_policy::touch_modes::FingerTapAction;

use super::*;

/// The rows a computer with a touch screen shares with an iPhone.
const KEYS: [&str; 2] = ["three_finger_tap", "four_finger_tap"];

/// Whether row `id` is one of an iPhone's that this computer has too.
pub(super) fn here(id: &str, touch_screen: bool) -> bool {
    touch_screen && KEYS.contains(&id)
}

/// What a tap can do. The on-screen controller is only on an iPhone or iPad.
fn choices(ios: bool) -> impl Iterator<Item = FingerTapAction> {
    use FingerTapAction as A;
    [
        A::ControlCenter,
        A::Keyboard,
        A::PcKeyboard,
        A::OnScreenControls,
        A::FloatingButton,
        A::RightClick,
        A::Escape,
        A::None,
    ]
    .into_iter()
    .filter(move |action| ios || *action != A::OnScreenControls)
}

/// The choice as this device acts on it.
fn shown(action: FingerTapAction, ios: bool) -> FingerTapAction {
    if choices(ios).any(|choice| choice == action) {
        action
    } else {
        FingerTapAction::None
    }
}

pub(super) fn draw(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>, kept: bool) {
    let ios = rows.ios;
    let mut row = |keys: &'static [&'static str],
                   label: &'static str,
                   description: &'static str,
                   of: fn(&mut Settings) -> &mut FingerTapAction| {
        if kept && !ios && rows.accepts(keys[0]) {
            rows.note(
                tr("Windows keeps these touches for its own gestures. To use them here, turn off Three- and four-finger touch gestures in Windows Settings under Bluetooth & devices, Touch.").to_owned(),
                *ON_SURFACE_VARIANT,
            );
        }
        setting_row(ui, s, rows, keys, label, description, |ui, s| {
            let action = of(s);
            Combo::from_id_salt(keys[0])
                .selected_text(tr(super::ios::finger_tap_name(shown(*action, ios))))
                .show_ui(ui, |ui| {
                    for choice in choices(ios) {
                        ui.selectable_value(
                            action,
                            choice,
                            tr(super::ios::finger_tap_name(choice)),
                        );
                    }
                })
                .response
        });
    };
    row(
        &["three_finger_tap"],
        en("Three-finger tap"),
        en("Action triggered by tapping the stream with three fingers."),
        |s| &mut s.three_finger_tap,
    );
    row(
        &["four_finger_tap"],
        en("Four-finger tap"),
        en("Action triggered by tapping the stream with four fingers."),
        |s| &mut s.four_finger_tap,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_touch_screen_brings_only_the_two_taps() {
        for key in KEYS {
            assert!(super::super::ios::is_ios_only(key));
            assert!(here(key, true) && !here(key, false), "{key}");
        }
        assert!(!here("touch_mode", true));
        assert!(!here("show_onscreen_controls", true));
    }

    #[test]
    fn a_computer_offers_no_on_screen_controller() {
        use FingerTapAction::OnScreenControls;
        assert!(choices(true).any(|c| c == OnScreenControls));
        assert!(choices(false).all(|c| c != OnScreenControls));
        assert_eq!(shown(OnScreenControls, false), FingerTapAction::None);
        assert_eq!(shown(OnScreenControls, true), OnScreenControls);
    }
}
