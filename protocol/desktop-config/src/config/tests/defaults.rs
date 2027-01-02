//! Unit tests for desktop settings defaults, deserialization and compatibility.

use super::super::*;

#[test]
fn home_is_on_unless_the_file_says_otherwise() {
    assert!(Settings::default().console_home);
    let old: Settings = serde_json::from_str("{\"fps\": 90}").unwrap();
    assert!(
        old.console_home,
        "a settings file from before Home keeps it on"
    );
    let off: Settings = serde_json::from_str("{\"console_home\": false}").unwrap();
    assert!(!off.console_home);
}

#[test]
fn native_scale_defaults_normalizes_and_scales_preserving_aspect() {
    use crate::stream_types::{
        Display, normalize_native_scale, scaled_native_resolution, stream_mode,
    };
    assert_eq!(Settings::default().native_scale, 100);
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.native_scale, 100, "old files default to 100% native");
    assert_eq!(normalize_native_scale(0), 100);
    assert_eq!(normalize_native_scale(150), 100);
    assert_eq!(normalize_native_scale(10), 25);
    assert_eq!(normalize_native_scale(75), 75);
    assert_eq!(normalize_native_scale(50), 50);

    let mbp = Display {
        width: 3024,
        height: 1964,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    assert_eq!(scaled_native_resolution(mbp, 100), (3024, 1964));
    assert_eq!(scaled_native_resolution(mbp, 75), (2268, 1474));
    assert_eq!(scaled_native_resolution(mbp, 50), (1512, 982));
    let uw = Display {
        width: 3440,
        height: 1440,
        refresh_hz: 144.0,
        refresh_reported: true,
    };
    assert_eq!(scaled_native_resolution(uw, 75), (2580, 1080));
    assert_eq!(scaled_native_resolution(uw, 50), (1720, 720));
    // #137: the picker's steps, 67 % being exactly two thirds.
    assert_eq!(crate::stream_types::NATIVE_SCALES, [85, 75, 67, 50]);
    let p1080 = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    assert_eq!(scaled_native_resolution(p1080, 67), (1280, 720));
    assert_eq!(scaled_native_resolution(p1080, 85), (1632, 918));
    assert_eq!(scaled_native_resolution(p1080, 75), (1440, 810));
    assert_eq!(scaled_native_resolution(p1080, 50), (960, 540));
    let k4 = Display {
        width: 3840,
        height: 2160,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    assert_eq!(scaled_native_resolution(k4, 67), (2560, 1440));

    let scaled = Settings {
        native_scale: 75,
        ..Settings::default()
    };
    let (w, h, _, _) = stream_mode(&scaled, uw);
    assert_eq!((w, h), (2580, 1080));
    let fixed = Settings {
        width: 1920,
        height: 1080,
        native_scale: 50,
        ..Settings::default()
    };
    let (w, h, _, _) = stream_mode(&fixed, uw);
    assert_eq!(
        (w, h),
        (1920, 1080),
        "explicit fixed resolution ignores native_scale"
    );

    let mut migrated: Settings = serde_json::from_str(r#"{"native_scale": 0}"#).unwrap();
    migrated.migrate();
    assert_eq!(migrated.native_scale, 100);
    let mut ov = Overrides::default();
    ov.capture(&scaled, &["width", "height", "native_scale"]);
    assert_eq!(ov.apply(&Settings::default()).native_scale, 75);

    let panel_360 = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 360.0,
        refresh_reported: true,
    };
    let (_, _, fps_360, _) = stream_mode(&Settings::default(), panel_360);
    assert_eq!(
        fps_360, 360,
        "display refresh rate above 240 Hz is not clamped down"
    );
    let panel_500 = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 500.0,
        refresh_reported: true,
    };
    let (_, _, fps_500, _) = stream_mode(&Settings::default(), panel_500);
    assert_eq!(
        fps_500, 480,
        "display refresh rate aligns with 480 Hz ceiling"
    );
}

#[test]
fn native_in_a_space_stops_below_a_macbooks_notch() {
    use crate::stream_types::{Display, below_notch, stream_mode};
    let mbp = Display {
        width: 3024,
        height: 1964,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    // Own Space: the 64-row camera inset excludes the gap below the camera.
    let space = below_notch(mbp, 64);
    assert_eq!(
        (space.width, space.height),
        (3024, 1890),
        "the area below the notch"
    );
    assert_eq!(
        space.refresh_hz, 120.0,
        "the refresh rate stays the display's"
    );
    let (w, h, fps, _) = stream_mode(&Settings::default(), space);
    assert_eq!(
        (w, h, fps),
        (3024, 1890, 120),
        "Native streams the window's own size"
    );
    let (w, h, _, _) = stream_mode(
        &Settings {
            native_scale: 50,
            ..Settings::default()
        },
        space,
    );
    assert_eq!(
        (w, h),
        (1512, 946),
        "a Native step scales the area below the notch"
    );
    let fixed = Settings {
        width: 2560,
        height: 1600,
        ..Settings::default()
    };
    assert_eq!(
        stream_mode(&fixed, space).0,
        2560,
        "a chosen size stays as chosen"
    );
    // Borderless covers the notch, and a display without one has nothing to leave out.
    assert_eq!(below_notch(mbp, 74).height, 1890);
    let other = Display { width: 3200, ..mbp };
    assert_eq!(below_notch(other, 64).height, 1900);
    let whole = below_notch(mbp, 0);
    assert_eq!((whole.width, whole.height), (3024, 1964));
    assert_eq!(
        below_notch(mbp, 75).height,
        1888,
        "an odd count keeps the height even, inside the area"
    );
    assert_eq!(
        below_notch(mbp, 1964).height,
        1964,
        "rows that would leave nothing are no notch"
    );
}

#[test]
fn windowed_launcher_defaults_on_macos_and_round_trips() {
    let expected = cfg!(target_os = "macos");
    assert_eq!(Settings::default().windowed_launcher, expected);
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.windowed_launcher, expected);
    for value in [true, false] {
        let json = format!(r#"{{"windowed_launcher":{value}}}"#);
        let parsed: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.windowed_launcher, value);
        let back: Settings =
            serde_json::from_str(&serde_json::to_string(&parsed).unwrap()).unwrap();
        assert_eq!(back.windowed_launcher, value);
    }
}

/// The simple layer's choices are stored beside the settings they write; a file from before them
/// reads as the recommendation, and reading or saving it changes none of the values above.
#[test]
fn the_simple_choices_default_to_the_recommendation_and_read_back() {
    use nightjar_policy::simple_profile::{Hdr, Picture, Smoothness};
    let s = Settings::default();
    assert_eq!(
        (s.simple_smoothness, s.simple_picture, s.simple_hdr),
        (Smoothness::Auto, Picture::Auto, Hdr::Auto)
    );
    let old: Settings =
        serde_json::from_str("{\"frame_pacing\":\"Latency\",\"bitrate_kbps\":40000}").unwrap();
    assert_eq!(
        (old.simple_smoothness, old.simple_picture, old.simple_hdr),
        (Smoothness::Auto, Picture::Auto, Hdr::Auto)
    );
    assert_eq!(
        (old.frame_pacing, old.bitrate_kbps),
        (crate::config::FramePacing::Latency, 40_000),
        "nothing above changed"
    );
    let saved = Settings {
        simple_smoothness: Smoothness::Smoothest,
        simple_picture: Picture::SaveData,
        simple_hdr: Hdr::Off,
        ..Settings::default()
    };
    let json = serde_json::to_string(&saved).unwrap();
    let read: Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(
        (read.simple_smoothness, read.simple_picture, read.simple_hdr),
        (Smoothness::Smoothest, Picture::SaveData, Hdr::Off)
    );
    assert!(
        json.contains("\"simple_smoothness\":\"smoothest\""),
        "{json}"
    );
}

#[test]
fn the_theme_choice_keeps_the_stored_values_of_the_older_choices() {
    // Names, not positions: the file keeps reading after Light was added last.
    for (theme, value) in [
        (Theme::System, "System"),
        (Theme::Dark, "Dark"),
        (Theme::Oled, "Oled"),
        (Theme::Light, "Light"),
    ] {
        assert_eq!(serde_json::to_value(theme).unwrap(), value, "{theme:?}");
        assert_eq!(
            serde_json::from_value::<Theme>(serde_json::Value::String(value.into())).unwrap(),
            theme
        );
    }
    assert_eq!(Theme::ALL.len(), 4);
    assert_eq!(Theme::default(), Theme::Dark);
}

