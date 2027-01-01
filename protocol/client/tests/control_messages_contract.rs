//! The 3.0 and adopted control message types `MoonBridge.java` names, from
//! `app/src/test/resources/protocol/control-messages.txt`, checked against `rubylight_protocol`.
//! The JUnit `MoonBridgeControlMessagesTest` checks the same file against the Java constants, so
//! the two cannot drift apart unnoticed.

use rubylight_protocol::ids::{ADOPTED_CONTROL_IDS, CONTROL_IDS, RUBYLIGHT_3_CONTROL_IDS};
use rubylight_protocol::{
    clipboard_sync, cursor_shape, fec_report, guests_changed, keyboard_layout, party_audio,
    pipeline_rates, rate_change, screen_change, stream_dvr, text_input, usb,
};
use std::collections::BTreeMap;

const FIXTURE: &str = include_str!("../../../app/src/test/resources/protocol/control-messages.txt");

/// Field name to type, as the file lists them.
fn named() -> BTreeMap<&'static str, u16> {
    let mut named = BTreeMap::new();
    for line in FIXTURE
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (name, id) = line.split_once(' ').unwrap_or_else(|| panic!("{line:?}"));
        let hex = id.strip_prefix("0x").unwrap_or_else(|| panic!("{line:?}"));
        let id = u16::from_str_radix(hex, 16).unwrap_or_else(|e| panic!("{line:?}: {e}"));
        assert!(named.insert(name, id).is_none(), "{name} is listed twice");
    }
    named
}

#[test]
fn moonbridge_names_the_3_0_control_messages_as_rubylight_protocol_defines_them() {
    let named = named();
    assert_eq!(
        named,
        BTreeMap::from([
            (
                "CONTROL_MESSAGE_FEC_REPORT",
                fec_report::FEC_REPORT_MESSAGE_TYPE
            ),
            ("CONTROL_MESSAGE_USB", usb::USB_MESSAGE_TYPE),
            (
                "CONTROL_MESSAGE_TEXT_INPUT",
                text_input::TEXT_INPUT_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_RATE_CHANGE",
                rate_change::RATE_CHANGE_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_PIPELINE_RATES",
                pipeline_rates::PIPELINE_RATES_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_KEYBOARD_LAYOUT",
                keyboard_layout::KEYBOARD_LAYOUT_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_CURSOR_SHAPE_REQUEST",
                cursor_shape::CURSOR_SHAPE_REQUEST_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_CURSOR_POSITION",
                cursor_shape::CURSOR_POSITION_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_CLIPBOARD_SYNC",
                clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_FEC_SUMMARY",
                fec_report::FEC_SUMMARY_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_STREAM_DVR",
                stream_dvr::DVR_STATE_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_PARTY_AUDIO",
                party_audio::PARTY_AUDIO_CONTROL_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_SCREEN_CHANGE",
                screen_change::SCREEN_CHANGE_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_ACCESS_NOTICE",
                rubylight_protocol::access::ACCESS_UPDATE_MESSAGE_TYPE
            ),
            (
                "CONTROL_MESSAGE_GUESTS_CHANGED",
                guests_changed::GUESTS_CHANGED_MESSAGE_TYPE
            ),
        ])
    );
    // Every 3.0 and adopted type has a Java name but the host's cursor image and Frame Warp's
    // messages, which the Rust engine sends and handles itself and MoonBridge does not name. Of
    // the 7.0 types MoonBridge names Stream DVR and Party Audio, which the stream menu checks,
    // and of the later ones the screen change, which a foldable's stream checks.
    let mut listed: Vec<u16> = named.into_values().collect();
    listed.sort_unstable();
    let frame_warp = rubylight_protocol::frame_warp::FRAME_WARP_REQUEST_MESSAGE_TYPE
        ..=rubylight_protocol::frame_warp::FRAME_WARP_MASK_MESSAGE_TYPE;
    let mut defined: Vec<u16> = CONTROL_IDS
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| {
            ((RUBYLIGHT_3_CONTROL_IDS.contains(id) || ADOPTED_CONTROL_IDS.contains(id))
                && *id != cursor_shape::CURSOR_SHAPE_MESSAGE_TYPE
                && !frame_warp.contains(id))
                || *id == stream_dvr::DVR_STATE_MESSAGE_TYPE
                || *id == party_audio::PARTY_AUDIO_CONTROL_MESSAGE_TYPE
                || *id == screen_change::SCREEN_CHANGE_MESSAGE_TYPE
                || *id == rubylight_protocol::access::ACCESS_UPDATE_MESSAGE_TYPE
                || *id == guests_changed::GUESTS_CHANGED_MESSAGE_TYPE
        })
        .collect();
    defined.sort_unstable();
    assert_eq!(listed, defined);
}

