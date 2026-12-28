//! Exercise process-wide restoration in a fresh process without opening an SDK.
use rubylight_traverse::{crypto, overlay};
use std::fs;

#[test]
fn pending_cleanup_cannot_hide_a_disabled_membership() {
    let root = std::env::temp_dir().join(format!(
        "restore-{:x}",
        u64::from_ne_bytes(crypto::random())
    ));
    let add = |network: &str, record: &str| {
        let hash = crypto::sha256(&[b"tailscale/", network.as_bytes()]);
        let id = hash[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let dir = root.join("networks").join(&id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(record),
            serde_json::json!({"provider":"tailscale","network":network}).to_string(),
        )
        .unwrap();
        (id, dir)
    };
    let (old, pending) = add("https://old.invalid", "removing.json");
    // A non-directory causes remove_dir_all to fail on every test platform.
    fs::write(pending.join("node"), "busy").unwrap();
    let (saved, inactive) = add("", "profile.json");
    fs::create_dir(inactive.join("node")).unwrap();
    overlay::init_host(&root).unwrap();
    let status = overlay::status();
    assert!(status.contains(&saved) && status.contains(&old));
    assert!(status.contains("Play over the internet is off"));
    assert!(pending.join("removing.json").is_file());
    assert_eq!(overlay::destinations(), serde_json::json!([]));
    fs::remove_file(pending.join("node")).unwrap();
    overlay::remove(&old).unwrap();
    assert!(!pending.exists());
    assert!(inactive.exists());
    overlay::remove(&saved).unwrap();
    assert_eq!(overlay::status(), "[]");
    fs::remove_dir_all(root).unwrap();
}
