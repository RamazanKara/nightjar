//! JNI bridge for `com.limelight.nvstream.jni.NightjarHttpJni` launch, query building,
//! role disconnect, quit, and launch confirmation classification.

use std::time::Duration;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{JNI_FALSE, jboolean, jint, jlong, jstring};
use nightjar_core::http::{
    AppRole, DisplayLuminance, Error, HostCapabilities, HostDisplay, LaunchRequest,
    LaunchUnanswered, LaunchVerb, asks_to_confirm_replace, asks_to_confirm_terminate,
    is_role_completed, is_terminate_completed,
};
use nightjar_core::sdp::AudioConfiguration;
use rubylight_protocol::fec_report::FecChoice;
use rubylight_protocol::hdr_calibration::HdrCalibrationVolume;
use serde_json::{Value, json};

use crate::http::{CLIENTS, caps_from_arg, error_json, invalid_client, new_jstring, ok_json};
use crate::native_api;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_clientCancelAutoRate(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    if let Some(client) = CLIENTS.get(handle) {
        client.canceller().cancel_nowait();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_clientCheckAutoRate(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    caps_json: JString,
    plan_json: JString,
) -> jboolean {
    let Some(client) = CLIENTS.get(handle) else {
        return JNI_FALSE;
    };
    let caps = caps_from_arg(&mut env, &caps_json);
    native_api::string(&mut env, &plan_json)
        .and_then(|json| serde_json::from_str(&json).ok())
        .is_some_and(|plan| client.check_auto_rate(&caps, &plan)) as jboolean
}

fn decode_hex16(s: &str) -> Option<[u8; 16]> {
    let bytes = s.as_bytes();
    if bytes.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn parse_launch_request(v: &Value) -> Result<LaunchRequest, Error> {
    let ri_key = decode_hex16(v["ri_key_hex"].as_str().unwrap_or_default())
        .ok_or_else(|| Error::InvalidArgument("bad 16-byte hex for ri_key_hex".into()))?;
    let role = match v["role"].as_str().unwrap_or("STREAM") {
        "REMOTE_MONITOR" => AppRole::RemoteMonitor,
        "INPUT_ONLY" => AppRole::InputOnly,
        _ => AppRole::Stream,
    };
    let host_display = match v["host_display"].as_str().unwrap_or("HOST_DEFAULT") {
        "EXCLUSIVE" => HostDisplay::Exclusive,
        "EXTENDED_PRIMARY" => HostDisplay::ExtendedPrimary,
        "EXTENDED" => HostDisplay::Extended,
        "EXTENDED_ISOLATED" => HostDisplay::ExtendedIsolated,
        "EXTENDED_PRIMARY_ISOLATED" => HostDisplay::ExtendedPrimaryIsolated,
        "PHYSICAL" => HostDisplay::Physical,
        _ => HostDisplay::HostDefault,
    };
    let audio = match v["audio_surround"].as_str().unwrap_or("STEREO") {
        "SURROUND_51" => AudioConfiguration::SURROUND_51,
        "SURROUND_71" => AudioConfiguration::SURROUND_71,
        "SURROUND_714" => AudioConfiguration::SURROUND_714,
        _ => AudioConfiguration::STEREO,
    };
    let fec = v["fec"].as_str().and_then(FecChoice::parse);
    let display_luminance = v["display_luminance"]
        .as_object()
        .map(|d| DisplayLuminance {
            max_nits: d["max_nits"].as_f64().unwrap_or(0.0) as f32,
            min_nits: d["min_nits"].as_f64().unwrap_or(0.0) as f32,
            max_full_frame_nits: d["max_full_frame_nits"].as_f64().unwrap_or(0.0) as f32,
            estimated_from_ratio: d["estimated_from_ratio"].as_bool().unwrap_or(false),
        });
    let other_screen = v["other_screen"]
        .as_str()
        .and_then(rubylight_protocol::screen_change::parse_size);
    let hdr_calibration = v["hdr_calibration"].as_object().map(|c| {
        HdrCalibrationVolume {
            min_millinits: c["min_millinits"]
                .as_u64()
                .unwrap_or(5)
                .min(u16::MAX as u64) as u16,
            peak_nits: c["peak_nits"].as_u64().unwrap_or(1000).min(u16::MAX as u64) as u16,
            max_fall_nits: c["max_fall_nits"]
                .as_u64()
                .unwrap_or(400)
                .min(u16::MAX as u64) as u16,
        }
        .normalized()
    });
    Ok(LaunchRequest {
        app_id: v["app_id"].as_i64().unwrap_or(0) as i32,
        app_uuid: v["app_uuid"].as_str().unwrap_or_default().to_owned(),
        role,
        small_stream_input_only: v["small_stream_input_only"].as_bool().unwrap_or(false),
        mic_only: v["mic_only"].as_bool().unwrap_or(false),
        speakers_only: v["speakers_only"].as_bool().unwrap_or(false),
        width: v["width"].as_u64().unwrap_or(1920) as u32,
        height: v["height"].as_u64().unwrap_or(1080) as u32,
        fps: v["fps"].as_u64().unwrap_or(60) as u32,
        launch_refresh_rate_x100: v["launch_refresh_rate_x100"].as_u64().unwrap_or(0) as u32,
        client_refresh_rate_x100: v["client_refresh_rate_x100"].as_u64().unwrap_or(0) as u32,
        virtual_display: v["virtual_display"].as_bool().unwrap_or(false),
        virtual_display_scale: v["virtual_display_scale"].as_u64().unwrap_or(100) as u32,
        virtual_display_dpi: v["virtual_display_dpi"].as_u64().unwrap_or(0) as u32,
        host_display,
        // The Android app has no monitor picker yet.
        launch_monitor: None,
        vrr: v["vrr"].as_bool().unwrap_or(false),
        sops: v["sops"].as_bool().unwrap_or(true),
        play_local_audio: v["play_local_audio"].as_bool().unwrap_or(false),
        hdr: v["hdr"].as_bool().unwrap_or(false),
        ten_bit_sdr: v["ten_bit_sdr"].as_bool().unwrap_or(false),
        audio,
        ri_key,
        ri_key_id: v["ri_key_id"].as_i64().unwrap_or(0) as i32,
        prepared_controllers: v["prepared_controllers"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        gamepad_mask: v["gamepad_mask"].as_u64().unwrap_or(0) as u32,
        playstation_mask: v["playstation_mask"].as_u64().unwrap_or(0) as u32,
        persist_gamepads: v["persist_gamepads"].as_bool().unwrap_or(false),
        fec,
        rate_change: v["rate_change"].as_bool().unwrap_or(false),
        confirm_replace: v["confirm_replace"].as_bool().unwrap_or(false),
        // A malformed guard must not turn a protected launch into an ordinary one.
        pause_and_play: match v.get("pause_and_play") {
            None => None,
            Some(Value::String(guard)) => Some(guard.clone()),
            Some(_) => {
                return Err(Error::InvalidArgument(
                    "Invalid pause and play offer".into(),
                ));
            }
        },
        session_switch: v["session_switch"].as_bool().unwrap_or(false),
        clipboard_sync: v["clipboard_sync"].as_bool().unwrap_or(false),
        launch_curtain: v["launch_curtain"].as_bool().unwrap_or(false),
        // Only Steam on the player's own device has a use for it, and Android has none.
        running_game: false,
        auto_rate: serde_json::from_value(v["auto_rate"].clone()).ok(),
        party_audio: v["party_audio"].as_bool().unwrap_or(false),
        motion_cover: v["motion_cover"].as_bool().unwrap_or(false),
        usb_start: v["usb_launch"]
            .as_u64()
            .filter(|launch| *launch != 0)
            .map(crate::usb::start_name),
        headphone_surround: v["headphone_surround"].as_bool(),
        other_screen,
        display_luminance,
        hdr_calibration,
        rtx_hdr: v["rtx_hdr"].as_bool(),
        rtx_video: v["rtx_video"].as_bool(),
        hdr_static_only: v["hdr_static_only"].as_bool().unwrap_or(false),
        gamepad: v["gamepad"].as_str().map(str::to_owned),
        acked_ltr: true,
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_buildLaunchQuery(
    mut env: JNIEnv,
    _: JClass,
    request_json: JString,
    caps_json: JString,
    nvidia: jboolean,
) -> jstring {
    let raw = native_api::string(&mut env, &request_json).unwrap_or_default();
    let caps = caps_from_arg(&mut env, &caps_json);
    let reply = match serde_json::from_str::<Value>(&raw)
        .map_err(|e| Error::InvalidArgument(e.to_string()))
        .and_then(|v| parse_launch_request(&v))
    {
        Ok(req) => ok_json(req.query(&caps, nvidia != JNI_FALSE)),
        Err(e) => error_json(&e),
    };
    new_jstring(&env, &reply)
}

/// What the launch asks for that Java acts on later, from the code its query is written with.
fn launch_asks(request_json: &str, caps: &HostCapabilities) -> String {
    match serde_json::from_str::<Value>(request_json)
        .map_err(|e| Error::InvalidArgument(e.to_string()))
        .and_then(|v| parse_launch_request(&v))
    {
        Ok(req) => {
            let asks = req.asks(caps);
            ok_json(json!({
                "clipboard_sync": asks.clipboard_sync,
                "launch_curtain": asks.launch_curtain,
                "screen_change": asks.other_screen.is_some(),
            }))
        }
        Err(e) => error_json(&e),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_launchAsks(
    mut env: JNIEnv,
    _: JClass,
    request_json: JString,
    caps_json: JString,
) -> jstring {
    let raw = native_api::string(&mut env, &request_json).unwrap_or_default();
    let caps = caps_from_arg(&mut env, &caps_json);
    new_jstring(&env, &launch_asks(&raw, &caps))
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_launchApp(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    verb: JString,
    request_json: JString,
    caps_json: JString,
    nvidia: jboolean,
    read_timeout_ms: jint,
) -> jstring {
    let reply = (|| {
        let Some(client) = CLIENTS.get(handle) else {
            return invalid_client();
        };
        let verb = LaunchVerb::from_name(&native_api::string(&mut env, &verb).unwrap_or_default());
        let raw_req = native_api::string(&mut env, &request_json).unwrap_or_default();
        let caps = caps_from_arg(&mut env, &caps_json);
        let req = match serde_json::from_str::<Value>(&raw_req)
            .map_err(|e| Error::InvalidArgument(e.to_string()))
            .and_then(|v| parse_launch_request(&v))
        {
            Ok(r) => r,
            Err(e) => return error_json(&e),
        };
        let timeout =
            Duration::from_millis(u64::try_from(read_timeout_ms.max(1)).unwrap_or(120_000));
        match client.launch_with_capabilities(verb, &req, &caps, nvidia != JNI_FALSE, timeout) {
            Ok(Some(launched)) => ok_json(json!({
                "ok": true,
                "session_url": launched.ticket.rtsp_session_url(),
                "stream_address": launched.stream_address,
                "targeted_quit": launched.targeted_quit,
                "game_is_desktop": launched.desktop,
                "controllers_only": launched.controllers_only,
                // Only a foreground game can also match the PC's current app for End session.
                "game_quit_app_id": launched.game_target.as_ref().filter(|t| !t.separate).map(|t| t.app_id),
                "game_quit_target": launched.game_target.map(|target| target.to_string()),
                // Already checked and cleaned by the shared parser (launch_warning.rs).
                "warning_code": launched.warning.as_ref().map(|w| w.code.as_str()),
                "warning_message": launched.warning.as_ref().and_then(|w| w.message.as_deref()),
            })),
            Ok(None) => ok_json(json!({
                "ok": false,
            })),
            Err(Error::Status { code: 410, message }) => ok_json(json!({
                "ok": false,
                "confirming": true,
                "status": 410,
                "body": message,
            })),
            Err(Error::Io(ref io_err))
                if io_err
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<LaunchUnanswered>())
                    .is_some() =>
            {
                let seconds = io_err
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<LaunchUnanswered>())
                    .map(|u| u.seconds)
                    .unwrap_or(1);
                json!({
                    "error": {
                        "kind": "launch_timeout",
                        "seconds": seconds,
                        "message": io_err.to_string(),
                    }
                })
                .to_string()
            }
            Err(e) => error_json(&e),
        }
    })();
    new_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_disconnectRole(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    role_ordinal: jint,
) -> jstring {
    let reply = match CLIENTS.get(handle) {
        Some(client) => {
            let role = match role_ordinal {
                1 => AppRole::RemoteMonitor,
                2 => AppRole::InputOnly,
                _ => AppRole::Stream,
            };
            match client.disconnect_role(role) {
                Ok(v) => ok_json(v),
                Err(e) => error_json(&e),
            }
        }
        None => invalid_client(),
    };
    new_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_quitApp(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    target: JString,
) -> jstring {
    use nightjar_core::http::native_api::session::GameTarget;
    let target = match native_api::string(&mut env, &target).as_deref() {
        Some("") => None,
        Some(value) if let Some(target) = GameTarget::parse(value) => Some(target),
        _ => {
            return new_jstring(
                &env,
                &error_json(&Error::InvalidArgument("Invalid game to quit".into())),
            );
        }
    };
    let reply = match CLIENTS.get(handle) {
        Some(client) => match client.cancel_game(target.as_ref()) {
            Ok(v) => ok_json(v),
            Err(e) => error_json(&e),
        },
        None => invalid_client(),
    };
    new_jstring(&env, &reply)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHttpJni_launchConfirmationClassify(
    mut env: JNIEnv,
    _: JClass,
    status: jint,
    body: JString,
) -> jstring {
    let message = native_api::string(&mut env, &body).unwrap_or_default();
    let err = Error::Status {
        code: status,
        message,
    };
    let reply = ok_json(json!({
        "replace_required": asks_to_confirm_replace(&err),
        "terminate_required": asks_to_confirm_terminate(&err),
        "remote_monitor_completed": is_role_completed(AppRole::RemoteMonitor, &err),
        "input_only_completed": is_role_completed(AppRole::InputOnly, &err),
        "terminate_completed": is_terminate_completed(&err),
    }));
    new_jstring(&env, &reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_hears_the_reason_the_host_names_and_the_hosts_answer_as_before() {
        let (code, message) = (503, "Somebody else is signed in".to_owned());
        let read = |error: &Error| serde_json::from_str::<Value>(&error_json(error)).unwrap();
        let mut named = read(&Error::OtherAccount {
            code,
            message: message.clone(),
        });
        let plain = read(&Error::Status { code, message });
        assert_eq!(plain["error"]["error_code"], 503);
        assert_eq!(plain["error"].get("refusal"), None);
        let reason = named["error"].as_object_mut().unwrap().remove("refusal");
        assert_eq!(reason, Some(json!("other_account")));
        assert_eq!(named, plain);
    }

    #[test]
    fn pause_and_play_is_never_silently_removed() {
        let key = "0123456789abcdef0123456789abcdef";
        let guard = "d48bdc02-585f-4613-af1e-f29017932a82";
        let guarded = json!({"ri_key_hex": key, "pause_and_play": guard});
        let req = parse_launch_request(&guarded).unwrap();
        assert_eq!(req.pause_and_play.as_deref(), Some(guard));
        assert!(!req.confirm_replace);
        let invalid = json!({"ri_key_hex": key, "pause_and_play": true});
        assert!(parse_launch_request(&invalid).is_err());
    }

    /// Java reads three names; each follows its own wish, its own offer and the query's words.
    #[test]
    fn java_hears_what_the_launch_asked_for() {
        let host = |offers: &str| {
            let xml = include_str!(
                "../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"
            );
            let xml = xml.replace("</root>", &format!("{offers}</root>"));
            HostCapabilities::from_server_info_xml(&xml).unwrap()
        };
        let curtain = "<LaunchCurtainVersion>1</LaunchCurtainVersion>";
        let screens = "<ScreenChangeVersion>1</ScreenChangeVersion>";
        let other = HostCapabilities::from_server_info_xml(include_str!(
            "../../../app/src/test/resources/protocol/sunshine-serverinfo.xml"
        ))
        .unwrap();
        // (host, what it takes): clipboard sync, the curtain, the other screen.
        let hosts = [
            (host(""), [true, false, false]),
            (host(curtain), [true, true, false]),
            (host(screens), [true, false, true]),
            (host(&format!("{curtain}{screens}")), [true, true, true]),
            (other, [false; 3]),
            (HostCapabilities::UNKNOWN, [false; 3]),
        ];
        for (caps, takes) in &hosts {
            for wants in 0..8 {
                let wants = [wants & 1 != 0, wants & 2 != 0, wants & 4 != 0];
                let mut request = json!({
                    "ri_key_hex": "00112233445566778899AABBCCDDEEFF", "role": "STREAM",
                    "width": 1972, "height": 1248,
                    "clipboard_sync": wants[0], "launch_curtain": wants[1],
                });
                if wants[2] {
                    request["other_screen"] = json!("2448x1848");
                }
                let read = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
                let asks = read(&launch_asks(&request.to_string(), caps))["ok"].clone();
                let expected = json!({
                    "clipboard_sync": wants[0] && takes[0],
                    "launch_curtain": wants[1] && takes[1],
                    "screen_change": wants[2] && takes[2],
                });
                assert_eq!(asks, expected, "{takes:?} {wants:?}");
                let query = parse_launch_request(&request).unwrap().query(caps, false);
                for (name, words) in [
                    ("clipboard_sync", "&rlClipboardSync=1"),
                    ("launch_curtain", "&rlLaunchCurtain=1"),
                    ("screen_change", "&rlScreenChange=1&"),
                ] {
                    assert_eq!(asks[name], query.contains(words), "{name} {query}");
                }
            }
        }
        // A request without its key is refused here as it is by the query.
        for broken in ["{}", "no json"] {
            let refused: Value = serde_json::from_str(&launch_asks(broken, &hosts[0].0)).unwrap();
            assert!(refused.get("ok").is_none() && refused.get("error").is_some());
        }
    }

    #[test]
    fn the_launch_json_asks_for_the_curtain_only_when_it_says_so() {
        let key = "00112233445566778899AABBCCDDEEFF";
        let asked = json!({"ri_key_hex": key, "launch_curtain": true});
        assert!(parse_launch_request(&asked).unwrap().launch_curtain);
        let older = json!({"ri_key_hex": key});
        assert!(!parse_launch_request(&older).unwrap().launch_curtain);
        assert!(!parse_launch_request(&older).unwrap().party_audio);
        let party = json!({"ri_key_hex": key, "party_audio": true});
        assert!(parse_launch_request(&party).unwrap().party_audio);
        assert!(!parse_launch_request(&older).unwrap().session_switch);
        let switch = json!({"ri_key_hex": key, "session_switch": true});
        assert!(parse_launch_request(&switch).unwrap().session_switch);
        assert!(!parse_launch_request(&older).unwrap().motion_cover);
        let cover = json!({"ri_key_hex": key, "motion_cover": true});
        assert!(parse_launch_request(&cover).unwrap().motion_cover);
        assert_eq!(
            parse_launch_request(&older).unwrap().headphone_surround,
            None
        );
        for on in [true, false] {
            let surround = json!({"ri_key_hex": key, "headphone_surround": on});
            assert_eq!(
                parse_launch_request(&surround).unwrap().headphone_surround,
                Some(on)
            );
        }
        assert_eq!(parse_launch_request(&older).unwrap().usb_start, None);
        for (launch, name) in [(0, None), (0xa1b2, Some("a1b2"))] {
            let usb = json!({"ri_key_hex": key, "usb_launch": launch});
            let request = parse_launch_request(&usb).unwrap();
            assert_eq!(request.usb_start.as_deref(), name);
        }
        assert_eq!(parse_launch_request(&older).unwrap().other_screen, None);
        for (size, read) in [
            ("2448x1848", Some((2448, 1848))),
            ("2448", None),
            ("", None),
        ] {
            let fold = json!({"ri_key_hex": key, "other_screen": size});
            let request = parse_launch_request(&fold).unwrap();
            assert_eq!(request.other_screen, read, "{size:?}");
        }
        assert_eq!(parse_launch_request(&older).unwrap().gamepad, None);
        let gamepad = json!({"ri_key_hex": key, "gamepad": "vhf_steam"});
        assert_eq!(
            parse_launch_request(&gamepad).unwrap().gamepad.as_deref(),
            Some("vhf_steam")
        );
    }
}
