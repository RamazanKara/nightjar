//! Reload the actual settings file before offering help, without querying the Mac's permissions.

use super::*;
use crate::tests::Folder;
use input_monitoring::Action;
use nightjar_desktop_ui::stream_types::Display;

fn relaunch(dir: &Folder) -> Launcher {
    let store = Store::at(dir.to_path_buf()).unwrap();
    Launcher::new(
        store.settings(),
        store.profiles(),
        store.shortcuts(),
        Display {
            width: 1280,
            height: 720,
            refresh_hz: 60.,
            refresh_reported: true,
        },
    )
}

#[test]
fn input_monitoring_saved_dismissal_suppresses_dialog_after_relaunch() {
    let dir = Folder::new("hidden-help");
    {
        let store = Store::at(dir.to_path_buf()).unwrap();
        let mut settings = store.settings();
        settings.controllers = true;
        settings.input_monitoring_help_hidden = true;
        store.save_settings(&settings).unwrap();
    }

    let mut launcher = relaunch(&dir);
    assert!(launcher.settings.controllers);
    assert!(!offer_input_monitoring_help(&mut launcher, || panic!(
        "hidden help consumed the pending offer"
    )));
    assert!(matches!(launcher.dialog, Dialog::None));
}

#[test]
fn input_monitoring_missing_preference_shows_dialog_after_relaunch() {
    let dir = Folder::new("first-help");
    std::fs::write(dir.join("settings.json"), r#"{"controllers":true}"#).unwrap();
    let mut launcher = relaunch(&dir);
    assert!(offer_input_monitoring_help(&mut launcher, || Some(
        Action::Request
    )));
    assert!(matches!(
        launcher.dialog,
        Dialog::InputMonitoring {
            help: ui::InputMonitoringHelp::Request
        }
    ));
}

#[test]
fn input_monitoring_hidden_or_disabled_preserves_pending() {
    let dir = Folder::new("pending-help");
    let mut launcher = relaunch(&dir);
    for pending in [false, true] {
        for enabled in [false, true] {
            for hidden in [false, true] {
                launcher.settings.controllers = enabled;
                launcher.settings.input_monitoring_help_hidden = hidden;
                launcher.dialog = Dialog::None;
                let mut consumed = false;
                let shown = offer_input_monitoring_help(&mut launcher, || {
                    consumed = true;
                    pending.then_some(Action::Settings)
                });
                assert_eq!(consumed, enabled && !hidden);
                assert_eq!(shown, pending && enabled && !hidden);
            }
        }
    }
}

#[test]
fn input_monitoring_granted_never_opens_an_automatic_dialog() {
    let dir = Folder::new("granted-help");
    let mut launcher = relaunch(&dir);
    launcher.settings.controllers = true;
    assert!(!launcher.settings.input_monitoring_help_hidden);

    // A pending offer can outlive a permission change while the launcher is busy.
    let mut checked = false;
    let shown = offer_input_monitoring_help(&mut launcher, || {
        checked = true;
        Some(Action::Granted)
    });
    assert!(checked, "the permission check must be reached");
    assert!(!shown);
    assert!(matches!(launcher.dialog, Dialog::None));

    // An explicit request from Settings may still show the current status.
    show_input_monitoring_help(&mut launcher, Action::Granted);
    assert!(matches!(
        launcher.dialog,
        Dialog::InputMonitoring {
            help: ui::InputMonitoringHelp::Granted
        }
    ));
}

#[test]
fn input_monitoring_denied_opens_recovery_when_reminders_are_enabled() {
    let dir = Folder::new("denied-help");
    let mut launcher = relaunch(&dir);
    launcher.settings.controllers = true;
    let shown = offer_input_monitoring_help(&mut launcher, || Some(Action::Settings));
    assert!(shown);
    assert!(matches!(
        launcher.dialog,
        Dialog::InputMonitoring {
            help: ui::InputMonitoringHelp::Settings
        }
    ));
}
