//! The `usb` part of the capabilities and `/usb/setup` in `docs/native-api.md`.
use super::{fixture, round_trip};
use rubylight_native_api::capabilities::Capabilities;
use rubylight_native_api::usb::{SETUP_PATH, USB_VERSION, UsbHost, UsbHostState, UsbSetup};
use serde_json::{Value as Json, json};

#[test]
fn usb_setup_round_trips() {
    assert_eq!((SETUP_PATH, USB_VERSION), ("/usb/setup", 2));
    let setup: UsbSetup = round_trip("usb_setup");
    assert_eq!(setup.state, UsbHostState::NeedsSetup);
    assert!(setup.error.is_some());
    let bare: UsbSetup = serde_json::from_value(json!({"state": "ready", "later": 1})).unwrap();
    assert_eq!((bare.state, bare.error), (UsbHostState::Ready, None));
}

#[test]
fn every_state_keeps_its_name_and_a_newer_one_is_unknown() {
    for (name, state) in [
        ("ready", UsbHostState::Ready),
        ("needs_setup", UsbHostState::NeedsSetup),
        ("setting_up", UsbHostState::SettingUp),
        ("needs_restart", UsbHostState::NeedsRestart),
        ("needs_administrator", UsbHostState::NeedsAdministrator),
        ("off", UsbHostState::Off),
        ("not_allowed", UsbHostState::NotAllowed),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(name));
        let read: UsbHostState = serde_json::from_value(json!(name)).unwrap();
        assert_eq!(read, state);
    }
    let newer: UsbHostState = serde_json::from_value(json!("next_year")).unwrap();
    assert_eq!(newer, UsbHostState::Unknown);
}

#[test]
fn a_host_that_takes_no_usb_devices_or_an_older_one_leaves_usb_out() {
    let mut value: Json = serde_json::from_str(&fixture("capabilities")).unwrap();
    let mut capabilities: Capabilities = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(capabilities.usb, None);
    assert!(
        serde_json::to_value(&capabilities)
            .unwrap()
            .get("usb")
            .is_none()
    );
    capabilities.usb = Some(UsbHost {
        version: 2,
        state: UsbHostState::NeedsSetup,
    });
    value["usb"] = json!({"version": 2, "state": "needs_setup"});
    assert_eq!(serde_json::to_value(&capabilities).unwrap(), value);
}
