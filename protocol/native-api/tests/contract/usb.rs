//! The `usb` part of the capabilities, `/usb/setup` and `/usb/attach` in `docs/native-api.md`.
use super::{fixture, round_trip};
use rubylight_native_api::capabilities::Capabilities;
use rubylight_native_api::usb::{
    ATTACH_PATH, ATTACH_VERSION, SETUP_PATH, USB_VERSION, UsbAttach, UsbAttachAnswer, UsbHost,
    UsbHostState, UsbSetup,
};
use serde_json::{Value as Json, json};

#[test]
fn usb_setup_round_trips() {
    assert_eq!((SETUP_PATH, USB_VERSION), ("/usb/setup", 3));
    let setup: UsbSetup = round_trip("usb_setup");
    assert_eq!(setup.state, UsbHostState::NeedsSetup);
    assert!(setup.error.is_some());
    let bare: UsbSetup = serde_json::from_value(json!({"state": "ready", "later": 1})).unwrap();
    assert_eq!((bare.state, bare.error), (UsbHostState::Ready, None));
}

/// The messages are those of the control stream, byte by byte.
#[test]
fn usb_attach_round_trips() {
    assert_eq!((ATTACH_PATH, ATTACH_VERSION), ("/usb/attach", 3));
    let asked: UsbAttach = round_trip("usb_attach");
    assert!(asked.message.unwrap().ends_with(b"1-2Wheel"));
    let answer: UsbAttachAnswer = round_trip("usb_attach_answer");
    assert_eq!(answer.messages.len(), 1);
    // No message only asks what the PC has to say; an empty answer says nothing.
    let bare: UsbAttach = serde_json::from_value(json!({"start": "a1"})).unwrap();
    assert_eq!(bare.message, None);
    let bare: UsbAttachAnswer = serde_json::from_value(json!({})).unwrap();
    assert!(bare.messages.is_empty());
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
