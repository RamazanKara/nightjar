//! Internet Play with the platform entry point that also redeems pairing invitations.
pub use nightjar_engine::internet::*;
use crate::http::InternetPlay;
use std::net::IpAddr;

/// One JSON request in, one JSON answer out, for Android's `com.limelight.computers.InternetPlay`
/// (desktop calls the functions above directly). The answer is `{"ok": ...}` or
/// `{"error": words}`. Requests, by `op`:
///
/// - `enable` `{on}`: the device's setting.
/// - `addresses` `{reply}`: the internet addresses to poll after the local ones, in order:
///   `{"ipv6": [..], "mapped": ip|null, "port": http}`.
/// - `connect` `{host, reply, tried: {lan, ipv6, mapped}}`: blocks up to [`PUNCH_WAIT`];
///   `{"address", "port"}` of the tunnel's loopback end, or the error for every path.
/// - `unreachable` `{reply, tried}`: the error for every path without punching.
/// - `path` `{address, lan: [..], reply|null}`: `"lan"`, `"ipv6"`, `"mapped"` or `"punched"`.
/// - `stop` `{host}`, `stopAll`.
/// - `invite` `{link, now}`: what the confirmation shows ([`crate::invite::summary`]).
/// - `redeem` `{link, uniqueId, certificate, key, name, now}`: blocks while the PC is reached and
///   pairs; `{uniqueId, name, address, port, httpsPort, path, certificate, reply}`.
pub mod json {
    use super::*;
    use serde_json::{Value, json};

    fn reply(request: &Value) -> Result<InternetPlay, String> {
        let text = request
            .get("reply")
            .and_then(Value::as_str)
            .ok_or("no reply")?;
        InternetPlay::parse(text).map_err(|e| e.to_string())
    }

    fn tried(request: &Value) -> Tried {
        let flag = |name: &str| request["tried"][name].as_bool().unwrap_or(false);
        Tried {
            lan: flag("lan"),
            ipv6: flag("ipv6"),
            mapped: flag("mapped"),
        }
    }

    fn answer(request: &Value) -> Result<Value, String> {
        let text = |name: &str| request.get(name).and_then(Value::as_str);
        match text("op").ok_or("no op")? {
            "enable" => {
                set_enabled(request["on"].as_bool().ok_or("no on")?);
                Ok(Value::Null)
            }
            "addresses" => {
                let reply = reply(request)?;
                let mapped = reply.external_ipv4.filter(|_| reply.mapped_ports);
                Ok(json!({
                    "ipv6": reply.ipv6.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "mapped": mapped.map(|ip| ip.to_string()),
                    "port": reply.ports.http,
                }))
            }
            "connect" => {
                let reply = reply(request)?;
                let host = text("host").ok_or("no host")?;
                let at = punch(host, &reply, tried(request))?;
                Ok(json!({"address": at.ip().to_string(), "port": at.port()}))
            }
            "unreachable" => Ok(Value::String(unreachable(
                &reply(request)?,
                tried(request),
                None,
            ))),
            "path" => {
                let address: IpAddr = text("address")
                    .and_then(|a| a.parse().ok())
                    .ok_or("no address")?;
                let lan: Vec<IpAddr> = request["lan"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|a| a.as_str()?.parse().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let reply = reply(request).ok();
                Ok(Value::String(
                    path_for_host(text("host"), address, &lan, reply.as_ref())
                        .key()
                        .into(),
                ))
            }
            "stop" => {
                stop(text("host").ok_or("no host")?);
                Ok(Value::Null)
            }
            "stopAll" => {
                stop_all();
                Ok(Value::Null)
            }
            "invite" => {
                let link = crate::invite::parse(text("link").ok_or("no link")?)?;
                Ok(crate::invite::summary(
                    &link,
                    request["now"].as_u64().unwrap_or(0),
                ))
            }
            "redeem" => {
                let link = crate::invite::parse(text("link").ok_or("no link")?)?;
                let identity = crate::http::ClientIdentity::from_pem(
                    text("uniqueId").ok_or("no uniqueId")?,
                    text("certificate").ok_or("no certificate")?,
                    text("key").ok_or("no key")?,
                )
                .map_err(|e| e.to_string())?;
                let redeemed = crate::invite::redeem(
                    &link,
                    std::sync::Arc::new(identity),
                    text("name").unwrap_or("Nightjar"),
                    request["now"].as_u64().unwrap_or(0),
                )?;
                Ok(json!({
                    "uniqueId": redeemed.unique_id,
                    "name": redeemed.name,
                    "address": redeemed.address.ip().to_string(),
                    "port": redeemed.address.port(),
                    "httpsPort": redeemed.https_port,
                    "path": redeemed.path.key(),
                    "certificate": redeemed.server_certificate_pem,
                    "reply": redeemed.reply,
                }))
            }
            other => Err(format!("unknown op {other}")),
        }
    }

    pub fn call(request: &str) -> String {
        let answer = serde_json::from_str::<Value>(request)
            .map_err(|_| "the request is not JSON".to_owned())
            .and_then(|request| answer(&request));
        match answer {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error }),
        }
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const REPLY: &str = r#"{"version":1,"enabled":true,"portMapping":true,
        "externalIpv4":"203.0.113.5","mappedPorts":true,"ipv6":["2001:db8::5"],
        "ports":{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}"#;

    #[test]
    fn the_json_calls_answer_addresses_paths_and_refusals() {
        let request = |value: serde_json::Value| -> serde_json::Value {
            serde_json::from_str(&json::call(&value.to_string())).unwrap()
        };
        let addresses = request(serde_json::json!({"op": "addresses", "reply": REPLY}));
        assert_eq!(addresses["ok"]["ipv6"][0], "2001:db8::5");
        assert_eq!(addresses["ok"]["mapped"], "203.0.113.5");
        assert_eq!(addresses["ok"]["port"], 47989);
        let path = request(serde_json::json!({
            "op": "path", "address": "2001:db8::5", "lan": ["192.168.1.10"], "reply": REPLY
        }));
        assert_eq!(path["ok"], "ipv6");
        let lan = request(serde_json::json!({
            "op": "path", "address": "192.168.1.10", "lan": ["192.168.1.10"], "reply": null
        }));
        assert_eq!(lan["ok"], "lan");
        // No secret: connect refuses at once with the words for every path, and punches nothing.
        let refused = request(serde_json::json!({
            "op": "connect", "host": "h", "reply": REPLY, "tried": {"lan": true, "ipv6": true, "mapped": true}
        }));
        let words = refused["error"].as_str().unwrap();
        assert!(words.starts_with("The PC could not be reached."), "{words}");
        assert!(words.contains("a forwarded port: no answer"), "{words}");
        assert!(request(serde_json::json!({"op": "nope"}))["error"].is_string());
        assert!(
            serde_json::from_str::<serde_json::Value>(&json::call("not json")).unwrap()["error"]
                .is_string()
        );
    }
}
