//! JNI bridge for `PairingLink`, `InviteLink` and `PlayLink` (`NightjarJni.uriCall`), delegating
//! parsing, display formatting, and normalization to `rubylight_protocol::{pairing_uri,
//! invite_uri, play_uri}` and what a link to a game does to `nightjar_policy::play_link`.

use std::fmt::Write as _;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use rubylight_protocol::invite_uri::ParsedInvite;
use rubylight_protocol::pairing_uri::PairingUri;
use rubylight_protocol::play_uri::{PlayUri, Refused};
use serde_json::{Value, json};

use crate::native_api;

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn call(request: Option<&str>) -> String {
    let Some(request) = request else {
        return json!({"error": "invalid", "message": "request is null"}).to_string();
    };
    let req: Value = match serde_json::from_str(request) {
        Ok(value) => value,
        Err(e) => return json!({"error": "json", "message": e.to_string()}).to_string(),
    };
    let text = req.get("text").and_then(Value::as_str).unwrap_or_default();
    match req.get("op").and_then(Value::as_str) {
        Some("pairing_is_link") => json!({"ok": PairingUri::extract(text).is_some()}).to_string(),
        Some("pairing_parse") => {
            let parsed = PairingUri::extract(text).and_then(|extracted| {
                PairingUri::parse(extracted).map(|p| {
                    json!({
                        "otp": p.otp,
                        "passphrase": p.passphrase,
                        "unique_id": p.unique_id,
                        "name": p.name,
                        "shown_name": p.shown_name(),
                        "host": p.host,
                        "shown_address": p.shown_address(),
                        "port": p.port,
                        "cert_sha256_hex": hex(&p.cert_sha256),
                        "extracted": extracted,
                        "to_uri": p.to_uri(),
                    })
                })
            });
            json!({"ok": parsed}).to_string()
        }
        Some("invite_is_link") => {
            json!({"ok": ParsedInvite::extract(text).is_some() || ParsedInvite::is_newer(text)})
                .to_string()
        }
        Some("invite_is_newer") => json!({"ok": ParsedInvite::is_newer(text)}).to_string(),
        Some("invite_parse") => {
            let parsed = ParsedInvite::extract(text).and_then(|extracted| {
                ParsedInvite::parse(extracted).map(|inv| {
                    let (
                        ports,
                        session_hex,
                        endpoints,
                        nat,
                        ipv6,
                        lan,
                        external_ipv4,
                        mapped_ports,
                    ) = match &inv {
                        ParsedInvite::V1(v1) => (
                            json!({
                                "http": v1.ports.http,
                                "https": v1.ports.https,
                                "rtsp": v1.ports.rtsp,
                                "video": v1.ports.video,
                                "audio": v1.ports.audio,
                                "control": v1.ports.control,
                                "mic": v1.ports.mic,
                            }),
                            v1.session.map(|s| hex(&s)),
                            v1.endpoints
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>(),
                            v1.nat.as_str(),
                            v1.ipv6.iter().map(ToString::to_string).collect::<Vec<_>>(),
                            v1.lan.iter().map(ToString::to_string).collect::<Vec<_>>(),
                            v1.external_ipv4.map(|ip| ip.to_string()),
                            v1.mapped_ports,
                        ),
                        ParsedInvite::V2(_) => (
                            json!({
                                "http": 47989,
                                "https": 47984,
                                "rtsp": 48010,
                                "video": 47998,
                                "audio": 48000,
                                "control": 47999,
                                "mic": 0,
                            }),
                            None,
                            Vec::new(),
                            "",
                            Vec::new(),
                            Vec::new(),
                            None,
                            false,
                        ),
                    };
                    json!({
                        "version": inv.version(),
                        "unique_id": inv.unique_id(),
                        "cert_sha256_hex": hex(&inv.cert_sha256()),
                        "name": inv.name(),
                        "shown_name": inv.shown_name(),
                        "expires": inv.expires(),
                        "permission": inv.permission(),
                        "ports": ports,
                        "session_hex": session_hex,
                        "endpoints": endpoints,
                        "nat": nat,
                        "ipv6": ipv6,
                        "lan": lan,
                        "external_ipv4": external_ipv4,
                        "mapped_ports": mapped_ports,
                        "extracted": extracted,
                        "to_uri": inv.to_uri(),
                    })
                })
            });
            json!({"ok": parsed}).to_string()
        }
        Some("play_is_link") => json!({"ok": PlayUri::is_link(text)}).to_string(),
        Some("play_is_newer") => {
            json!({"ok": PlayUri::parse(text) == Err(Refused::Newer)}).to_string()
        }
        Some("play_parse") => {
            let parsed = PlayUri::parse(text).ok().map(|link| {
                json!({
                    "pc": link.pc,
                    "app": link.app,
                    "app_number": link.app_number().and_then(|id| i32::try_from(id).ok()),
                    "shown_name": link.shown_name(),
                })
            });
            json!({"ok": parsed}).to_string()
        }
        Some("play_make") => {
            let field = |key: &str| req.get(key).and_then(Value::as_str).unwrap_or_default();
            json!({"ok": PlayUri::make(field("pc"), field("app"), field("name"))}).to_string()
        }
        Some("play_action") => {
            use nightjar_policy::play_link::{Pc, decide};
            // As `PlayLink.Pc` spells them. A word this version does not know is a PC it does not.
            let pc = match req.get("pc").and_then(Value::as_str) {
                Some("PAIRED") => Pc::Paired,
                Some("NOT_PAIRED") => Pc::NotPaired,
                _ => Pc::Unknown,
            };
            let listed = req.get("listed").and_then(Value::as_bool).unwrap_or(false);
            json!({"ok": decide(pc, listed).id()}).to_string()
        }
        Some("clean_manual_address") => {
            json!({"ok": nightjar_policy::hosts::clean_manual_address(text)}).to_string()
        }
        _ => json!({"error": "invalid", "message": "unknown uri op"}).to_string(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeUriCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = native_api::string(&mut env, &request);
    let reply = call(request.as_deref());
    match env.new_string(reply) {
        Ok(s) => s.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trimmed_pairing_and_invite_uris() {
        let pairing = "  rubylight://pair?v=1&host=192.168.1.10&port=47989&otp=1234&pass=secret&id=my-pc&fp=00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff&name=My%20PC  ";
        let is_link: Value = serde_json::from_str(&call(Some(
            &json!({"op": "pairing_is_link", "text": pairing}).to_string(),
        )))
        .unwrap();
        assert_eq!(is_link["ok"], true);
        let parsed: Value = serde_json::from_str(&call(Some(
            &json!({"op": "pairing_parse", "text": pairing}).to_string(),
        )))
        .unwrap();
        assert_eq!(parsed["ok"]["shown_name"], "My PC");
        assert_eq!(parsed["ok"]["port"], 47989);
        assert_eq!(parsed["ok"]["extracted"], pairing.trim());

        let chat = format!("Pair with my PC: {} (expires soon)", pairing.trim());
        let parsed_chat: Value = serde_json::from_str(&call(Some(
            &json!({"op": "pairing_parse", "text": chat}).to_string(),
        )))
        .unwrap();
        assert_eq!(parsed_chat["ok"]["extracted"], pairing.trim());
    }

    #[test]
    fn a_link_to_a_game_only_ever_shows_it() {
        let ask = |request: Value| -> Value {
            serde_json::from_str(&call(Some(&request.to_string()))).unwrap()
        };
        let made =
            ask(json!({"op": "play_make", "pc": "pc-1", "app": "42", "name": "My\u{202e} Game"}));
        let text = made["ok"].as_str().unwrap();
        assert_eq!(ask(json!({"op": "play_is_link", "text": text}))["ok"], true);
        let read = ask(json!({"op": "play_parse", "text": text}));
        assert_eq!(read["ok"]["app_number"], 42);
        assert_eq!(read["ok"]["shown_name"], "My Game");
        assert!(ask(json!({"op": "play_make", "pc": "", "app": "42"}))["ok"].is_null());

        let newer = "rubylight://play?v=2";
        assert!(ask(json!({"op": "play_parse", "text": newer}))["ok"].is_null());
        assert_eq!(
            ask(json!({"op": "play_is_newer", "text": newer}))["ok"],
            true
        );
        assert_eq!(
            ask(json!({"op": "play_is_newer", "text": text}))["ok"],
            false
        );

        let action = |facts: Value| ask(facts)["ok"].clone();
        assert_eq!(
            action(json!({"op": "play_action", "pc": "PAIRED", "listed": true})),
            "game"
        );
        assert_eq!(
            action(json!({"op": "play_action", "pc": "PAIRED"})),
            "no_game"
        );
        assert_eq!(action(json!({"op": "play_action"})), "add_pc");
    }

    #[test]
    fn percent_nul_in_pairing_and_invite_fields_round_trips_over_json() {
        let fp = "ab".repeat(32);
        let pairing = format!(
            "rubylight://pair?v=1&host=192.168.1.10&port=47989&otp=12%0034&pass=a%00b&id=id%001&fp={fp}&name=My%00PC"
        );
        let parsed_pair: Value = serde_json::from_str(&call(Some(
            &json!({"op": "pairing_parse", "text": pairing}).to_string(),
        )))
        .unwrap();
        assert_eq!(parsed_pair["ok"]["otp"], "12\u{0}34");
        assert_eq!(parsed_pair["ok"]["passphrase"], "a\u{0}b");
        assert_eq!(parsed_pair["ok"]["unique_id"], "id\u{0}1");
        assert_eq!(parsed_pair["ok"]["name"], "My\u{0}PC");
        assert_eq!(parsed_pair["ok"]["shown_name"], "MyPC");

        let invite = format!(
            "rubylight://invite#v=1&k={}&id=pc-1&fp={fp}&name=Room%00PC&exp=1800000000&perm=view&ports=47989,47984,48010,47998,48000,47999,0",
            "01".repeat(32)
        );
        let parsed_inv: Value = serde_json::from_str(&call(Some(
            &json!({"op": "invite_parse", "text": invite}).to_string(),
        )))
        .unwrap();
        assert_eq!(parsed_inv["ok"]["name"], "Room\u{0}PC");
        assert_eq!(parsed_inv["ok"]["shown_name"], "RoomPC");
    }

    #[test]
    fn cleans_pasted_console_urls_over_uri_call() {
        let clean = |text: &str| -> String {
            let reply: Value = serde_json::from_str(&call(Some(
                &json!({"op": "clean_manual_address", "text": text}).to_string(),
            )))
            .unwrap();
            reply["ok"].as_str().unwrap().to_owned()
        };
        assert_eq!(clean("https://192.168.1.20:47990"), "192.168.1.20");
        assert_eq!(clean("homepc:47990/"), "homepc");
        assert_eq!(clean("https://[fe80::1]:47990/pin"), "[fe80::1]");
        assert_eq!(clean("homepc:47989"), "homepc:47989");
        assert_eq!(
            clean("https://user@homepc:47990"),
            "https://user@homepc:47990"
        );
        assert_eq!(clean("ftp://homepc"), "ftp://homepc");
    }
}
