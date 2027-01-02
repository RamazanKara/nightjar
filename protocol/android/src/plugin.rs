//! Single JSON interface to Nightjar's plugin catalog, appearance and launcher lifecycle.

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use nightjar_policy::plugin::{self, Choice, Event, Options, Page, Reason, Room, State};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Cards {
        #[serde(default)]
        options: Options,
    },
    Resolve {
        choice: Choice,
        #[serde(default)]
        options: Options,
    },
    /// Where the parts of one page stand in the room its window has.
    Place {
        page: Page,
        spacing: f32,
        room: Room,
    },
    Event {
        #[serde(default)]
        state: State,
        event: Event,
        now_ms: u64,
        #[serde(default)]
        screen_reader: bool,
    },
}

fn answer(request: &str) -> Result<Value, Reason> {
    if request.len() > plugin::MAX_BYTES {
        return Err(Reason::TooLarge);
    }
    match serde_json::from_str(request).map_err(|_| Reason::Invalid)? {
        Request::Cards { options } => {
            let cards: Vec<_> = plugin::BUNDLED
                .iter()
                .filter_map(|(id, _)| plugin::bundled(id).ok())
                .map(|p| json!(p.card(options.form, &options.language)))
                .collect();
            Ok(json!({"cards":cards}))
        }
        Request::Resolve { choice, options } => {
            Ok(json!({"look":plugin::resolve(&choice,&options)?}))
        }
        Request::Place {
            page,
            spacing,
            room,
        } => Ok(json!({"place":plugin::place(&page, spacing, &room)})),
        Request::Event {
            mut state,
            event,
            now_ms,
            screen_reader,
        } => {
            let notice = state.apply(event, now_ms, screen_reader);
            Ok(json!({"state":state,"active":state.active(),"notice":notice}))
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_plugin(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = crate::native_api::string(&mut env, &request);
    let response = answer(request.as_deref().unwrap_or_default())
        .unwrap_or_else(|error| json!({"error":error}));
    env.new_string(response.to_string())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_vectors_match_the_reference() {
        for line in
            include_str!("../../../app/src/test/resources/protocol/plugin-vectors.jsonl").lines()
        {
            let v: Value = serde_json::from_str(line).unwrap();
            let response = answer(&v["request"].to_string()).unwrap();
            let look = &response["look"];
            assert_eq!(look["colors"], v["colors"], "{}", v["request"]);
            assert_eq!(look["parts"]["home"]["bar"], v["bar"]);
            assert_eq!(look["parts"]["home"]["stage"], v["stage"]);
            assert_eq!(look["corrections"], json!([]));
        }
    }
    #[test]
    fn plugin_choices_survive_the_json_boundary() {
        assert_eq!(
            answer(r#"{"op":"cards"}"#).unwrap()["cards"]
                .as_array()
                .unwrap()
                .len(),
            plugin::BUNDLED.len()
        );
        let t = answer(
            r#"{"op":"event","event":{"action":"try","choice":{"id":"ledger"}},"now_ms":0}"#,
        )
        .unwrap();
        assert_eq!(t["state"]["saved"]["id"], "");
        assert_eq!(t["active"]["id"], "ledger");
        let commit = json!({"op":"event","event":{"action":"keep"},"state":t["state"],"now_ms":1});
        let saved = answer(&commit.to_string()).unwrap();
        assert_eq!(saved["state"]["saved"]["palette"], "green");
        assert!(saved["state"]["trial"].is_null());
        assert!(answer("{}").is_err());
    }
    #[test]
    fn a_page_asks_for_its_places_with_what_a_look_came_with() {
        let look = answer(r#"{"op":"resolve","choice":{"id":"almanac"}}"#).unwrap()["look"].clone();
        let ask = |part: &str| {
            answer(
                &json!({"op":"place","page":look["parts"]["home"],"spacing":look["spacing"],
                    "room":{"width":343.0,"height":740.0,"part":part}})
                .to_string(),
            )
            .unwrap()["place"]
                .clone()
        };
        let whole = ask("whole");
        assert!(whole["cells"]["columns"].as_u64().unwrap() >= 2);
        // Half open, the stage has its own half and gives nothing to a row of games.
        assert!(ask("stage")["most"].as_f64() > whole["most"].as_f64());
        assert_eq!(ask("games")["cells"]["columns"], whole["cells"]["columns"]);
        assert!(answer(r#"{"op":"place","page":{},"spacing":1.0,"room":{"part":"lid"}}"#).is_err());
    }
    #[test]
    fn showcase_place_handles_sideways_phone_slim_and_low_strip() {
        let look =
            answer(r#"{"op":"resolve","choice":{"id":"showcase"}}"#).unwrap()["look"].clone();
        let ask = |height: f32, touch: bool| {
            answer(
                &json!({"op":"place","page":look["parts"]["home"],"spacing":look["spacing"],
                    "room":{"width":804.0,"height":height,"beside":true,"touch":touch}})
                .to_string(),
            )
            .unwrap()["place"]
                .clone()
        };
        let slim = ask(343.0, true);
        assert_eq!(slim["slim"], true);
        assert_eq!(slim["order"], "center");
        assert_eq!(slim["play"], 76.0);
        assert_eq!(slim["cells"]["columns"], 3);

        let strip = ask(343.0, false);
        assert_eq!(strip["slim"], false);
        assert_eq!(strip["order"], "strip");
        assert_eq!(strip["play"], 52.0);
        assert_eq!(strip["most"], 68.0);

        let tall = ask(650.0, true);
        assert_eq!(tall["slim"], false);
        assert_eq!(tall["order"], "center");
    }
}