#[test]
fn choosing_nightjars_wait_forgets_the_saved_untrusted_displays() {
    let dir = std::env::temp_dir().join(format!(
        "nightjar-scan-untrusted-clear-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let first = r"\\?\DISPLAY#MON1#5&1&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    let second = r"\\?\DISPLAY#MON2#5&1&0&UID2#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    store
        .save_scan_untrusted(&ScanUntrusted {
            displays: vec![first.into(), second.into()],
        })
        .unwrap();
    // Nightjar's wait forgets the display the user chose it for, and keeps the others.
    store.clear_scan_untrusted(Some(first)).unwrap();
    assert_eq!(
        Store::at(dir.clone()).unwrap().scan_untrusted().displays,
        vec![second.to_owned()]
    );
    // The choice in the main settings forgets them all.
    store.clear_scan_untrusted(None).unwrap();
    assert!(
        Store::at(dir.clone())
            .unwrap()
            .scan_untrusted()
            .displays
            .is_empty()
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_settings_file_from_before_accessibility_loads_with_the_defaults() {
    let old: Settings = serde_json::from_str("{\"fps\": 90}").unwrap();
    assert_eq!(old.ui_zoom, 0, "Auto is the default");
    assert!(!old.high_contrast);
    assert!(old.home_artwork, "Home artwork defaults on");
    assert_eq!(old.reduce_motion, ReduceMotion::System);
    assert_eq!(old.language, Language::System);
    let set: Settings =
        serde_json::from_str("{\"ui_zoom\":150,\"high_contrast\":true,\"home_artwork\":false,\"reduce_motion\":\"Reduce\",\"language\":\"German\"}").unwrap();
    assert_eq!(
        (
            set.ui_zoom,
            set.high_contrast,
            set.home_artwork,
            set.reduce_motion,
            set.language
        ),
        (150, true, false, ReduceMotion::Reduce, Language::German)
    );
}

#[test]
fn a_value_from_a_newer_version_does_not_reset_the_other_settings() {
    let set: Settings = serde_json::from_str(
        "{\"fps\":90,\"reduce_motion\":\"Sometimes\",\"language\":\"Klingon\",\"ui_zoom\":130}",
    )
    .unwrap();
    assert_eq!((set.fps, set.ui_zoom), (90, 130));
    assert_eq!(
        (set.reduce_motion, set.language),
        (ReduceMotion::System, Language::System)
    );
}

#[test]
fn zoom_steps_stay_inside_the_range_and_odd_values_snap() {
    assert_eq!(step_zoom(100, 1), 115);
    assert_eq!(step_zoom(100, -1), 85);
    assert_eq!(step_zoom(150, 1), 200, "150 % is no longer the top");
    assert_eq!(step_zoom(200, 1), 250);
    assert_eq!(step_zoom(300, 1), 400);
    assert_eq!(step_zoom(400, 1), 400, "the top step stays");
    assert_eq!(step_zoom(250, -1), 200);
    assert_eq!(nearest_zoom(230), 250);
    assert_eq!(nearest_zoom(170), 150);
    assert_eq!(step_zoom(85, -1), 85, "the bottom step stays");
    assert_eq!(nearest_zoom(0), 0, "Auto stays Auto");
    assert_eq!(nearest_zoom(9999), 400);
    assert_eq!(nearest_zoom(120), 115);
    assert_eq!(step_zoom(120, 1), 130);
    let set: Settings = serde_json::from_str("{\"ui_zoom\":250}").unwrap();
    assert_eq!(
        nearest_zoom(set.ui_zoom),
        250,
        "a stored 250 % loads as it is"
    );
}

#[test]
fn webos_requires_an_explicit_phase_lock_choice_after_upgrade() {
    let dir = std::env::temp_dir().join(format!("nightjar-tv-phase-{}", std::process::id()));
    let store = Store::at(dir.clone()).unwrap();
    assert!(!store.webos_settings().phase_lock);
    assert!(store.settings().phase_lock);
    for source in [
        r#"{"settings_version":7,"phase_lock":true}"#,
        r#"{"settings_version":7,"phase_lock":false}"#,
        r#"{"settings_version":8}"#,
    ] {
        std::fs::write(dir.join("settings.json"), source).unwrap();
        let mut settings = store.webos_settings();
        assert!(!settings.phase_lock);
        for enabled in [false, true, false] {
            settings.phase_lock = enabled;
            store.save_settings(&settings).unwrap();
            store.finish_saves().unwrap();
            assert_eq!(store.webos_settings().phase_lock, enabled);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_old_default_zoom_moves_to_auto_once() {
    let dir = std::env::temp_dir().join(format!("nightjar-zoom-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"ui_zoom":100}"#).unwrap();
    let mut old = store.settings();
    assert_eq!(old.ui_zoom, 0, "the old default 100 % becomes Auto");
    assert_eq!(old.settings_version, 8);
    old.ui_zoom = 100;
    store.save_settings(&old).unwrap();
    assert_eq!(
        store.settings().ui_zoom,
        100,
        "a 100 % chosen after the migration is kept"
    );

    std::fs::write(dir.join("settings.json"), r#"{"ui_zoom":150}"#).unwrap();
    assert_eq!(store.settings().ui_zoom, 150, "other stored sizes stay");

    std::fs::write(
        dir.join("settings.json"),
        r#"{"ui_zoom":100,"ui_zoom_auto_migrated":true}"#,
    )
    .unwrap();
    assert_eq!(
        store.settings().ui_zoom,
        100,
        "a previously migrated 100 % choice stays"
    );

    assert_eq!(Settings::default().ui_zoom, 0, "new installs start on Auto");
    assert_eq!(
        Settings::default().settings_version,
        8,
        "and do not migrate their choice later"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_old_default_captured_mouse_mode_moves_to_automatic_once() {
    let dir = std::env::temp_dir().join(format!(
        "nightjar-mouse-mode-migrate-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    std::fs::write(
        dir.join("settings.json"),
        r#"{"settings_version":1,"mouse_mode":"Capture"}"#,
    )
    .unwrap();
    let mut old = store.settings();
    assert_eq!(
        old.mouse_mode,
        MouseMode::Automatic,
        "the old default Captured becomes Automatic"
    );
    assert_eq!(old.settings_version, 8);
    old.mouse_mode = MouseMode::Capture;
    store.save_settings(&old).unwrap();
    assert_eq!(
        store.settings().mouse_mode,
        MouseMode::Capture,
        "a Capture chosen after migration is kept"
    );

    std::fs::write(
        dir.join("settings.json"),
        r#"{"settings_version":1,"mouse_mode":"Absolute"}"#,
    )
    .unwrap();
    assert_eq!(
        store.settings().mouse_mode,
        MouseMode::Absolute,
        "Desktop pointer stays"
    );

    assert_eq!(
        Settings::default().mouse_mode,
        MouseMode::Automatic,
        "new installs start on Automatic"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_old_default_hide_connection_warnings_moves_to_on_once() {
    let dir = std::env::temp_dir().join(format!(
        "nightjar-hide-warnings-migrate-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    std::fs::write(
        dir.join("settings.json"),
        r#"{"settings_version":2,"hide_connection_warnings":false}"#,
    )
    .unwrap();
    let mut old = store.settings();
    assert!(
        old.hide_connection_warnings,
        "the old default false becomes true once on upgrade"
    );
    assert_eq!(old.settings_version, 8);
    old.hide_connection_warnings = false;
    store.save_settings(&old).unwrap();
    assert!(
        !store.settings().hide_connection_warnings,
        "opting back into warnings after migration is kept"
    );

    assert!(
        Settings::default().hide_connection_warnings,
        "new installs hide automatic stream warnings by default"
    );
    assert_eq!(Settings::default().settings_version, 8);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Balanced is the default on Windows, Low latency elsewhere. On Windows a saved Low latency
/// stays, and only one that nothing explains is asked about.
#[test]
fn a_saved_lowest_latency_stays_and_is_asked_about_once_unless_it_was_chosen() {
    use crate::config::FramePacing;
    let asks = cfg!(windows);
    let new = Settings::default();
    assert_eq!(
        new.frame_pacing,
        if asks {
            FramePacing::Balanced
        } else {
            FramePacing::Latency
        }
    );
    assert!(!new.balanced_pacing_notice, "a new install is never asked");

    let dir = std::env::temp_dir().join(format!("nightjar-pacing-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let load = |json: &str| {
        std::fs::write(dir.join("settings.json"), json).unwrap();
        let settings = store.settings();
        assert_eq!(settings.settings_version, 8, "{json}");
        (settings.frame_pacing, settings.balanced_pacing_notice)
    };
    let latency = FramePacing::Latency;
    for (json, wanted) in [
        // Never saved: the new default.
        (
            r#"{"settings_version":3,"fps":90}"#,
            (new.frame_pacing, false),
        ),
        // The old default or a choice, which the file can't tell.
        (
            r#"{"settings_version":3,"frame_pacing":"Latency"}"#,
            (latency, asks),
        ),
        (
            r#"{"settings_version":3,"frame_pacing":"Latency","vsync":true,"simple_smoothness":"auto"}"#,
            (latency, asks),
        ),
        (r#"{"frame_pacing":"Latency"}"#, (latency, asks)),
        // Chosen: Low delay, V-Sync off, or picked by hand after another smoothness.
        (
            r#"{"settings_version":3,"frame_pacing":"Latency","simple_smoothness":"lowest-delay"}"#,
            (latency, false),
        ),
        (
            r#"{"settings_version":3,"frame_pacing":"Latency","vsync":false}"#,
            (latency, false),
        ),
        (
            r#"{"settings_version":3,"frame_pacing":"Latency","simple_smoothness":"smoothest"}"#,
            (latency, false),
        ),
        (
            r#"{"settings_version":3,"frame_pacing":"Smoothness"}"#,
            (FramePacing::Smoothness, false),
        ),
        // Chosen in this version, where Low latency is no default.
        (
            r#"{"settings_version":4,"frame_pacing":"Latency"}"#,
            (latency, false),
        ),
    ] {
        assert_eq!(load(json), wanted, "{json}");
    }

    // Unanswered it stays, over a save and a start; answered it never comes back.
    assert_eq!(
        load(r#"{"settings_version":3,"frame_pacing":"Latency"}"#),
        (latency, asks)
    );
    let mut settings = store.settings();
    store.save_settings(&settings).unwrap();
    assert_eq!(store.settings().balanced_pacing_notice, asks);
    settings.balanced_pacing_notice = false;
    store.save_settings(&settings).unwrap();
    let kept = store.settings();
    assert_eq!(
        (kept.frame_pacing, kept.balanced_pacing_notice),
        (latency, false)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 8.0.0 to 8.0.2 had Keep Wi-Fi awake on by default and saved it with all settings.
#[test]
fn keep_wifi_awake_goes_off_once_unless_it_was_chosen_before_it_was_the_default() {
    use crate::config::backup::{Contents, apply_pending, collect};
    let folder = |name: &str| {
        let dir = std::env::temp_dir().join(format!("nightjar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.clone(), Store::at(dir).unwrap())
    };
    assert!(!Settings::default().wifi_keepawake, "a new install");

    let (dir, store) = folder("wifi-awake");
    let load = |json: &str| {
        std::fs::write(dir.join("settings.json"), json).unwrap();
        store.settings().wifi_keepawake
    };
    for (json, wanted) in [
        // Before 7.9.6, which brought the setting.
        (r#"{"settings_version":2,"fps":90}"#, false),
        // 7.9.6 and 7.9.7 had it off: this one was chosen.
        (r#"{"settings_version":2,"wifi_keepawake":true}"#, true),
        (r#"{"settings_version":2,"wifi_keepawake":false}"#, false),
        // 8.0.0 and 8.0.1, then 8.0.2.
        (r#"{"settings_version":3,"wifi_keepawake":true}"#, false),
        (r#"{"settings_version":4,"wifi_keepawake":true}"#, false),
        (r#"{"settings_version":4,"wifi_keepawake":false}"#, false),
    ] {
        assert_eq!(load(json), wanted, "{json}");
    }

    // Turned on again, it stays on over every later start.
    let of_802 = r#"{"settings_version":4,"wifi_keepawake":true}"#;
    assert!(!load(of_802));
    let mut settings = store.settings();
    settings.wifi_keepawake = true;
    store.save_settings(&settings).unwrap();
    for _ in 0..2 {
        settings = store.settings();
        assert!(settings.wifi_keepawake);
        store.save_settings(&settings).unwrap();
    }

    // A backup counts as the version that made it: one of 8.0.2 goes off, one with the choice stays.
    let (old, _) = folder("wifi-awake-backup");
    for (json, wanted) in [
        (of_802, false),
        (r#"{"settings_version":5,"wifi_keepawake":true}"#, true),
    ] {
        std::fs::write(old.join("settings.json"), json).unwrap();
        let backup = collect(&old, false, "8.0.2", 1).unwrap();
        let contents = Contents::parse(&backup, |_| true).unwrap();
        contents.stage(&dir, false).unwrap();
        assert!(apply_pending(&dir).unwrap());
        assert_eq!(store.settings().wifi_keepawake, wanted, "{json}");
    }

    // What one PC was given is a choice of its own.
    let host: HostRecord =
        serde_json::from_str(r#"{"address":"pc.local","settings":{"wifi_keepawake":true}}"#)
            .unwrap();
    assert!(host.settings(&Settings::default()).wifi_keepawake);
    for dir in [dir, old] {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn retired_debug_keys_are_ignored_in_settings_and_dropped_from_overrides() {
    let parsed: Settings = serde_json::from_str(
        r#"{"software_slices": true, "pyrowave_async_compute": true, "link_probe": true, "early_decode": true, "sops": false, "decode_queue_frames": 5, "tell_host_wireless": false, "steamos_dock_vrr_recovery": true, "fps": 120}"#,
    )
    .unwrap();
    assert_eq!(parsed.fps, 120);
    let saved = serde_json::to_value(&parsed).unwrap();
    for key in [
        "software_slices",
        "pyrowave_async_compute",
        "link_probe",
        "early_decode",
        "sops",
        "decode_queue_frames",
        "tell_host_wireless",
        "steamos_dock_vrr_recovery",
    ] {
        assert!(saved.get(key).is_none(), "{key} must not be serialized");
    }

    let overrides: Overrides = serde_json::from_str(
        r#"{"software_slices": true, "pyrowave_async_compute": true, "link_probe": true, "early_decode": true, "sops": false, "fps": 90}"#,
    )
    .unwrap();
    assert!(!overrides.has(&["software_slices", "pyrowave_async_compute", "link_probe"]));
    assert_eq!(overrides.apply(&Settings::default()).fps, 90);
}

#[test]
fn retired_beam_race_fields_are_ignored_on_load_and_omitted_on_save() {
    let settings: Settings =
        serde_json::from_str(r#"{"beam_race": true, "beam_race_margin_ms": 2, "fps": 120}"#)
            .unwrap();
    assert_eq!(settings.fps, 120);
    let saved = serde_json::to_value(&settings).unwrap();
    assert!(saved.get("beam_race").is_none());
    assert!(saved.get("beam_race_margin_ms").is_none());

    let overrides: Overrides =
        serde_json::from_str(r#"{"beam_race": true, "beam_race_margin_ms": 2, "fps": 90}"#)
            .unwrap();
    assert!(!overrides.has(&["beam_race", "beam_race_margin_ms"]));
    assert_eq!(overrides.apply(&Settings::default()).fps, 90);
}

#[test]
fn pyrowave_decoder_uses_the_platform_default_and_reads_from_the_file() {
    let default = if cfg!(all(target_os = "macos", not(target_arch = "aarch64"))) {
        PyroWaveDecoder::Cpu
    } else {
        PyroWaveDecoder::Gpu
    };
    assert_eq!(Settings::default().pyrowave_decoder, default);
    let old: Settings = serde_json::from_str("{\"fps\": 90}").unwrap();
    assert_eq!(
        old.pyrowave_decoder, default,
        "an older file gets the default"
    );
    let cpu: Settings = serde_json::from_str("{\"pyrowave_decoder\": \"Cpu\"}").unwrap();
    assert_eq!(
        cpu.pyrowave_decoder,
        PyroWaveDecoder::Cpu,
        "a saved CPU choice stays"
    );
    let gpu: Settings = serde_json::from_str("{\"pyrowave_decoder\": \"Gpu\"}").unwrap();
    assert_eq!(gpu.pyrowave_decoder, PyroWaveDecoder::Gpu);
    let mut overrides = Overrides::default();
    overrides
        .0
        .insert("pyrowave_decoder".into(), serde_json::json!("Gpu"));
    assert_eq!(
        overrides.apply(&Settings::default()).pyrowave_decoder,
        PyroWaveDecoder::Gpu
    );
}

#[test]
fn a_mac_with_apple_silicon_moves_pyrowave_to_the_gpu_once() {
    let dir = std::env::temp_dir().join(format!("nightjar-mac-pyrowave-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let load = |json: &str| {
        std::fs::write(dir.join("settings.json"), json).unwrap();
        store.settings().pyrowave_decoder
    };
    let moved = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        PyroWaveDecoder::Gpu
    } else {
        PyroWaveDecoder::Cpu
    };
    // 8.1.2 saved its default with every other setting.
    assert_eq!(
        load(r#"{"settings_version":5,"pyrowave_decoder":"Cpu"}"#),
        moved
    );
    assert_eq!(
        load(r#"{"settings_version":5,"pyrowave_decoder":"Gpu"}"#),
        PyroWaveDecoder::Gpu
    );
    // Chosen again, the CPU stays over every later start.
    let mut settings = store.settings();
    settings.pyrowave_decoder = PyroWaveDecoder::Cpu;
    store.save_settings(&settings).unwrap();
    for _ in 0..2 {
        settings = store.settings();
        assert_eq!(settings.pyrowave_decoder, PyroWaveDecoder::Cpu);
        store.save_settings(&settings).unwrap();
    }
    // What one PC was given is a choice of its own.
    let host: HostRecord =
        serde_json::from_str(r#"{"address":"pc.local","settings":{"pyrowave_decoder":"Cpu"}}"#)
            .unwrap();
    assert_eq!(
        host.settings(&Settings::default()).pyrowave_decoder,
        PyroWaveDecoder::Cpu
    );
    let _ = std::fs::remove_dir_all(&dir);

    // The rule itself, on every platform's tests.
    for (saved, wanted) in [("Cpu", "Gpu"), ("Gpu", "Gpu")] {
        let mut values = serde_json::Map::new();
        values.insert("pyrowave_decoder".into(), saved.into());
        super::super::migrate::pyrowave_on_the_gpu(&mut values);
        assert_eq!(values["pyrowave_decoder"], wanted);
    }
    let mut none = serde_json::Map::new();
    super::super::migrate::pyrowave_on_the_gpu(&mut none);
    assert!(none.is_empty(), "no decoder saved, the default counts");
}

#[test]
fn yuv444_and_sdr10_default_off_and_ask_for_the_gpu_renderer() {
    let old: Settings = serde_json::from_str("{\"fps\": 90}").unwrap();
    assert!(
        !old.prefer_yuv444 && !old.sdr_10bit,
        "an older file gets them off"
    );
    assert!(!Settings::default().needs_gpu());
    let on: Settings = serde_json::from_str("{\"prefer_yuv444\": true}").unwrap();
    assert!(
        on.needs_gpu(),
        "Linux draws 4:4:4 pictures with the plane pass"
    );
    let on: Settings = serde_json::from_str("{\"sdr_10bit\": true}").unwrap();
    assert!(on.needs_gpu(), "and software 10-bit pictures too");
    // A game or PC that turns one on starts Nightjar with the GPU renderer as well.
    let mut overrides = Overrides::default();
    assert!(!overrides.needs_gpu());
    overrides
        .0
        .insert("sdr_10bit".into(), serde_json::json!(true));
    assert!(overrides.needs_gpu());
}

#[test]
fn hdr_brightness_is_the_pcs_by_default_and_a_pc_can_follow_the_desktop() {
    assert!(
        !Settings::default().hdr_desktop_brightness,
        "absolute: what HDR10 means and direct scanout needs"
    );
    let old: Settings = serde_json::from_str("{\"hdr\": true}").unwrap();
    assert!(
        !old.hdr_desktop_brightness,
        "an older file gets the default"
    );
    let on: Settings = serde_json::from_str("{\"hdr_desktop_brightness\": true}").unwrap();
    assert!(on.hdr_desktop_brightness);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(
        saved["hdr_desktop_brightness"],
        serde_json::json!(true),
        "saved under its own key"
    );
    let mut overrides = Overrides::default();
    overrides
        .0
        .insert("hdr_desktop_brightness".into(), serde_json::json!(true));
    assert!(
        overrides.apply(&Settings::default()).hdr_desktop_brightness,
        "a PC's own setting"
    );
    assert!(!overrides.needs_gpu(), "the renderer HDR takes is enough");
}

#[test]
fn motion_cover_is_off_by_default_and_a_pc_may_have_its_own() {
    assert!(!Settings::default().motion_cover);
    let old: Settings = serde_json::from_str("{\"frame_warp\": true}").unwrap();
    assert!(!old.motion_cover, "an older file gets the default");
    let on: Settings = serde_json::from_str("{\"motion_cover\": true}").unwrap();
    assert!(on.motion_cover && !on.frame_warp);
    let mut overrides = Overrides::default();
    overrides
        .0
        .insert("motion_cover".into(), serde_json::json!(true));
    assert!(overrides.apply(&Settings::default()).motion_cover);
}

#[test]
fn frame_generation_is_off_by_default_and_a_game_may_have_its_own() {
    assert!(!Settings::default().frame_generation.on());
    let old: Settings = serde_json::from_str("{\"frame_warp\": true}").unwrap();
    assert!(!old.frame_generation.on(), "an older file gets the default");
    let mut overrides = Overrides::default();
    overrides
        .0
        .insert("frame_generation".into(), serde_json::json!("own"));
    let on = overrides.apply(&Settings::default());
    assert_eq!(on.frame_generation, FrameGeneration::Own);
    assert!(!on.frame_warp && !on.motion_cover);
    assert_eq!(
        on.gpu_need(),
        None,
        "a stream runs without it, never refused"
    );
}

#[test]
fn frame_generation_is_stored_by_name_as_on_android() {
    for (each, name) in [
        (FrameGeneration::Off, "off"),
        (FrameGeneration::Automatic, "automatic"),
        (FrameGeneration::Own, "own"),
        (FrameGeneration::Chip, "chip"),
    ] {
        assert_eq!(serde_json::to_value(each).unwrap(), name);
        assert_eq!(
            serde_json::from_value::<FrameGeneration>(name.into()).unwrap(),
            each
        );
    }
    let later: FrameGeneration = serde_json::from_value("something newer".into()).unwrap();
    assert_eq!(later, FrameGeneration::Off);
}

#[test]
fn frame_generation_rests_with_the_lowest_delay_pacings_until_the_player_switches() {
    let mut settings = Settings {
        frame_generation: FrameGeneration::Automatic,
        ..Settings::default()
    };
    for pacing in [FramePacing::Ultra, FramePacing::Latency] {
        (settings.frame_pacing, settings.vsync) = (pacing, false);
        assert!(settings.frame_generation_rests(false));
        assert!(
            !settings.frame_generation_rests(true),
            "the pacing is not in charge"
        );
        let off = Settings {
            frame_generation: FrameGeneration::Off,
            ..settings.clone()
        };
        assert!(!off.frame_generation_rests(false));
        settings.pace_for_frame_generation();
        assert!(!settings.frame_generation_rests(false) && settings.vsync);
        assert_eq!(settings.frame_pacing, FramePacing::Balanced);
    }
}

#[test]
fn frame_warp_is_off_by_default_and_saved_under_its_own_key() {
    assert!(
        !Settings::default().frame_warp,
        "off until the player turns it on"
    );
    let old: Settings = serde_json::from_str("{\"upscale_sharpness\": 70}").unwrap();
    assert!(!old.frame_warp, "an older file gets the default");
    let on: Settings = serde_json::from_str("{\"frame_warp\": true}").unwrap();
    assert!(on.frame_warp);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(
        saved["frame_warp"],
        serde_json::json!(true),
        "saved under its own key"
    );
    let again: Settings = serde_json::from_value(saved).unwrap();
    assert_eq!(again, on, "it round-trips");
    let mut overrides = Overrides::default();
    overrides
        .0
        .insert("frame_warp".into(), serde_json::json!(true));
    assert!(
        overrides.apply(&Settings::default()).frame_warp,
        "a PC's or game's own setting"
    );
    assert!(!overrides.needs_gpu(), "every renderer draws it");
}

#[test]
fn the_renderer_choice_defaults_to_auto_and_reads_from_the_file() {
    assert_eq!(Settings::default().renderer, Renderer::Auto);
    let old: Settings = serde_json::from_str("{\"fps\": 90}").unwrap();
    assert_eq!(
        old.renderer,
        Renderer::Auto,
        "an older file gets the default"
    );
    for choice in Renderer::ALL {
        let saved = serde_json::to_string(&Settings {
            renderer: choice,
            ..Settings::default()
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<Settings>(&saved).unwrap().renderer,
            choice
        );
    }
    let gpu: Settings = serde_json::from_str("{\"renderer\": \"Gpu\"}").unwrap();
    assert_eq!(gpu.renderer, Renderer::Gpu);
    let opengl: Settings = serde_json::from_str("{\"renderer\": \"OpenGl\"}").unwrap();
    assert_eq!(opengl.renderer, Renderer::OpenGl);
}

#[test]
fn the_gpu_need_names_hdr_only_when_nothing_else_needs_the_renderer() {
    assert_eq!(Settings::default().gpu_need(), None);
    let mut settings = Settings {
        hdr: true,
        ..Settings::default()
    };
    assert_eq!(settings.gpu_need(), Some("HDR"));
    settings.upscaling = Upscaling::Fsr1;
    assert_eq!(
        settings.gpu_need(),
        Some("upscaling"),
        "a stream that needs the renderer even in SDR"
    );
    settings.codec = CodecPreference::PyroWave;
    assert_eq!(settings.gpu_need(), Some("PyroWave"));
}

#[test]
fn a_stored_temporal_upscaling_reads_as_sgsr1_everywhere() {
    // The Temporal (SGSR 2) choice is gone: the settings file and every PC, game and profile layer read it as SGSR 1.
    let old: Settings = serde_json::from_str(r#"{"upscaling": "Sgsr2"}"#).unwrap();
    assert_eq!(old.upscaling, Upscaling::Sgsr1);
    assert!(
        old.upscaling.is_shader(),
        "the sharpness row and the shader path"
    );
    for kept in ["Bilinear", "Fsr1", "Sgsr1", "Ai", "MetalFx"] {
        let s: Settings = serde_json::from_str(&format!(r#"{{"upscaling": "{kept}"}}"#)).unwrap();
        assert_eq!(
            serde_json::to_string(&s.upscaling).unwrap(),
            format!("\"{kept}\"")
        );
    }
    let layer: Overrides = serde_json::from_str(r#"{"upscaling": "Sgsr2"}"#).unwrap();
    assert_eq!(
        layer.apply(&Settings::default()).upscaling,
        Upscaling::Sgsr1
    );
    let saved = serde_json::to_string(&old).unwrap();
    assert!(saved.contains("\"upscaling\":\"Sgsr1\""), "{saved}");
}

#[test]
fn files_round_trip() {
    let dir = std::env::temp_dir().join(format!("nightjar-config-{}", std::process::id()));
    let store = Store::at(dir.clone()).unwrap();
    assert_eq!(store.settings(), Settings::default());
    let settings = Settings {
        fps: 120,
        codec: CodecPreference::Av1,
        ..Default::default()
    };
    store.save_settings(&settings).unwrap();
    assert_eq!(store.settings(), settings);
    let mut profiles = Profiles::default();
    let id = profiles
        .create(
            "Travel",
            serde_json::from_str(r#"{"fps":60,"hdr":false}"#).unwrap(),
        )
        .unwrap();
    profiles.active = Some(id);
    store.save_profiles(&profiles).unwrap();
    assert_eq!(store.profiles(), profiles);
    let mut shortcuts = crate::shortcuts::Shortcuts::default();
    crate::shortcuts::save(&mut shortcuts, None, "Task manager", "CTRL + SHIFT + ESC").unwrap();
    store.save_shortcuts(&shortcuts).unwrap();
    assert_eq!(store.shortcuts(), shortcuts);
    // Stream hotkeys hold across a restart.
    assert!(store.hotkeys().is_empty());
    let hotkeys = BTreeMap::from([
        ("quit".to_string(), "CTRL+F9".to_string()),
        ("overlay".into(), "off".into()),
    ]);
    store.save_hotkeys(&hotkeys).unwrap();
    assert_eq!(store.hotkeys(), hotkeys);
    let mapping = crate::gamepad_types::Mapping {
        name: "Test pad".into(),
        deadzone: 12,
        ..Default::default()
    };
    let mut mappings = BTreeMap::from([("usb:1234:0001".into(), mapping)]);
    store.save_controller_mappings(&mappings).unwrap();
    assert_eq!(store.controller_mappings(), mappings);
    mappings.get_mut("usb:1234:0001").unwrap().axes[0] = -128;
    store.save_controller_mappings(&mappings).unwrap();
    assert!(store.controller_mappings().is_empty());
    let mut hosts = vec![HostRecord {
        unique_id: "ABC".into(),
        name: "Desk".into(),
        address: "10.0.0.2".into(),
        http_port: 47989,
        server_certificate: Some("PEM".into()),
        ..Default::default()
    }];
    hosts[0].save_app_settings(
        "game-a",
        1,
        serde_json::from_str(r#"{"mouse_mode":"Absolute"}"#).unwrap(),
    );
    store.save_hosts(&hosts).unwrap();
    assert_eq!(store.hosts(), hosts);
    // A settings file from an older version keeps the new fields' defaults.
    std::fs::write(dir.join("settings.json"), r#"{"fps": 90}"#).unwrap();
    assert_eq!(store.settings().fps, 90);
    assert_eq!(store.settings().settings_version, 8);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn host_settings_inherit_until_overridden() {
    let mut host: HostRecord = serde_json::from_str(r#"{"address":"pc.local"}"#).unwrap();
    let mut global = Settings {
        fps: 120,
        ..Default::default()
    };
    assert_eq!(host.settings(&global).fps, 120);
    host.settings = Some(serde_json::from_str(r#"{"fps":60,"microphone":true}"#).unwrap());
    global.fps = 144;
    let saved: HostRecord = serde_json::from_str(&serde_json::to_string(&host).unwrap()).unwrap();
    assert_eq!(saved.settings(&global).fps, 60);
    assert!(saved.settings(&global).microphone);
    host.settings = None;
    assert_eq!(host.settings(&global).fps, 144);
}

#[test]
fn a_pcs_own_settings_count_each_game_once_and_clear_to_the_layers_below() {
    // As 4.1.0 wrote it: Frame rate pinned for the PC, one game with a UUID (saved under both
    // keys) and one without.
    let mut host: HostRecord = serde_json::from_value(serde_json::json!({
        "address": "pc.local",
        "settings": { "fps": 120 },
        "app_settings": { "uuid:a": { "hdr": true }, "id:1": { "hdr": true }, "id:2": { "fps": 30 } },
    })).unwrap();
    assert_eq!(host.own_settings(), (true, 2));
    host.clear_own_settings();
    assert_eq!(host.own_settings(), (false, 0));
    let main = Settings {
        fps: 60,
        ..Default::default()
    };
    assert_eq!(host.settings(&main).fps, 60);
    assert!(host.app_settings("a", 1).is_none());

    let untouched: HostRecord =
        serde_json::from_str(r#"{"address":"pc.local","settings":{}}"#).unwrap();
    assert_eq!(untouched.own_settings(), (false, 0));
}

#[test]
fn a_games_controller_remaps_are_kept_beside_its_settings() {
    use crate::controller_layers::{ControlLayer, ScopeMaps};
    use nightjar_policy::controller::map_layers::Target;
    const KEY: &str = "usb:1532:0717";
    let paddle = |target| -> ScopeMaps {
        let mut layer = ControlLayer::default();
        layer.set_name("Pad");
        layer.set_button(16, target);
        BTreeMap::from([(KEY.to_owned(), layer)])
    };
    let mut host: HostRecord = serde_json::from_str(r#"{"address":"pc.local"}"#).unwrap();
    assert!(host.mapping_layers("a", 1).is_empty());
    host.save_pc_maps(paddle(Some(Target::To(0x1000))));
    host.save_game_maps("a", 1, paddle(Some(Target::Own)));
    host.save_game_maps("", 2, paddle(Some(Target::To(0))));
    assert_eq!(host.own_settings(), (true, 2));

    let host: HostRecord = serde_json::from_value(serde_json::to_value(&host).unwrap()).unwrap();
    let mut launch = host.clone();
    assert!(std::sync::Arc::ptr_eq(
        &host.controller_maps,
        &launch.controller_maps
    ));
    launch.save_game_maps("a", 1, ScopeMaps::new());
    assert!(launch.game_maps("a", 1).is_none());
    assert!(host.game_maps("a", 1).is_some());
    let paddle1 = |uuid: &str, id| host.mapping_layers(uuid, id).resolve(KEY, None).buttons[16];
    assert_eq!(paddle1("a", 1), None, "Default button in the game");
    assert_eq!(
        paddle1("", 1),
        None,
        "found by its number where the UUID is not known"
    );
    assert_eq!(
        paddle1("b", 1),
        Some(0x1000),
        "a number used again for another game"
    );
    assert_eq!(paddle1("", 2), Some(0));
    assert_eq!(paddle1("", 0), Some(0x1000), "the PC's");

    // "Resume" and "Running Game" play the game the PC runs; every other tile plays its own.
    use nightjar_policy::http::{App, AppControl, ServerInfo};
    let tile = |uuid: &str, id, control| App {
        name: "Tile".into(),
        id,
        hdr_supported: false,
        uuid: uuid.into(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control,
        monitor_resume: false,
    };
    let runs = |uuid: &str, id| ServerInfo::synthetic(true, id, uuid, false, false, false, None);
    let plays = |app: &App, info: Option<&ServerInfo>| {
        host.stream_layers(app, info).resolve(KEY, None).buttons[16]
    };
    for control in [AppControl::Resume, AppControl::RunningGame] {
        let resume = tile("", 2, control);
        assert_eq!(plays(&resume, Some(&runs("a", 1))), None, "{control:?}");
        assert_eq!(plays(&resume, Some(&runs("b", 1))), Some(0x1000));
        assert_eq!(plays(&resume, Some(&runs("", 0))), Some(0));
        assert_eq!(plays(&resume, None), Some(0));
    }
    for control in [AppControl::None, AppControl::Input, AppControl::Monitor] {
        let own = tile("", 2, control);
        assert_eq!(plays(&own, Some(&runs("a", 1))), Some(0), "{control:?}");
    }
    let shortcut = tile("", 2, AppControl::None);
    assert_eq!(plays(&shortcut, Some(&runs("a", 2))), None, "known UUID");
    assert_eq!(
        plays(&shortcut, Some(&runs("b", 2))),
        Some(0x1000),
        "reused ID"
    );
    assert_eq!(plays(&shortcut, Some(&runs("", 2))), Some(0), "ID only");
    let monitor = App {
        monitor_resume: true,
        ..tile("", 2, AppControl::Resume)
    };
    assert_eq!(plays(&monitor, Some(&runs("a", 1))), Some(0));

    // Nothing set any more leaves nothing behind, a controller's name neither.
    let mut cleared = host.clone();
    cleared.save_game_maps("a", 1, paddle(None));
    assert_eq!(cleared.own_settings(), (true, 1));
    cleared.clear_own_settings();
    assert_eq!(cleared.own_settings(), (false, 0));
    assert!(cleared.controller_maps.is_empty());
}

#[test]
fn unreadable_controller_remaps_cost_neither_the_pc_nor_the_others() {
    let maps = |maps: serde_json::Value| -> HostRecord {
        serde_json::from_value(serde_json::json!({"address": "pc.local", "controller_maps": maps}))
            .unwrap()
    };
    for bad in [
        serde_json::json!(null),
        serde_json::json!([1]),
        serde_json::json!("x"),
    ] {
        assert!(maps(bad).controller_maps.is_empty());
    }
    let host = maps(serde_json::json!({
        "pc": 3,
        "id:1": {"usb:1:2": [], "usb:1:3": {"b16": 1, "later": {"x": 1}}},
    }));
    let kept = serde_json::json!({"id:1": {"usb:1:3": {"b16": 1, "later": {"x": 1}}}});
    assert_eq!(serde_json::to_value(&host.controller_maps).unwrap(), kept);
}

#[test]
fn a_setting_names_the_layer_it_comes_from() {
    let profile = Profile::new(
        1,
        "Travel",
        serde_json::from_str(r#"{"bitrate_kbps":5000}"#).unwrap(),
    );
    let pc: Overrides = serde_json::from_str(r#"{"fps":120,"bitrate_kbps":9000}"#).unwrap();
    let game: Overrides = serde_json::from_str(r#"{"hdr":true}"#).unwrap();
    assert_eq!(
        source(&["fps"], Some(&profile), Some(&pc), Some(&game)),
        Source::Pc
    );
    assert_eq!(
        source(&["bitrate_kbps"], Some(&profile), None, Some(&game)),
        Source::Profile("Travel".into())
    );
    assert_eq!(
        source(&["hdr"], Some(&profile), Some(&pc), Some(&game)),
        Source::Game
    );
    assert_eq!(
        source(&["width", "height"], Some(&profile), Some(&pc), Some(&game)),
        Source::Main
    );
    assert_eq!(source(&["fps"], None, None, None), Source::Main);
}

#[test]
fn a_pc_alias_round_trips_and_an_old_file_has_none() {
    let old: HostRecord =
        serde_json::from_str(r#"{"address":"pc.local","name":"DESKTOP-1"}"#).unwrap();
    assert_eq!(old.alias, None);
    let mut host = old;
    host.set_alias("  Living room  ");
    assert_eq!(host.alias.as_deref(), Some("Living room"));
    let saved: HostRecord = serde_json::from_str(&serde_json::to_string(&host).unwrap()).unwrap();
    assert_eq!(saved.alias.as_deref(), Some("Living room"));
    assert_eq!(saved.name, "DESKTOP-1", "the PC's own name is untouched");
    host.set_alias(&"x".repeat(60));
    assert_eq!(
        host.alias.as_ref().map(|a| a.chars().count()),
        Some(ALIAS_MAX_CHARS)
    );
    host.set_alias("   ");
    assert_eq!(host.alias, None, "an empty name restores the PC's own");
}

#[test]
fn partial_profiles_and_game_overrides_follow_their_layers() {
    let mut global = Settings {
        fps: 120,
        microphone: true,
        ..Default::default()
    };
    let mut profiles = Profiles::default();
    let id = profiles
        .create(
            " Home ",
            serde_json::from_str(r#"{"codec":"Av1","fps":90}"#).unwrap(),
        )
        .unwrap();
    profiles.active = Some(id);
    assert!(profiles.create("HOME", Overrides::default()).is_err());
    let mut host = HostRecord {
        settings: Some(serde_json::from_str(r#"{"fps":60}"#).unwrap()),
        ..Default::default()
    };
    host.save_app_settings(
        "game-a",
        1,
        serde_json::from_str(r#"{"hdr":true,"microphone":false}"#).unwrap(),
    );
    global.upscale_sharpness = 80;
    let base = host.settings(&profiles.settings(&global, crate::network_types::Kind::Other));
    let game = host.app_settings("game-a", 1).unwrap().apply(&base);
    assert_eq!(game.fps, 60);
    assert_eq!(game.codec, CodecPreference::Av1);
    assert_eq!(game.upscale_sharpness, 80);
    assert!(game.hdr);
    assert!(!game.microphone);
    assert!(host.app_settings("game-b", 1).is_none());
    assert!(host.app_settings("game-a", 7).is_some());
    assert!(host.app_settings("", 1).is_some());
    host.save_app_settings("game-a", 1, Overrides::default());
    assert!(host.app_settings.is_empty());
    host.save_app_settings(
        "uuid-only",
        0,
        serde_json::from_str(r#"{"hdr":true}"#).unwrap(),
    );
    assert!(host.app_settings("uuid-only", 0).is_some());
    assert!(!host.app_settings.contains_key("id:0"));
    assert!(host.app_settings("", 0).is_none());
    host.save_app_settings("", 0, serde_json::from_str(r#"{"hdr":true}"#).unwrap());
    assert!(!host.app_settings.contains_key("id:0"));
    host.save_app_settings("uuid-only", 0, Overrides::default());
    assert!(host.app_settings.is_empty());
    profiles.delete(id);
    assert_eq!(profiles.active, None);
    assert_eq!(
        profiles.settings(&global, crate::network_types::Kind::Other),
        global
    );
}

#[test]
fn network_choices_fall_back_and_deleted_rules_do_not_select_reused_ids() {
    use crate::network_types::{Kind, Network};
    let mut profiles = Profiles::default();
    let active = profiles
        .create(
            "Default",
            serde_json::from_str(r#"{"fps":60,"bitrate_kbps":100000}"#).unwrap(),
        )
        .unwrap();
    let travel = profiles
        .create(
            "Travel",
            serde_json::from_str(r#"{"fps":30,"bitrate_kbps":25000}"#).unwrap(),
        )
        .unwrap();
    profiles.active = Some(active);
    profiles.mobile = Some(travel);
    profiles.wifi = Some(travel);
    profiles.home = Some(active);
    profiles.home_wifi.push("Home".into());
    profiles.mobile_limit_kbps = 5000;
    let mut network = Network {
        wifi: true,
        ssid: Some("Home".into()),
        ..Default::default()
    };
    assert_eq!(network.kind(&profiles.home_wifi), Kind::HomeWifi);
    assert_eq!(profiles.selected(Kind::Mobile), Some(active));
    profiles.automatic = true;
    assert_eq!(
        profiles.settings(&Settings::default(), Kind::Mobile).fps,
        30
    );
    assert_eq!(profiles.selected(Kind::Other), Some(active));
    network.metered = true;
    assert_eq!(network.kind(&profiles.home_wifi), Kind::Mobile);
    let mut own = Settings::default();
    assert_eq!(profiles.bitrate_limit(Kind::Mobile, &own), 5000);
    // The iPhone's own setting is a limit like the profiles': the lower of the two counts.
    for (own_kbps, profiles_kbps, limit) in [
        (3000, 5000, 3000),
        (10_000, 5000, 5000),
        (10_000, 0, 10_000),
        (0, 0, 0),
    ] {
        own.mobile_bitrate_kbps = own_kbps;
        profiles.mobile_limit_kbps = profiles_kbps;
        assert_eq!(profiles.bitrate_limit(Kind::Mobile, &own), limit);
        assert_eq!(profiles.bitrate_limit(Kind::HomeWifi, &own), 0);
    }
    network.metered = false;
    network.ssid = None;
    assert_eq!(network.kind(&profiles.home_wifi), Kind::Wifi);
    let main = Settings::default();
    assert_eq!(profiles.settings(&main, Kind::Wifi).bitrate_kbps, 25_000);
    assert_eq!(profiles.settings(&main, Kind::Other).bitrate_kbps, 100_000);
    assert_eq!(profiles.active, Some(active));
    profiles.delete(travel);
    assert_eq!((profiles.mobile, profiles.wifi), (None, None));
    assert_eq!(profiles.selected(Kind::Mobile), Some(active));
    profiles.mobile = Some(999);
    assert_eq!(
        profiles.settings(&Settings::default(), Kind::Mobile),
        Settings::default()
    );
    let restored: Profiles =
        serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
    assert_eq!(restored, profiles);
}

#[test]
fn client_roaming_is_on_and_mobile_data_off_by_default_and_in_old_files() {
    let defaults = Settings::default();
    assert!(defaults.client_roaming && !defaults.roaming_metered);
    let old: Settings = serde_json::from_str(r#"{"fps":60,"tell_host_wireless":false}"#).unwrap();
    assert!(old.client_roaming && !old.roaming_metered);
    let set: Settings =
        serde_json::from_str(r#"{"client_roaming":false,"roaming_metered":true}"#).unwrap();
    assert!(!set.client_roaming && set.roaming_metered);
}

#[test]
fn play_over_the_internet_is_on_by_default_and_in_old_files() {
    assert!(Settings::default().internet_play);
    let old: Settings = serde_json::from_str(r#"{"fps":60}"#).unwrap();
    assert!(old.internet_play);
    let off: Settings = serde_json::from_str(r#"{"internet_play":false}"#).unwrap();
    assert!(!off.internet_play);
    // The host's reply is kept per PC and survives a save.
    let record = HostRecord {
        internet_play: Some("{\"version\":1}".into()),
        ..Default::default()
    };
    let saved: HostRecord = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
    assert_eq!(saved.internet_play.as_deref(), Some("{\"version\":1}"));
    let old: HostRecord = serde_json::from_str(r#"{"address":"192.0.2.1"}"#).unwrap();
    assert!(old.internet_play.is_none());
}

#[test]
fn hdr_calibrations_store_round_trips_per_display() {
    let dir = std::env::temp_dir().join(format!("nightjar-hdr-cal-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    assert!(store.hdr_calibrations().displays.is_empty());

    let mut cal = nightjar_policy::hdr_calibration::CalibrationStore::default();
    let vol = rubylight_protocol::hdr_calibration::HdrCalibrationVolume {
        min_millinits: 0,
        peak_nits: 1600,
        max_fall_nits: 450,
    };
    cal.set("external:LG C4", "LG C4", vol);
    store.save_hdr_calibrations(&cal).unwrap();

    let reloaded = store.hdr_calibrations();
    assert_eq!(reloaded.get("external:LG C4"), Some(vol));
    assert!(reloaded.get("external:Other").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mic_input_channel_defaults_to_automatic_and_overrides() {
    assert_eq!(Settings::default().mic_input_channel, 0);
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert_eq!(old.mic_input_channel, 0, "an older file uses automatic");
    let ch2: Settings = serde_json::from_str(r#"{"mic_input_channel": 2}"#).unwrap();
    assert_eq!(ch2.mic_input_channel, 2);
    let saved = serde_json::to_value(&ch2).unwrap();
    assert_eq!(saved["mic_input_channel"], serde_json::json!(2));
    let mut ov = Overrides::default();
    ov.capture(&ch2, &["mic_input_channel"]);
    assert_eq!(ov.apply(&Settings::default()).mic_input_channel, 2);
}

#[test]
fn macos_command_key_defaults_and_overrides() {
    assert_eq!(
        Settings::default().macos_command_key,
        MacCommandKey::Default
    );
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert_eq!(
        old.macos_command_key,
        MacCommandKey::Default,
        "an older file keeps Command as today"
    );
    let ctrl: Settings = serde_json::from_str(r#"{"macos_command_key": "Ctrl"}"#).unwrap();
    assert_eq!(ctrl.macos_command_key, MacCommandKey::Ctrl);
    let saved = serde_json::to_value(&ctrl).unwrap();
    assert_eq!(saved["macos_command_key"], serde_json::json!("Ctrl"));
    let mut ov = Overrides::default();
    ov.capture(&ctrl, &["macos_command_key"]);
    assert_eq!(
        ov.apply(&Settings::default()).macos_command_key,
        MacCommandKey::Ctrl
    );
}

#[test]
fn swap_macos_modifiers_defaults_off_and_overrides() {
    assert!(!Settings::default().swap_macos_modifiers);
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert!(!old.swap_macos_modifiers, "an older file gets it off");
    let on: Settings = serde_json::from_str(r#"{"swap_macos_modifiers": true}"#).unwrap();
    assert!(on.swap_macos_modifiers);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(saved["swap_macos_modifiers"], serde_json::json!(true));
    let mut ov = Overrides::default();
    ov.capture(&on, &["swap_macos_modifiers"]);
    assert!(ov.apply(&Settings::default()).swap_macos_modifiers);
}

#[test]
fn mac_vrr_awake_core_defaults_off_and_round_trips() {
    assert!(!Settings::default().mac_vrr_awake_core);
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert!(!old.mac_vrr_awake_core, "an older file gets it off");
    let on: Settings = serde_json::from_str(r#"{"mac_vrr_awake_core": true}"#).unwrap();
    assert!(on.mac_vrr_awake_core);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(saved["mac_vrr_awake_core"], serde_json::json!(true));
    assert!(!crate::config::DESKTOP_OVERRIDE_KEYS.contains(&"mac_vrr_awake_core"));
}

#[test]
fn scroll_speed_defaults_to_unchanged_and_overrides() {
    assert_eq!(Settings::default().scroll_speed, 100);
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert_eq!(old.scroll_speed, 100, "an older file scrolls as before");
    let slow: Settings = serde_json::from_str(r#"{"scroll_speed": 30}"#).unwrap();
    assert_eq!(slow.scroll_speed, 30);
    let mut ov = Overrides::default();
    ov.capture(&slow, &["scroll_speed"]);
    assert_eq!(ov.apply(&Settings::default()).scroll_speed, 30);
}

#[test]
fn shift_wheel_vertical_defaults_off_and_overrides() {
    assert!(!Settings::default().shift_wheel_vertical);
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert!(!old.shift_wheel_vertical, "an older file gets it off");
    let on: Settings = serde_json::from_str(r#"{"shift_wheel_vertical": true}"#).unwrap();
    assert!(on.shift_wheel_vertical);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(saved["shift_wheel_vertical"], serde_json::json!(true));
    let mut ov = Overrides::default();
    ov.capture(&on, &["shift_wheel_vertical"]);
    assert!(ov.apply(&Settings::default()).shift_wheel_vertical);
}

#[test]
fn raw_mouse_defaults_off_and_overrides() {
    assert!(!Settings::default().raw_mouse);
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert!(!old.raw_mouse, "an older file gets it off");
    let on: Settings = serde_json::from_str(r#"{"raw_mouse": true}"#).unwrap();
    assert!(on.raw_mouse);
    let saved = serde_json::to_value(&on).unwrap();
    assert_eq!(saved["raw_mouse"], serde_json::json!(true));
    let mut ov = Overrides::default();
    ov.capture(&on, &["raw_mouse"]);
    assert!(ov.apply(&Settings::default()).raw_mouse);
}

/// Android and desktop defaults for a shared boolean setting agree, except
/// the documented divergences below (desktop on, Android off: a variable
/// refresh rate and the touch/mouse extras stay opt-in on a phone). A new
/// divergence fails here until it is documented in this list.
#[test]
fn android_and_desktop_defaults_match_except_the_documented_divergences() {
    // (desktop key, Android key): the intentional default differences.
    const DIVERGENT: [(&str, &str); 4] = [
        ("vrr", "checkbox_vrr"),
        ("pinch_to_zoom", "checkbox_pinch_to_zoom"),
        ("mouse_nav_buttons", "checkbox_mouse_nav_buttons"),
        ("device_haptics_fallback", "checkbox_vibrate_fallback"),
    ];
    #[derive(Default)]
    struct Row {
        key: Option<String>,
        default: Option<String>,
        link: Option<String>,
    }
    let policy_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../policy");
    let mut catalog = std::fs::read_to_string(policy_dir.join("settings.toml"))
        .expect("read policy settings.toml");
    let split_dir = policy_dir.join("settings.d");
    if split_dir.is_dir() {
        let mut parts: Vec<_> = std::fs::read_dir(&split_dir)
            .expect("read policy settings.d")
            .map(|e| e.expect("dir entry").path())
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .collect();
        parts.sort();
        for part in parts {
            catalog.push('\n');
            catalog.push_str(
                &std::fs::read_to_string(&part).expect("read policy settings.d fragment"),
            );
        }
    }
    let (mut android, mut desktop) = (
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
    );
    let mut section: Option<(bool, Row)> = None; // (is_android, row)
    macro_rules! flush {
        () => {
            if let Some((is_android, row)) = section.take()
                && let Some(key) = row.key.clone()
            {
                if is_android {
                    android.insert(key, row);
                } else {
                    desktop.insert(key, row);
                }
            }
        };
    }
    for line in catalog.lines() {
        let line = line.trim();
        if line.starts_with("[[") {
            flush!();
            let is_android = line.contains("android_setting");
            let is_desktop = line.contains("desktop_setting");
            section = (is_android || is_desktop).then_some((is_android, Row::default()));
            continue;
        }
        let Some((is_android, row)) = section.as_mut() else {
            continue;
        };
        let field = |name: &str| {
            line.strip_prefix(name)
                .and_then(|v| v.trim().strip_prefix('"')?.strip_suffix('"'))
        };
        if let Some(value) = field("key =") {
            row.key = Some(value.to_owned());
        } else if *is_android {
            if let Some(value) = field("xml_default =") {
                row.default = Some(value.to_owned());
            }
        } else if let Some(value) = field("default_expr =") {
            row.default = Some(value.to_owned());
        }
        let link_name = if *is_android {
            "desktop_key ="
        } else {
            "android_key ="
        };
        if let Some(value) = field(link_name) {
            row.link = Some(value.to_owned());
        }
    }
    flush!();

    let mut divergent = Vec::new();
    for (desktop_key, row) in &desktop {
        let (Some(android_key), Some(d), Some(a)) = (
            row.link.as_deref(),
            row.default.as_deref(),
            row.link
                .as_ref()
                .and_then(|key| android.get(key))
                .and_then(|r| r.default.as_deref()),
        ) else {
            continue;
        };
        if matches!((d, a), ("true" | "false", "true" | "false")) && d != a {
            divergent.push((desktop_key.as_str(), android_key));
        }
    }
    // The catalog's order is not the point: the set of divergences is.
    divergent.sort();
    let mut documented: Vec<(&str, &str)> = DIVERGENT.to_vec();
    documented.sort();
    assert_eq!(
        divergent, documented,
        "undocumented Android/desktop default divergence (or a documented one healed): update DIVERGENT"
    );
}

#[test]
fn emulated_controller_defaults_to_auto_and_overrides() {
    assert_eq!(Settings::default().emulated_controller, "auto");
    let old: Settings = serde_json::from_str(r#"{"fps": 60}"#).unwrap();
    assert_eq!(
        old.emulated_controller, "auto",
        "older files default to auto"
    );
    let steam: Settings = serde_json::from_str(r#"{"emulated_controller": "vhf_steam"}"#).unwrap();
    assert_eq!(steam.emulated_controller, "vhf_steam");
    let saved = serde_json::to_value(&steam).unwrap();
    assert_eq!(saved["emulated_controller"], serde_json::json!("vhf_steam"));
    let mut ov = Overrides::default();
    ov.capture(&steam, &["emulated_controller"]);
    assert!(ov.has(&["emulated_controller"]));
    assert_eq!(
        ov.apply(&Settings::default()).emulated_controller,
        "vhf_steam"
    );
    assert_eq!(
        override_fields::field_differs(&Settings::default(), &steam, "emulated_controller"),
        Some(true)
    );
    assert_eq!(
        override_fields::field_differs(
            &Settings::default(),
            &Settings::default(),
            "emulated_controller"
        ),
        Some(false)
    );
}

/// Apple's list goes without Ultra low latency: one saved elsewhere streams as Low latency there, and
/// the list marks that.
#[test]
fn a_list_without_ultra_low_latency_marks_low_latency_for_it() {
    use crate::config::FramePacing;
    let without = &FramePacing::ALL[FramePacing::ALL.len() - 4..];
    assert_eq!(FramePacing::Ultra.among(without), FramePacing::Latency);
    for &each in without {
        assert_eq!(each.among(without), each);
    }
    for &each in FramePacing::ALL {
        assert_eq!(each.offered(), each);
    }
    assert!(FramePacing::ALL.contains(&FramePacing::Ultra.offered()));
}

/// A saved switch keeps its value. Only a missing setting gets Automatic and the Linux notice.
#[test]
fn the_native_decoders_switch_becomes_a_choice_and_says_once_that_the_default_changed() {
    use super::super::NativeDecoding::{Automatic, Off, On};
    let default_note = cfg!(target_os = "linux");
    let dir = std::env::temp_dir().join(format!("nightjar-native-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let file = dir.join("settings.json");
    let choice = |s: &Settings| (s.native_decoding, s.native_decoders_note);
    assert_eq!(
        choice(&store.settings()),
        (Automatic, default_note),
        "a new install"
    );
    for (saved, expected) in [
        (r#"{"native_decoders":true}"#, (On, false)),
        (r#"{"native_decoders":false}"#, (Off, false)),
        (
            r#"{"native_decoders":false,"native_decoding":"On"}"#,
            (On, false),
        ),
        (r#"{"fps":90}"#, (Automatic, default_note)),
        (
            r#"{"native_decoders":true,"native_decoding":"Off"}"#,
            (Off, false),
        ),
        (r#"{"native_decoding":"Automatic"}"#, (Automatic, false)),
    ] {
        std::fs::write(&file, saved).unwrap();
        let loaded = store.settings();
        assert_eq!(choice(&loaded), expected, "{saved}");
        // Saved whole, or with the note cleared: neither asks for it again.
        store.save_settings(&loaded).unwrap();
        assert_eq!(store.settings(), loaded, "{saved}");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(r#""native_decoders":"#), "{text}");
        let mut cleared = loaded.clone();
        cleared.native_decoders_note = false;
        store.save_settings(&cleared).unwrap();
        assert_eq!(choice(&store.settings()), (expected.0, false), "{saved}");
        std::fs::write(&file, saved).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);

    let base = |native_decoding| Settings {
        native_decoding,
        ..Settings::default()
    };
    for (saved, over_on, over_off) in [
        ("{}", On, Off),
        (r#"{"native_decoders":true}"#, On, On),
        (r#"{"native_decoders":false}"#, Off, Off),
        (r#"{"native_decoding":"Automatic"}"#, Automatic, Automatic),
    ] {
        let layer: Overrides = serde_json::from_str(saved).unwrap();
        assert_eq!(layer.apply(&base(On)).native_decoding, over_on, "{saved}");
        assert_eq!(layer.apply(&base(Off)).native_decoding, over_off, "{saved}");
    }
}

#[test]
fn turn_off_native_reaches_the_effective_override() {
    for choice in [NativeDecoding::Automatic, NativeDecoding::On] {
        for depth in 0..=3 {
            let mut main = Settings {
                native_decoding: choice,
                ..Settings::default()
            };
            let mut own = Overrides::default();
            own.capture(&main, &["native_decoding"]);
            let mut profile = Profile::new(1, "Travel", Overrides::default());
            let mut pc = HostRecord::default();
            if depth >= 1 {
                profile.settings = own.clone();
            }
            if depth >= 2 {
                pc.settings = Some(own.clone());
            }
            if depth == 3 {
                pc.save_app_settings("game", 7, own.clone());
            }
            let file = turn_off_native(("game", 7), Some(&mut pc), Some(&mut profile), &mut main);
            assert_eq!(
                file,
                match depth {
                    0 => None,
                    1 => Some(DecoderOverrideFile::Profiles),
                    _ => Some(DecoderOverrideFile::Hosts),
                }
            );
            assert_eq!(main.native_decoding, NativeDecoding::Off);
            let base = pc.settings(&profile.settings.apply(&main));
            let next = pc
                .app_settings("game", 7)
                .map_or_else(|| base.clone(), |game| game.apply(&base));
            assert_eq!(next.native_decoding, NativeDecoding::Off);
            if depth >= 2 {
                assert_eq!(profile.settings, own);
            }
            if depth == 3 {
                assert_eq!(pc.settings, Some(own));
            }
        }
    }
}

#[test]
fn the_remote_is_nightjars_own_by_default_and_the_old_mouse_switch_carries_over() {
    use nightjar_policy::siri_remote::Use;
    let read = |json: &str| -> Settings { serde_json::from_str(json).unwrap() };
    assert_eq!(Settings::default().siri_remote_use, Use::Default);
    assert_eq!(read("{}").siri_remote_use, Use::Default);
    for (kind, key) in [
        (Use::Default, "default"),
        (Use::Mouse, "mouse"),
        (Use::TvRemote, "tv_remote"),
    ] {
        let saved = serde_json::to_value(Settings {
            siri_remote_use: kind,
            ..Settings::default()
        })
        .unwrap();
        assert_eq!(saved["siri_remote_use"], key);
        assert_eq!(read(&saved.to_string()).siri_remote_use, kind);
    }
    for (old, kind) in [
        (r#"{"siri_remote_pointer": true}"#, Use::Mouse),
        (r#"{"siri_remote_pointer": false}"#, Use::Default),
        (
            r#"{"siri_remote_pointer": true, "siri_remote_use": "tv_remote"}"#,
            Use::TvRemote,
        ),
    ] {
        let old_layer: Overrides = serde_json::from_str(old).unwrap();
        assert_eq!(
            old_layer.apply(&Settings::default()).siri_remote_use,
            kind,
            "{old}"
        );
    }
    assert!(DESKTOP_OVERRIDE_KEYS.contains(&"siri_remote_use"));
}

/// Nightjar Root's two switches. Every app keeps what is saved, so settings that go through one
/// without them (a backup, a TV that goes back to Nightjar) come out as they went in.
#[test]
fn nightjar_roots_switches_survive_an_app_without_them() {
    let new = Settings::default();
    assert!(new.webos_root_tune && new.webos_game_mode);
    let older: Settings = serde_json::from_str("{}").unwrap();
    assert!(older.webos_root_tune && older.webos_game_mode);
    let changed = r#"{"webos_root_tune": false, "webos_game_mode": false}"#;
    let mut kept: Settings = serde_json::from_str(changed).unwrap();
    kept.fps = 90;
    let saved = serde_json::to_value(&kept).unwrap();
    assert_eq!(saved["webos_root_tune"], serde_json::json!(false));
    assert_eq!(saved["webos_game_mode"], serde_json::json!(false));
    // One TV has one of each, whatever PC or game plays.
    for key in ["webos_root_tune", "webos_game_mode"] {
        assert!(!DESKTOP_OVERRIDE_KEYS.contains(&key), "{key}");
    }
}

#[test]
fn an_apple_tv_shows_recent_games_unless_it_is_turned_off() {
    let tv = cfg!(target_os = "tvos");
    assert_eq!(Settings::default().games_outside, tv);

    let mut saved = serde_json::Map::new();
    super::super::migrate::games_on_the_top_shelf(&mut saved);
    assert!(saved.is_empty(), "nothing saved follows the default");
    saved.insert("games_outside".into(), false.into());
    super::super::migrate::games_on_the_top_shelf(&mut saved);
    assert_eq!(saved["games_outside"], true);

    for (version, shown) in [(6, tv), (7, false)] {
        let mut file = serde_json::json!({ "settings_version": version, "games_outside": false });
        super::super::migrate::tidy_settings(&mut file);
        assert_eq!(file["games_outside"], shown, "version {version}");
        assert_eq!(file["settings_version"], 8);
    }
}
