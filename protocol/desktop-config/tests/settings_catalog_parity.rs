//! Snapshot parity tests between generated desktop `Settings::default()` and `settings.toml`.

use std::collections::BTreeSet;

use nightjar_desktop_config::config::{
    DESKTOP_OVERRIDE_KEYS, DESKTOP_SETTING_KEYS, Settings,
};
use nightjar_policy::settings_catalog_gen as cat;

#[test]
fn desktop_default_serializes_every_catalog_field_except_skipped_and_retired() {
    let value = serde_json::to_value(Settings::default()).expect("Settings::default serializes");
    let serialized: BTreeSet<&str> = value
        .as_object()
        .expect("Settings serializes to JSON object")
        .keys()
        .map(String::as_str)
        .collect();

    // `packet_size` and `no_usb_devices` are #[serde(skip)].
    let skipped = BTreeSet::from(["packet_size", "no_usb_devices"]);
    let expected: BTreeSet<&str> = DESKTOP_SETTING_KEYS
        .iter()
        .copied()
        .filter(|k| !skipped.contains(k))
        .collect();

    assert_eq!(serialized, expected);
    assert_eq!(DESKTOP_SETTING_KEYS.len(), cat::DESKTOP_SETTING_COUNT);
    assert!(!DESKTOP_OVERRIDE_KEYS.is_empty());
    for key in DESKTOP_OVERRIDE_KEYS {
        assert!(expected.contains(key), "override key {key} missing from serialized Settings");
    }
}

#[test]
fn desktop_default_round_trips_losslessly() {
    let defaults = Settings::default();
    let json = serde_json::to_string(&defaults).unwrap();
    let decoded: Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, defaults);
}

#[test]
fn desktop_ux_control_settings_default_off_and_override_scopes_match() {
    let defaults = Settings::default();
    assert!(!defaults.minimize_to_tray);
    assert!(!defaults.pointer_region_lock);
    assert!(!defaults.disable_ui_gamepad);
    assert!(!defaults.floating_stream_button);
    assert!(!defaults.floating_button_stick_clicks);
    assert!(defaults.home_artwork);

    // Layer-overridable stream settings vs global app settings.
    assert!(DESKTOP_OVERRIDE_KEYS.contains(&"pointer_region_lock"));
    assert!(DESKTOP_OVERRIDE_KEYS.contains(&"floating_stream_button"));
    assert!(!DESKTOP_OVERRIDE_KEYS.contains(&"minimize_to_tray"));
    assert!(!DESKTOP_OVERRIDE_KEYS.contains(&"disable_ui_gamepad"));
    assert!(!DESKTOP_OVERRIDE_KEYS.contains(&"home_artwork"));

    let mut custom = defaults;
    custom.minimize_to_tray = true;
    custom.pointer_region_lock = true;
    custom.disable_ui_gamepad = true;
    custom.floating_stream_button = true;
    let decoded: Settings = serde_json::from_str(&serde_json::to_string(&custom).unwrap()).unwrap();
    assert_eq!(decoded, custom);
}

#[test]
fn mcp_safety_settings_default_fail_closed_and_are_global_only() {
    let defaults = Settings::default();
    assert!(!defaults.mcp_computer_use_enabled);
    assert!(!defaults.mcp_troubleshooting_enabled);
    assert!(defaults.mcp_require_session_approval);
    assert_eq!(defaults.mcp_human_takeover_cooldown_ms, 5_000);
    assert_eq!(defaults.mcp_max_actions_per_sec, 10);
    assert_eq!(
        defaults.work_shortcut_mode,
        nightjar_desktop_config::config::WorkShortcutMode::Smart
    );

    assert!(DESKTOP_OVERRIDE_KEYS.contains(&"work_shortcut_mode"));
    for key in [
        "mcp_computer_use_enabled",
        "mcp_troubleshooting_enabled",
        "mcp_require_session_approval",
        "mcp_human_takeover_cooldown_ms",
        "mcp_max_actions_per_sec",
    ] {
        assert!(!DESKTOP_OVERRIDE_KEYS.contains(&key), "{key} must stay global-only");
    }

    // Retired keys fold/drop cleanly across main settings and override layers.
    let temp_dir = std::env::temp_dir().join(format!(
        "nightjar_retired_settings_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(
        temp_dir.join("settings.json"),
        r#"{"disable_rumble":true,"rumble_feel":"strong","cursor_shapes":false,"mcp_spectator_virtual_display":false}"#,
    )
    .unwrap();
    let store = nightjar_desktop_config::config::Store::at(temp_dir.clone()).unwrap();
    let migrated = store.settings();
    assert_eq!(
        migrated.rumble_feel,
        nightjar_policy::rumble::RumbleFeel::Off
    );
    let _ = std::fs::remove_dir_all(&temp_dir);

    let ov: nightjar_desktop_config::config::Overrides = serde_json::from_str(
        r#"{"disable_rumble":true,"rumble_feel":"subtle","cursor_shapes":false,"mcp_spectator_virtual_display":false}"#,
    )
    .unwrap();
    let applied = ov.apply(&Settings::default());
    assert_eq!(applied.rumble_feel, nightjar_policy::rumble::RumbleFeel::Off);
    let ov_false: nightjar_desktop_config::config::Overrides =
        serde_json::from_str(r#"{"disable_rumble":false,"rumble_feel":"subtle"}"#).unwrap();
    assert_eq!(
        ov_false.apply(&Settings::default()).rumble_feel,
        nightjar_policy::rumble::RumbleFeel::Subtle
    );
    let ov_reenable: nightjar_desktop_config::config::Overrides =
        serde_json::from_str(r#"{"disable_rumble":false}"#).unwrap();
    let off_base = Settings {
        rumble_feel: nightjar_policy::rumble::RumbleFeel::Off,
        ..Settings::default()
    };
    assert_eq!(
        ov_reenable.apply(&off_base).rumble_feel,
        nightjar_policy::rumble::RumbleFeel::Standard
    );

    assert_eq!(
        defaults.mcp_guard_config(),
        rubylight_native_api::mcp_ipc::AgentGuardConfig::default()
    );

    // Out-of-range JSON values clamp on deserialize and in mcp_guard_config().
    let clamped: Settings = serde_json::from_str(
        r#"{"mcp_human_takeover_cooldown_ms":10,"mcp_max_actions_per_sec":999}"#,
    )
    .unwrap();
    assert_eq!(clamped.mcp_human_takeover_cooldown_ms, 500);
    assert_eq!(clamped.mcp_max_actions_per_sec, 60);
    assert_eq!(clamped.mcp_guard_config().human_takeover_cooldown_ms, 500);
    assert_eq!(clamped.mcp_guard_config().max_actions_per_sec, 60);
}

#[test]
fn trackpad_exclusivity_is_an_opt_in_saved_with_native_gestures() {
    use nightjar_desktop_config::config::{Overrides, SETTINGS_TOGETHER};
    let old: Settings = serde_json::from_str(r#"{"native_touchpad":true}"#).unwrap();
    assert!(old.native_touchpad && !old.exclusive_trackpad);
    let keys = &["native_touchpad", "exclusive_trackpad"][..];
    assert!(SETTINGS_TOGETHER.contains(&keys));
    assert!(keys.iter().all(|key| DESKTOP_OVERRIDE_KEYS.contains(key)));
    let mut game = Overrides::default();
    let mut settings = old.clone();
    settings.exclusive_trackpad = true;
    game.capture(&settings, keys);
    assert_eq!(game.apply(&Settings::default()), settings);
    game.clear(keys);
    assert_eq!(game.apply(&old), old);
}
