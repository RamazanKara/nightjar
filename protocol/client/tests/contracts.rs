//! Consolidated contract and golden integration tests for `nightjar-core`.
//! Linked as one test binary to avoid redundant per-file link overhead while
//! keeping each test file at its existing path for clean cross-branch merges.

#[path = "capabilities_contract.rs"]
mod capabilities_contract;
#[path = "control_messages_contract.rs"]
mod control_messages_contract;
#[path = "enet_clock.rs"]
mod enet_clock;
#[path = "enet_rtt.rs"]
mod enet_rtt;
#[path = "golden_media.rs"]
mod golden_media;
#[path = "redact_contract.rs"]
mod redact_contract;
#[path = "roaming_vectors.rs"]
mod roaming_vectors;
#[path = "visible_size_contract.rs"]
mod visible_size_contract;

#[test]
fn every_top_level_test_file_is_linked() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let expected = [
        "capabilities_contract.rs",
        "contracts.rs",
        "control_loopback.rs",
        "control_messages_contract.rs",
        "enet_clock.rs",
        "enet_outage.rs",
        "enet_rtt.rs",
        "golden_media.rs",
        "http_api.rs",
        "loopback.rs",
        "redact_contract.rs",
        "roaming_vectors.rs",
        "session_loopback.rs",
        "visible_size_contract.rs",
    ];
    let mut actual: Vec<String> = std::fs::read_dir(&dir)
        .expect("read tests dir")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                Some(path.file_name()?.to_string_lossy().into_owned())
            } else {
                None
            }
        })
        .collect();
    actual.sort();
    assert_eq!(
        actual, expected,
        "autotests = false: register any new tests/*.rs in tests/contracts.rs, tests/loopback.rs, or Cargo.toml"
    );
}