/// Motion cover (0x5559) is a message the Rust engine sends and reads itself; MoonBridge does not
/// name it.
#[test]
fn the_engine_handles_motion_cover_under_its_registered_id() {
    use rubylight_protocol::motion_cover::MOTION_COVER_MESSAGE_TYPE;
    assert!(
        CONTROL_IDS
            .iter()
            .any(|(id, name)| *id == MOTION_COVER_MESSAGE_TYPE && *name == "motion cover")
    );
    assert_eq!(
        nightjar_core::control::wire::ptype::MOTION_COVER,
        MOTION_COVER_MESSAGE_TYPE
    );
    assert!(!named().values().any(|id| *id == MOTION_COVER_MESSAGE_TYPE));
}

/// The launch curtain (0x5548) is a 7.0 message the Rust engine reads itself; MoonBridge does
/// not name it. Its id is the one the host announces, and only a launch that asked hears it.
#[test]
fn the_engine_hears_the_launch_curtain_under_its_registered_id() {
    use rubylight_protocol::ids::RUBYLIGHT_7_CONTROL_IDS;
    use rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE;
    assert!(RUBYLIGHT_7_CONTROL_IDS.contains(&LAUNCH_CURTAIN_STATE_MESSAGE_TYPE));
    assert!(CONTROL_IDS
        .iter()
        .any(|(id, name)| *id == LAUNCH_CURTAIN_STATE_MESSAGE_TYPE && *name == "launch curtain"));
    assert_eq!(
        nightjar_core::control::wire::ptype::LAUNCH_CURTAIN,
        LAUNCH_CURTAIN_STATE_MESSAGE_TYPE
    );
    assert!(
        !named()
            .values()
            .any(|id| *id == LAUNCH_CURTAIN_STATE_MESSAGE_TYPE)
    );
}

/// Quick Suspend (0x554B) is a 7.0 message the Rust engine sends and reads itself; MoonBridge
/// does not name it, so it stays out of the file above. Its id is the one the host announces.
#[test]
fn the_engine_sends_quick_suspend_under_its_registered_id() {
    use nightjar_core::control::messages::{ClientMessage, MessageWire};
    use rubylight_protocol::ids::RUBYLIGHT_7_CONTROL_IDS;
    use rubylight_protocol::quick_suspend::{ClientRequest, Op, QUICK_SUSPEND_MESSAGE_TYPE};
    assert!(RUBYLIGHT_7_CONTROL_IDS.contains(&QUICK_SUSPEND_MESSAGE_TYPE));
    assert!(
        CONTROL_IDS
            .iter()
            .any(|(id, name)| *id == QUICK_SUSPEND_MESSAGE_TYPE && *name == "quick suspend")
    );
    let message = ClientMessage::QuickSuspend(ClientRequest {
        flags: 0,
        request_id: 1,
        op: Op::QueryState,
    });
    assert_eq!(message.message_type(), QUICK_SUSPEND_MESSAGE_TYPE);
    assert_eq!(message.announcement(), Some(QUICK_SUSPEND_MESSAGE_TYPE));
    assert!(!named().values().any(|id| *id == QUICK_SUSPEND_MESSAGE_TYPE));
}

/// Numbered input (0x5554) is the Rust engine's own, both ways; MoonBridge does not name it.
#[test]
fn the_engine_numbers_input_under_its_registered_id() {
    use rubylight_protocol::ids::RUBYLIGHT_71_CONTROL_IDS;
    use rubylight_protocol::input_repeat::INPUT_REPEAT_MESSAGE_TYPE;
    assert!(RUBYLIGHT_71_CONTROL_IDS.contains(&INPUT_REPEAT_MESSAGE_TYPE));
    assert!(
        CONTROL_IDS
            .iter()
            .any(|(id, _)| *id == INPUT_REPEAT_MESSAGE_TYPE)
    );
    assert_eq!(
        nightjar_core::control::wire::ptype::INPUT_REPEAT,
        INPUT_REPEAT_MESSAGE_TYPE
    );
    assert!(!named().values().any(|id| *id == INPUT_REPEAT_MESSAGE_TYPE));
}

/// The running game (0x555D) is for a computer with Steam; MoonBridge does not name it.
#[test]
fn the_engine_hears_the_running_game_under_its_registered_id() {
    use rubylight_protocol::running_game::RUNNING_GAME_MESSAGE_TYPE;
    assert!(
        CONTROL_IDS
            .iter()
            .any(|(id, _)| *id == RUNNING_GAME_MESSAGE_TYPE)
    );
    assert_eq!(
        nightjar_core::control::wire::ptype::RUNNING_GAME,
        RUNNING_GAME_MESSAGE_TYPE
    );
    assert!(!named().values().any(|id| *id == RUNNING_GAME_MESSAGE_TYPE));
}
