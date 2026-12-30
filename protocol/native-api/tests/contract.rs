//! Native API v1 JSON fixture and contract integration tests, linked as one test
//! binary with a shared LF-checked round-trip helper.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value as Json;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Parses the fixture, verifies LF line endings, writes it back and compares
/// JSON values, then deserializes a second time so a field the types drop,
/// rename, add, or fail to round-trip fails here.
fn round_trip<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(name: &str) -> T {
    let text = fixture(name);
    assert!(!text.contains('\r'), "{name}.json must use LF");
    let expected: Json = serde_json::from_str(&text).unwrap();
    let typed: T = serde_json::from_str(&text).unwrap_or_else(|error| panic!("{name}: {error}"));
    let serialized = serde_json::to_value(&typed).unwrap();
    assert_eq!(serialized, expected, "{name}");
    let again: T = serde_json::from_value(serialized).unwrap();
    assert_eq!(again, typed, "{name}");
    typed
}

#[path = "contract/dvr.rs"]
mod dvr;
#[path = "contract/error_explained.rs"]
mod error_explained;
#[path = "contract/fixtures.rs"]
mod fixtures;
#[path = "contract/party_audio.rs"]
mod party_audio;
#[path = "contract/wake_audio.rs"]
mod wake_audio;
#[path = "contract/wake_relay.rs"]
mod wake_relay;

#[test]
fn measurement_is_bounded_and_additive() {
    use rubylight_native_api::measurement::*;
    let _ = round_trip::<Facts>("measurement");
    assert_eq!(
        serde_json::from_str::<Codec>(r#""future""#).unwrap(),
        Codec::Unknown
    );
    const {
        assert!(BURSTS * (PACKETS * (BYTES + 48) + TOKEN + 1 + 48) + 65536 < 2 * 1024 * 1024);
    }
}
