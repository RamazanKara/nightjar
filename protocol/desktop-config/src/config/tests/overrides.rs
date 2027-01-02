//! Unit tests for desktop setting migrations, overrides and platform defaults.

use super::super::*;

#[test]
fn client_commands_follow_layers_as_a_whole_and_can_be_none() {
    let global = Settings {
        client_command_start: "all-start".into(),
        client_command_end: "all-end".into(),
        client_command_wait: true,
        ..Settings::default()
    };
    let pc: Overrides = serde_json::from_str(r#"{"client_command_start":"pc-start"}"#).unwrap();
    let with_pc = pc.apply(&global);
    assert_eq!(
        (
            with_pc.client_command_start.as_str(),
            with_pc.client_command_end.as_str(),
            with_pc.client_command_wait
        ),
        ("pc-start", "", false),
        "a PC's command wins as a whole"
    );
    let game: Overrides =
        serde_json::from_str(r#"{"client_command_end":"game-end","client_command_wait":true}"#)
            .unwrap();
    let with_game = game.apply(&with_pc);
    assert_eq!(
        (
            with_game.client_command_start.as_str(),
            with_game.client_command_end.as_str(),
            with_game.client_command_wait
        ),
        ("", "game-end", true),
        "a game's command wins as a whole"
    );
    // A layer can say none, even over a command set below it.
    let none: Overrides = serde_json::from_str(
        r#"{"client_command_start":"","client_command_end":"","client_command_wait":false}"#,
    )
    .unwrap();
    let cleared = none.apply(&with_game);
    assert_eq!(
        (
            cleared.client_command_start.as_str(),
            cleared.client_command_end.as_str(),
            cleared.client_command_wait
        ),
        ("", "", false)
    );
    // A layer that only sets the wait keeps the commands from the layers below.
    let wait: Overrides = serde_json::from_str(r#"{"client_command_wait":true}"#).unwrap();
    let waited = wait.apply(&with_pc);
    assert_eq!(
        (
            waited.client_command_start.as_str(),
            waited.client_command_end.as_str(),
            waited.client_command_wait
        ),
        ("pc-start", "", true)
    );
    let off: Overrides = serde_json::from_str(r#"{"client_command_end":""}"#).unwrap();
    let cleared = off.apply(&global);
    assert!(cleared.client_command_start.is_empty() && cleared.client_command_end.is_empty());
    assert!(!cleared.client_command_wait);
    // A malformed command value is skipped like any unreadable override.
    let broken = Overrides(serde_json::Map::from_iter([(
        "client_command_start".to_owned(),
        serde_json::json!(7),
    )]));
    assert_eq!(broken.apply(&global).client_command_start, "all-start");
    // A PC's and a game's saved layers retain their commands.
    let mut record = HostRecord {
        settings: Some(pc),
        ..Default::default()
    };
    record.save_app_settings("uuid", 7, game);
    let json = serde_json::to_string(&record).unwrap();
    let read: HostRecord = serde_json::from_str(&json).unwrap();
    assert!(read.settings.as_ref().unwrap().has_client_command_layer());
    assert!(
        read.app_settings("uuid", 7)
            .unwrap()
            .has_client_command_layer()
    );
}

#[test]
fn recover_interrupted_streams_turns_on_once_and_a_later_off_is_kept() {
    assert!(Settings::default().auto_reconnect);
    let dir = std::env::temp_dir().join(format!("nightjar-reconnect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    std::fs::write(dir.join("settings.json"), r#"{"auto_reconnect": false}"#).unwrap();
    let mut settings = store.settings();
    assert!(
        settings.auto_reconnect,
        "an old file's off is switched on once"
    );
    settings.auto_reconnect = false;
    store.save_settings(&settings).unwrap();
    assert!(
        !store.settings().auto_reconnect,
        "the user's off after the switch is kept"
    );
    std::fs::write(
        dir.join("settings.json"),
        r#"{"auto_reconnect": false, "auto_reconnect_default_on": true}"#,
    )
    .unwrap();
    assert!(
        !store.settings().auto_reconnect,
        "previously migrated off choice stays off"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_saved_pc_render_resolution_is_kept_in_androids_range() {
    let dir = std::env::temp_dir().join(format!("nightjar-render-scale-{}", std::process::id()));
    let store = Store::at(dir.clone()).unwrap();
    for (saved, read) in [
        (300, 200),
        (225, 200),
        (200, 200),
        (150, 150),
        (50, 50),
        (25, 50),
    ] {
        std::fs::write(
            dir.join("settings.json"),
            format!(r#"{{"virtual_display_scale": {saved}}}"#),
        )
        .unwrap();
        assert_eq!(
            store.settings().virtual_display_scale,
            read,
            "settings.json at {saved} %"
        );
        // A profile's, PC's or game's own value is kept in the range too.
        let own: Overrides =
            serde_json::from_str(&format!(r#"{{"virtual_display_scale": {saved}}}"#)).unwrap();
        assert_eq!(
            own.apply(&Settings::default()).virtual_display_scale,
            read,
            "an override at {saved} %"
        );
    }
    assert_eq!(Settings::default().virtual_display_scale, 100);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_saved_pc_display_scaling_windows_does_not_offer_keeps_the_pcs_own() {
    let dir = std::env::temp_dir().join(format!("nightjar-display-scale-{}", std::process::id()));
    let store = Store::at(dir.clone()).unwrap();
    for (saved, read) in [(175, 175), (500, 500), (0, 0), (275, 0), (600, 0), (99, 0)] {
        std::fs::write(
            dir.join("settings.json"),
            format!(r#"{{"virtual_display_dpi": {saved}}}"#),
        )
        .unwrap();
        assert_eq!(
            store.settings().virtual_display_dpi,
            read,
            "settings.json at {saved} %"
        );
        let own: Overrides =
            serde_json::from_str(&format!(r#"{{"virtual_display_dpi": {saved}}}"#)).unwrap();
        assert_eq!(
            own.apply(&Settings::default()).virtual_display_dpi,
            read,
            "an override at {saved} %"
        );
    }
    // Files from before the setting keep the PC's own scale and the render resolution apart.
    std::fs::write(
        dir.join("settings.json"),
        r#"{"virtual_display_scale": 150}"#,
    )
    .unwrap();
    assert_eq!(
        (
            store.settings().virtual_display_dpi,
            store.settings().virtual_display_scale
        ),
        (0, 150)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn image_enhancements_follow_the_pcs_app_setting_until_a_pc_chooses() {
    let old = serde_json::from_str::<Settings>("{}").unwrap();
    assert_eq!((old.rtx_hdr, old.rtx_video), (None, None));
    assert_eq!(
        (Settings::default().rtx_hdr, Settings::default().rtx_video),
        (None, None)
    );
    let own: Overrides = serde_json::from_str(r#"{"rtx_hdr": true, "rtx_video": false}"#).unwrap();
    let applied = own.apply(&Settings::default());
    assert_eq!(
        (applied.rtx_hdr, applied.rtx_video),
        (Some(true), Some(false))
    );
    let follow: Overrides = serde_json::from_str(r#"{"rtx_hdr": null}"#).unwrap();
    assert_eq!(
        follow
            .apply(&Settings {
                rtx_hdr: Some(true),
                ..Settings::default()
            })
            .rtx_hdr,
        None
    );
}

#[test]
fn clipboard_sync_is_off_by_default_and_in_old_files() {
    assert!(!Settings::default().clipboard_sync);
    assert!(
        !serde_json::from_str::<Settings>("{}")
            .unwrap()
            .clipboard_sync
    );
    assert!(
        serde_json::from_str::<Settings>(r#"{"clipboard_sync":true}"#)
            .unwrap()
            .clipboard_sync
    );
}

/// Up to 8.3 USB forwarding was a switch here, off by default and written by every save.
#[test]
fn a_usb_switch_that_was_off_keeps_the_marked_devices_here() {
    let dir = std::env::temp_dir().join(format!("nightjar-usb-fold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    for (saved, automatic) in [
        (
            r#"{"usb_forwarding":false,"usb_auto":["28de:1304"]}"#,
            false,
        ),
        (r#"{"usb_forwarding":true,"usb_auto":["28de:1304"]}"#, true),
        // Its own switch was off already.
        (
            r#"{"usb_forwarding":true,"usb_auto_forwarding":false,"usb_auto":["28de:1304"]}"#,
            false,
        ),
        // Never used: only the old default.
        (r#"{"usb_forwarding":false,"usb_auto":[]}"#, true),
        (r#"{"usb_forwarding":false}"#, true),
    ] {
        std::fs::write(dir.join("settings.json"), saved).unwrap();
        let settings = store.settings();
        assert_eq!(settings.usb_auto_forwarding, automatic, "{saved}");
        store.save_settings(&settings).unwrap();
        let written = std::fs::read_to_string(dir.join("settings.json")).unwrap();
        assert!(!written.contains("\"usb_forwarding\""), "{written}");
        assert_eq!(store.settings(), settings, "once");
    }
    let _ = std::fs::remove_dir_all(&dir);
    // A PC's or a game's own.
    let base = Settings::default();
    for (own, automatic) in [("false", false), ("true", true)] {
        let layer: Overrides =
            serde_json::from_str(&format!(r#"{{"usb_forwarding":{own}}}"#)).unwrap();
        for marked in [true, false] {
            let mut base = base.clone();
            base.usb_auto_forwarding = marked;
            assert_eq!(layer.apply(&base).usb_auto_forwarding, automatic);
        }
    }
}

/// One PC, one of its games and one profile had USB on up to 8.3, and `all` was saved for the rest.
#[test]
fn automatic_that_was_off_for_all_stays_off_for_a_pc_with_usb_on() {
    let dir = std::env::temp_dir().join(format!("nightjar-usb-layers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let on = r#"{"usb_forwarding":true}"#;
    let hosts = format!(
        r#"[{{"name":"PC","unique_id":"a","address":"10.0.0.5","settings":{on},"app_settings":{{"id:7":{on}}}}},
            {{"name":"Other","unique_id":"b","address":"10.0.0.6","settings":{{"usb_forwarding":true,"usb_auto_forwarding":true}}}}]"#
    );
    let profiles = format!(r#"{{"entries":[{{"id":1,"name":"TV","settings":{on}}}]}}"#);
    for (all, automatic) in [
        // Automatic itself was off for all: nothing starts to go by itself.
        (
            r#"{"usb_forwarding":false,"usb_auto_forwarding":false,"usb_auto":["28de:1304"]}"#,
            false,
        ),
        // Only USB was off for the others: this PC goes on taking its devices.
        (
            r#"{"usb_forwarding":false,"usb_auto_forwarding":true,"usb_auto":["28de:1304"]}"#,
            true,
        ),
        (r#"{"usb_forwarding":false,"usb_auto":["28de:1304"]}"#, true),
    ] {
        std::fs::write(dir.join("settings.json"), all).unwrap();
        std::fs::write(dir.join("hosts.json"), &hosts).unwrap();
        std::fs::write(dir.join("profiles.json"), &profiles).unwrap();
        let base = store.settings();
        let read = store.hosts();
        assert_eq!(read.len(), 2, "{all}");
        let layers = [
            read[0].settings.as_ref().unwrap(),
            &read[0].app_settings["id:7"],
            &store.profiles().entries[0].settings,
        ];
        for layer in layers {
            assert_eq!(layer.apply(&base).usb_auto_forwarding, automatic, "{all}");
        }
        // One with a choice of its own keeps it.
        let own = read[1].settings.as_ref().unwrap();
        assert!(own.apply(&base).usb_auto_forwarding, "{all}");
        // Saved, it stays that way.
        store.save_hosts(&read).unwrap();
        store.save_settings(&base).unwrap();
        assert_eq!(store.hosts(), read, "{all}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_device_is_marked_automatic_by_default() {
    assert!(Settings::default().usb_auto.is_empty());
    assert!(
        serde_json::from_str::<Settings>("{}")
            .unwrap()
            .usb_auto
            .is_empty()
    );
    assert_eq!(
        serde_json::from_str::<Settings>(r#"{"usb_auto":["28de:1304"]}"#)
            .unwrap()
            .usb_auto,
        ["28de:1304"]
    );
}

#[test]
fn game_can_pause_automatic_usb_without_changing_manual_access_or_the_saved_list() {
    let base: Settings = serde_json::from_str(r#"{"usb_auto":["28de:1304"]}"#).unwrap();
    assert!(base.usb_auto_forwarding);
    let mut game = Overrides::default();
    let mut draft = base.clone();
    draft.usb_auto_forwarding = false;
    game.capture(&draft, &["usb_auto_forwarding"]);
    let paused = game.apply(&base);
    assert!(!paused.no_usb_devices && !paused.usb_auto_forwarding);
    assert_eq!(paused.usb_auto, ["28de:1304"]);
    game.clear(&["usb_auto_forwarding"]);
    let restored = game.apply(&base);
    assert!(restored.usb_auto_forwarding);
    assert_eq!(restored.usb_auto, ["28de:1304"]);
}

/// Lower bitrate's three switches fold into its one value once, in the main settings and in every
/// override layer: a player who had it off keeps it off, and the old keys are never written again.
#[test]
fn the_three_bitrate_switches_fold_into_lower_bitrate_once() {
    use nightjar_policy::choices::LowerBitrate;
    assert_eq!(Settings::default().lower_bitrate, LowerBitrate::Off);
    let dir = std::env::temp_dir().join(format!("nightjar-bitrate-fold-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::at(dir.clone()).unwrap();
    let key = |name: &str, value: Option<bool>| {
        value
            .map(|v| format!(r#""{name}":{v},"#))
            .unwrap_or_default()
    };
    for busy in [None, Some(false), Some(true)] {
        for lost in [None, Some(false), Some(true)] {
            for keep in [None, Some(false), Some(true)] {
                let fields = format!(
                    "{}{}{}",
                    key("adaptive_bitrate", busy),
                    key("client_hint_bitrate", lost),
                    key("keep_bitrate", keep)
                );
                let expected = if keep == Some(true) {
                    LowerBitrate::Keep
                } else if busy == Some(true) || lost == Some(true) {
                    LowerBitrate::WhenFramesLost
                } else {
                    LowerBitrate::Off
                };
                std::fs::write(dir.join("settings.json"), format!("{{{fields}\"fps\":60}}"))
                    .unwrap();
                let s = store.settings();
                assert_eq!(s.lower_bitrate, expected, "{fields}");
                let saved = serde_json::to_string(&s).unwrap();
                assert!(
                    !saved.contains("adaptive_bitrate")
                        && !saved.contains("client_hint_bitrate")
                        && !saved.contains("keep_bitrate"),
                    "{saved}"
                );
                assert!(
                    saved.contains(&format!(r#""lower_bitrate":"{}""#, expected.as_str())),
                    "{saved}"
                );
                // Loading again changes nothing.
                store.save_settings(&s).unwrap();
                assert_eq!(store.settings(), s);

                // An override layer holds the choice as its own, over a main Never.
                let layer: Overrides =
                    serde_json::from_str(&format!("{{{fields}\"fps\":60}}")).unwrap();
                let never = Settings {
                    lower_bitrate: LowerBitrate::Keep,
                    ..Settings::default()
                };
                let applied = layer.apply(&never);
                let layered = if busy.is_none() && lost.is_none() && keep.is_none() {
                    LowerBitrate::Keep
                } else {
                    expected
                };
                assert_eq!(applied.lower_bitrate, layered, "layer {fields}");
                let json = serde_json::to_string(&layer).unwrap();
                assert!(
                    !json.contains("adaptive_bitrate") && !json.contains("keep_bitrate"),
                    "{json}"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    // A layer saved under the new key keeps it.
    let both: Overrides =
        serde_json::from_str(r#"{"keep_bitrate":true,"lower_bitrate":"sooner"}"#).unwrap();
    assert_eq!(
        both.apply(&Settings::default()).lower_bitrate,
        LowerBitrate::WhenFramesLost
    );
}

#[test]
fn retired_link_probe_in_saved_files_is_ignored_without_error() {
    let old: Settings =
        serde_json::from_str(r#"{"fps":60,"bitrate_kbps":0,"link_probe":true}"#).unwrap();
    assert_eq!(old.fps, 60);
    let layer: Overrides = serde_json::from_str(r#"{"link_probe":true,"fps":60}"#).unwrap();
    assert!(!layer.has(&["link_probe"]));
    assert_eq!(layer.apply(&Settings::default()).fps, 60);
}

#[test]
fn calibration_follows_the_route_to_the_host_not_the_internet_connection() {
    use crate::network_types::{Fallback, Network, Toward};
    let wired = PaceCalibration {
        pace_mbps: 900,
        client_link_mbps: 2500,
        host_link_mbps: 2500,
        wifi: false,
        ssid: None,
        qualified: true,
    };
    // Wi-Fi carries the internet, but the PC is on the local Ethernet segment.
    let wifi = Network {
        wifi: true,
        ssid: Some("Home".into()),
        link_mbps: 866,
        ..Default::default()
    };
    let route = wifi.toward(Ok(Toward {
        wireless: false,
        link_mbps: 2500,
    }));
    assert_eq!(wired.for_network(&route, 2500), 900);
    // A Wi-Fi calibration stays found when the route to the PC is the Wi-Fi.
    let on_wifi = PaceCalibration {
        pace_mbps: 400,
        client_link_mbps: 866,
        host_link_mbps: 2500,
        wifi: true,
        ssid: Some("Home".into()),
        qualified: true,
    };
    let route = wifi.toward(Ok(Toward {
        wireless: true,
        link_mbps: 0,
    }));
    assert_eq!(route.link_mbps, 866);
    assert_eq!(on_wifi.for_network(&route, 2500), 400);
    // Without a route answer the internet connection decides, as before.
    assert_eq!(
        wired.for_network(&wifi.toward(Err(Fallback::NotTelling)), 2500),
        0
    );
}

#[test]
fn calibration_is_used_only_on_the_measured_network_and_link() {
    let mut network = crate::network_types::Network {
        wifi: true,
        ssid: Some("Home".into()),
        link_mbps: 1200,
        ..Default::default()
    };
    let calibration = PaceCalibration {
        pace_mbps: 900,
        client_link_mbps: 1200,
        host_link_mbps: 2500,
        wifi: true,
        ssid: Some("Home".into()),
        qualified: true,
    };
    assert_eq!(calibration.for_network(&network, 2500), 900);
    assert_eq!(calibration.for_network(&network, 1000), 0);
    network.ssid = Some("Hotel".into());
    assert_eq!(calibration.for_network(&network, 2500), 0);
    network.ssid = None;
    assert_eq!(calibration.for_network(&network, 2500), 0);
    let restored: PaceCalibration =
        serde_json::from_str(&serde_json::to_string(&calibration).unwrap()).unwrap();
    assert_eq!(restored, calibration);
}

#[test]
fn old_pc_snapshots_and_explicit_false_survive_serialization() {
    let settings = Settings {
        fps: 90,
        microphone: false,
        ..Default::default()
    };
    let old: Overrides = serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
    assert_eq!(
        old.apply(&Settings {
            fps: 144,
            microphone: true,
            ..Default::default()
        }),
        settings
    );
    let mut own: Overrides = serde_json::from_str(r#"{"microphone":false}"#).unwrap();
    assert_eq!(
        serde_json::to_string(&own).unwrap(),
        r#"{"microphone":false}"#
    );
    own.clear(&["microphone"]);
    assert!(own.is_empty());
    assert!(serde_json::from_str::<Overrides>(r#"{"fps":"bad"}"#).is_err());
    assert!(serde_json::from_str::<Overrides>(r#"{"codec":"unknown"}"#).is_err());
}

#[test]
fn the_overlay_keeps_androids_values_and_defaults() {
    let defaults = Settings::default();
    assert!(!defaults.overlay);
    assert_eq!(
        (defaults.overlay_mode, defaults.overlay_position),
        (OverlayMode::Compact, OverlayCorner::TopLeft)
    );
    let old: Settings = serde_json::from_str(r#"{"overlay":true}"#).unwrap();
    assert_eq!(
        (old.overlay, old.overlay_mode, old.overlay_position),
        (true, OverlayMode::Compact, OverlayCorner::TopLeft)
    );
    let mode =
        |value: &str| serde_json::from_value::<OverlayMode>(serde_json::json!(value)).unwrap();
    assert_eq!(
        ["micro", "compact", "statistics", "debug"].map(mode),
        OverlayMode::ALL
    );
    // Android's normalizeMode: the old names, and anything else reads as Compact.
    assert_eq!(
        ["advanced", "expanded", "newer"].map(mode),
        [
            OverlayMode::Debug,
            OverlayMode::Statistics,
            OverlayMode::Compact
        ]
    );
    let corner =
        |value: &str| serde_json::from_value::<OverlayCorner>(serde_json::json!(value)).unwrap();
    assert_eq!(
        ["top_left", "top_right", "bottom_left", "bottom_right"].map(corner),
        OverlayCorner::ALL
    );
    assert_eq!(corner("middle"), OverlayCorner::TopLeft);
    let set = Settings {
        overlay_mode: OverlayMode::Debug,
        overlay_position: OverlayCorner::BottomRight,
        compact_overlay_device_info: true,
        ..Default::default()
    };
    let json = serde_json::to_value(&set).unwrap();
    assert_eq!(
        (
            &json["overlay_mode"],
            &json["overlay_position"],
            &json["compact_overlay_device_info"]
        ),
        (
            &serde_json::json!("debug"),
            &serde_json::json!("bottom_right"),
            &serde_json::json!(true)
        )
    );
    assert!(!defaults.compact_overlay_device_info);
    assert!(!old.compact_overlay_device_info);
}

#[test]
fn quick_resume_and_input_only_on_any_pc_are_off_by_default_and_in_old_files() {
    let old: Settings = serde_json::from_str(r#"{"fps":60}"#).unwrap();
    assert!(!old.quick_resume && !old.input_only_any_host);
    assert!(!Settings::default().quick_resume && !Settings::default().input_only_any_host);
    let on: Settings =
        serde_json::from_str(r#"{"quick_resume":true,"input_only_any_host":true}"#).unwrap();
    assert!(on.quick_resume && on.input_only_any_host);
}

#[test]
fn home_view_keeps_the_rows_per_store_until_chosen_and_reads_back() {
    let old: Settings = serde_json::from_str(r#"{"fps":60}"#).unwrap();
    assert_eq!(
        (old.home_layout, old.home_group, old.home_card_size),
        (HomeLayout::Rows, HomeGroup::Store, CardSize::Medium)
    );
    assert_eq!(Settings::default().home_layout, HomeLayout::Rows);
    let set = Settings {
        home_layout: HomeLayout::Grid,
        home_group: HomeGroup::None,
        home_card_size: CardSize::Large,
        ..Default::default()
    };
    let json = serde_json::to_value(&set).unwrap();
    // The words Android stores for the same choices.
    assert_eq!(
        (
            &json["home_layout"],
            &json["home_group"],
            &json["home_card_size"]
        ),
        (
            &serde_json::json!("grid"),
            &serde_json::json!("none"),
            &serde_json::json!("large")
        )
    );
    assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), set);
    // By type is Android's "type" too.
    let by_collection: Settings = serde_json::from_str(r#"{"home_group":"collection"}"#).unwrap();
    assert_eq!(by_collection.home_group, HomeGroup::Collection);
    let by_type: Settings = serde_json::from_str(r#"{"home_group":"type"}"#).unwrap();
    assert_eq!(by_type.home_group, HomeGroup::Type);
    assert_eq!(
        serde_json::to_value(by_type).unwrap()["home_group"],
        serde_json::json!("type")
    );
    // A value from a newer Nightjar keeps the default instead of dropping every setting.
    let newer: Settings =
        serde_json::from_str(r#"{"home_layout":"carousel","home_card_size":"huge","fps":90}"#)
            .unwrap();
    assert_eq!(
        (newer.home_layout, newer.home_card_size, newer.fps),
        (HomeLayout::Rows, CardSize::Medium, 90)
    );
    assert!(
        CardSize::Small.scale() < CardSize::Medium.scale()
            && CardSize::Medium.scale() < CardSize::Large.scale()
    );
}

/// "More settings" and Home's setup card keep their state in settings.json without being settings:
/// an older file reads them folded and unoffered, and they read back as saved.
#[test]
fn ui_state_beside_the_settings_reads_back_and_defaults_closed() {
    let old: Settings = serde_json::from_str(r#"{"fps":60}"#).unwrap();
    assert!(!old.settings_more_open && old.setup_card_host.is_none() && !old.setup_card_seen);
    assert!(!old.control_center_opened && !old.menu_hint_shown && !old.balanced_pacing_notice);
    assert!(!old.moonlight_offer_seen);
    assert!(!old.input_monitoring_help_hidden);
    assert_eq!(old.work_browser_seconds, 3600);
    let set = Settings {
        settings_more_open: true,
        setup_card_host: Some(42),
        setup_card_seen: true,
        moonlight_offer_seen: true,
        control_center_opened: true,
        menu_hint_shown: true,
        work_browser_seconds: 604_800,
        input_monitoring_help_hidden: true,
        ..Default::default()
    };
    let json = serde_json::to_value(&set).unwrap();
    assert_eq!(
        (
            &json["settings_more_open"],
            &json["setup_card_host"],
            &json["setup_card_seen"]
        ),
        (
            &serde_json::json!(true),
            &serde_json::json!(42),
            &serde_json::json!(true)
        )
    );
    assert_eq!(serde_json::from_value::<Settings>(json).unwrap(), set);
    // A PC's, game's or profile's values never carry them: they apply over the main settings' own.
    let mut own = Overrides::default();
    own.capture(
        &Settings {
            fps: 120,
            ..Settings::default()
        },
        &["fps"],
    );
    let applied = own.apply(&set);
    assert_eq!(
        (
            applied.fps,
            applied.settings_more_open,
            applied.setup_card_host,
            applied.setup_card_seen
        ),
        (120, true, Some(42), true)
    );
    assert!(applied.control_center_opened && applied.menu_hint_shown);
    assert!(applied.moonlight_offer_seen);
    assert!(applied.input_monitoring_help_hidden);
    assert_eq!(applied.work_browser_seconds, 604_800);
    assert!(!crate::config::DESKTOP_OVERRIDE_KEYS.contains(&"input_monitoring_help_hidden"));
}

#[test]
fn quit_on_leave_is_kept_per_game_and_a_known_uuid_decides_alone() {
    let mut record = HostRecord::default();
    assert!(!record.quits_on_leave("game", 5));
    record.set_quit_on_leave("game", 5, true);
    assert_eq!(
        record
            .quit_on_leave
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["id:5", "uuid:game"]
    );
    assert!(record.quits_on_leave("game", 5) && record.quits_on_leave("game", 9));
    assert!(
        record.quits_on_leave("", 5),
        "a host without UUIDs matches the ID"
    );
    assert!(
        !record.quits_on_leave("other", 5),
        "a reused ID with another UUID does not"
    );
    record.set_quit_on_leave("", 0, true);
    assert_eq!(
        record.quit_on_leave.len(),
        2,
        "no ID and no UUID keeps nothing"
    );
    assert!(!record.quits_on_leave("", 0));
    let restored: HostRecord =
        serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
    assert_eq!(restored, record);
    record.set_quit_on_leave("game", 5, false);
    assert!(record.quit_on_leave.is_empty() && !record.quits_on_leave("", 5));
    let old: HostRecord = serde_json::from_str(r#"{"name":"PC"}"#).unwrap();
    assert!(old.quit_on_leave.is_empty());
}

#[test]
fn files_are_replaced_whole_and_only_the_user_reads_them() {
    let dir = std::env::temp_dir().join(format!("nightjar-private-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();
    let identity = Identity {
        unique_id: "id".into(),
        certificate_pem: "cert".into(),
        private_key_pem: "key".into(),
    };
    store.save_identity(&identity).unwrap();
    store.save_identity(&identity).unwrap();
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["identity.json"], "no temporary file is left behind");
    assert!(store.identity().unwrap().is_some());
    // Linux/macOS: POSIX file mode bits check that the private key is 0o600.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("identity.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "the private key is the user's alone");
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_override_this_version_cannot_read_keeps_the_base_setting() {
    let base = Settings {
        fps: 60,
        ..Default::default()
    };
    let overrides = Overrides(serde_json::Map::from_iter([(
        "fps".to_owned(),
        serde_json::json!(-1),
    )]));
    assert_eq!(
        overrides.apply(&base),
        base,
        "a bad override costs its entry, not the UI"
    );
}

#[test]
fn overrides_capture_apply_and_diff_cover_every_serialized_setting_field() {
    let base = Settings::default();
    let base_json = serde_json::to_value(&base).unwrap();
    let keys: Vec<&str> = base_json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();

    let mut custom = Settings {
        width: 2560,
        height: 1440,
        native_scale: 75,
        fps: 120,
        bitrate_kbps: 80_000,
        hdr: true,
        virtual_display_scale: 150,
        virtual_display_dpi: 125,
        usb_auto: vec!["1234:5678".into()],
        rtx_hdr: Some(true),
        setup_card_host: Some(42),
        ..Default::default()
    };
    custom.packet_size = 1392; // `#[serde(skip)]` must not be touched by overrides.

    let mut all = Overrides::default();
    all.capture(&custom, &keys);
    assert_eq!(all.keys().count(), keys.len());
    let expected = Settings {
        packet_size: base.packet_size,
        ..custom.clone()
    };
    assert_eq!(all.apply(&base), expected);

    for key in &keys {
        let mut single = Overrides::default();
        single.capture(&custom, &[key]);
        let round_tripped: serde_json::Value = serde_json::to_value(&base).unwrap();
        let mut merged = round_tripped.as_object().unwrap().clone();
        merged.insert(
            (*key).to_owned(),
            serde_json::to_value(&custom).unwrap()[*key].clone(),
        );
        let serde_applied: Settings =
            serde_json::from_value(serde_json::Value::Object(merged)).unwrap();
        assert_eq!(
            single.apply(&base),
            serde_applied,
            "override parity mismatch for key {key}"
        );
        assert_eq!(
            custom.field_differs(&base, key),
            custom != Settings { ..base.clone() }
                && base_json[*key] != serde_json::to_value(&custom).unwrap()[*key],
            "differs parity for {key}"
        );
    }

    // Special rules: pre-6.4.1 width/height resets inherited native_scale to 100, and custom deserializers apply.
    let res_only = Overrides(serde_json::Map::from_iter([(
        "width".to_owned(),
        serde_json::json!(1920),
    )]));
    assert_eq!(
        res_only
            .apply(&Settings {
                native_scale: 50,
                ..Default::default()
            })
            .native_scale,
        100
    );
    let clamped = Overrides(serde_json::Map::from_iter([
        ("virtual_display_scale".to_owned(), serde_json::json!(999)),
        ("virtual_display_dpi".to_owned(), serde_json::json!(999)),
    ]));
    let out = clamped.apply(&base);
    assert_eq!(out.virtual_display_scale, *RENDER_SCALE.end());
    assert_eq!(out.virtual_display_dpi, 0);
}

#[test]
fn an_unreadable_file_keeps_its_bytes_and_refuses_a_save_over_it() {
    let dir = std::env::temp_dir().join(format!("nightjar-unreadable-file-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();
    // A directory where the file should be: the read fails for a reason that is not "no file".
    std::fs::create_dir(dir.join("hosts.json")).unwrap();
    assert!(
        store.hosts().is_empty(),
        "a default stands in for the contents"
    );
    let error = store
        .save_hosts(&[])
        .expect_err("the unreadable file is not replaced");
    assert!(error.to_string().contains("left as it is"), "{error}");
    assert!(dir.join("hosts.json").is_dir(), "it is still there");

    std::fs::create_dir(dir.join("settings.json")).unwrap();
    let _ = store.settings();
    assert!(
        store.save_settings(&Settings::default()).is_err(),
        "nor the settings over it"
    );
    assert!(dir.join("settings.json").is_dir());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_identity_that_cannot_be_read_is_kept_and_never_replaced() {
    let dir = std::env::temp_dir().join(format!("nightjar-identity-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();
    assert_eq!(
        store.identity().unwrap(),
        None,
        "no file: a new key can be made"
    );
    let damaged = br#"{"unique_id":"kept","certificate_pem":"#;
    std::fs::write(dir.join("identity.json"), damaged).unwrap();
    assert!(
        store.identity().is_err(),
        "a file this version cannot read is not none"
    );
    assert!(
        dir.join("identity.json.bad").is_file(),
        "a copy is kept beside it"
    );
    let identity = Identity {
        unique_id: "new".into(),
        certificate_pem: "cert".into(),
        private_key_pem: "key".into(),
    };
    assert!(
        store.save_identity(&identity).is_err(),
        "no new identity is written over it"
    );
    assert_eq!(
        std::fs::read(dir.join("identity.json")).unwrap(),
        damaged,
        "the pairing key stays as it was"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Up to 8.1.1 Overlay opacity was a share of the panel's own 80 %. What was chosen then looks the same
/// now, in the main settings, a PC's, a game's and a profile's, and is converted only once.
#[test]
fn an_earlier_overlay_opacity_looks_the_same_in_every_layer() {
    let dir = std::env::temp_dir().join(format!("nightjar-opacity-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();
    assert_eq!(Settings::default().overlay_panel_opacity, 80);
    // 8.1.1 saved its default with every other setting.
    std::fs::write(
        dir.join("settings.json"),
        r#"{"settings_version":5,"overlay_opacity":100}"#,
    )
    .unwrap();
    assert_eq!(store.settings().overlay_panel_opacity, 80);
    std::fs::write(
        dir.join("settings.json"),
        r#"{"settings_version":5,"overlay_opacity":50}"#,
    )
    .unwrap();
    let mut settings = store.settings();
    assert_eq!(settings.overlay_panel_opacity, 40);
    store.save_settings(&settings).unwrap();
    assert_eq!(store.settings(), settings, "a second load changes nothing");
    settings.overlay_panel_opacity = 100;
    store.save_settings(&settings).unwrap();
    assert_eq!(store.settings().overlay_panel_opacity, 100, "solid stays");
    let file: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        file.get("overlay_opacity"),
        None,
        "8.1.1 finds none and shows its own default, which looks as the overlay did"
    );

    let hosts = serde_json::json!([{"name": "Desk", "settings": {"overlay_opacity": 100},
        "app_settings": {"id:7": {"overlay_opacity": 20}, "id:8": {"overlay_opacity": 50, "overlay_panel_opacity": 95}}}]);
    std::fs::write(dir.join("hosts.json"), hosts.to_string()).unwrap();
    let hosts = store.hosts();
    let own = |layer: &Overrides| serde_json::to_value(layer).unwrap();
    assert_eq!(
        own(hosts[0].settings.as_ref().unwrap()),
        serde_json::json!({"overlay_panel_opacity": 80})
    );
    assert_eq!(
        own(hosts[0].app_settings("", 7).unwrap()),
        serde_json::json!({"overlay_panel_opacity": 20}),
        "not below the lowest step"
    );
    assert_eq!(
        own(hosts[0].app_settings("", 8).unwrap()),
        serde_json::json!({"overlay_panel_opacity": 95}),
        "a value saved by this version wins"
    );
    let profile: Overrides = serde_json::from_str(r#"{"overlay_opacity":75,"fps":60}"#).unwrap();
    assert_eq!(
        own(&profile),
        serde_json::json!({"overlay_panel_opacity": 60, "fps": 60})
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Settings saved before "Sharper colored text", the shared value lists and the merged
/// Controllers choice read on, in every layer, and a second load changes nothing.
#[test]
fn earlier_settings_read_as_the_merged_choices_in_every_layer() {
    let dir = std::env::temp_dir().join(format!("nightjar-merged-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();
    // Main settings: retired `experimental_packed_444` folds into `prefer_yuv444`, plus shared lists.
    std::fs::write(dir.join("settings.json"), r#"{"experimental_packed_444":true,"network_grace_ms":12000,"quality_min_short_edge":256,"quality_min_fps":75,"controllers":false,"mic_gain":1000}"#).unwrap();
    let settings = store.settings();
    assert!(
        settings.prefer_yuv444,
        "retired experimental_packed_444 folds into prefer_yuv444"
    );
    assert_eq!(
        (
            settings.network_grace_ms,
            settings.quality_min_short_edge,
            settings.quality_min_fps
        ),
        (15_000, 360, 60)
    );
    assert_eq!(settings.mic_gain, 400);
    assert!(
        !settings.controllers && settings.multi_controller,
        "Controllers off stays Off; a player each comes back with it"
    );
    store.save_settings(&settings).unwrap();
    assert_eq!(store.settings(), settings, "a second load changes nothing");
    // The defaults stay as they were: 3 s reads as Off and is kept.
    let defaults = Settings::default();
    let mut migrated = defaults.clone();
    migrated.migrate();
    assert_eq!(migrated, defaults);
    assert_eq!(
        (
            defaults.network_grace_ms,
            defaults.quality_min_short_edge,
            defaults.quality_min_fps
        ),
        (3000, 720, 30)
    );
    assert!(!defaults.prefer_yuv444 && defaults.controllers && defaults.multi_controller);
    // A PC's, a game's and a profile's own values: retired experimental_packed_444 folds into prefer_yuv444.
    let layer = |json: &str| -> Overrides { serde_json::from_str(json).unwrap() };
    let packed = layer(r#"{"experimental_packed_444":true}"#);
    assert!(packed.has(&["prefer_yuv444"]) && packed.apply(&Settings::default()).prefer_yuv444);
    let off = layer(r#"{"prefer_yuv444":false}"#);
    let on = Settings {
        prefer_yuv444: true,
        ..Settings::default()
    };
    let applied = off.apply(&on);
    assert!(
        !applied.prefer_yuv444,
        "a layer's Off wins over the main Automatic"
    );
    let neither = layer(r#"{"fps":120}"#);
    assert!(
        !neither.has(&SHARP_COLOR_KEYS) && neither.apply(&on).prefer_yuv444,
        "inherited"
    );
    assert_eq!(
        layer(r#"{"network_grace_ms":5000}"#)
            .apply(&Settings::default())
            .network_grace_ms,
        5000,
        "Off as stored"
    );
    assert_eq!(
        layer(r#"{"quality_min_fps":15}"#)
            .apply(&Settings::default())
            .quality_min_fps,
        30
    );
    let hosts_file = serde_json::json!([{"name": "Desk", "settings": {"experimental_packed_444": true}, "app_settings": {"id:7": {"prefer_yuv444": true, "experimental_packed_444": false}}}]);
    std::fs::write(dir.join("hosts.json"), hosts_file.to_string()).unwrap();
    let hosts = store.hosts();
    let own = hosts[0].settings.as_ref().unwrap();
    assert_eq!(
        serde_json::to_value(own).unwrap(),
        serde_json::json!({"prefer_yuv444": true})
    );
    let game = hosts[0].app_settings("", 7).unwrap();
    assert_eq!(
        serde_json::to_value(game).unwrap(),
        serde_json::json!({"prefer_yuv444": true})
    );
    std::fs::write(dir.join("profiles.json"), r#"{"entries":[{"id":1,"name":"Travel","settings":{"prefer_yuv444":true,"network_grace_ms":40000}}]}"#).unwrap();
    let profile = &store.profiles().entries[0].settings;
    assert_eq!(
        serde_json::to_value(profile).unwrap(),
        serde_json::json!({"prefer_yuv444": true, "network_grace_ms": 30000})
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn fractional_v_sync_is_on_by_default_and_keeps_a_choice() {
    let old: Settings = serde_json::from_str(r#"{"vrr": false, "vsync": true}"#).unwrap();
    assert!(
        old.fractional_vsync,
        "on by default (client/docs/settings.md)"
    );
    let off: Settings = serde_json::from_str(r#"{"fractional_vsync": false}"#).unwrap();
    assert!(!off.fractional_vsync);
    let saved = serde_json::to_value(&off).unwrap();
    assert_eq!(
        saved["fractional_vsync"],
        serde_json::Value::Bool(false),
        "saved under its own name"
    );
}

#[test]
fn display_phase_lock_is_on_by_default_and_keeps_a_choice() {
    let old: Settings = serde_json::from_str(r#"{"vrr": false, "vsync": true}"#).unwrap();
    assert!(old.phase_lock, "on by default (client/docs/settings.md)");
    let off: Settings = serde_json::from_str(r#"{"phase_lock": false}"#).unwrap();
    assert!(!off.phase_lock);
    let saved = serde_json::to_value(&off).unwrap();
    assert_eq!(
        saved["phase_lock"],
        serde_json::Value::Bool(false),
        "saved under its own name"
    );
}

#[test]
fn native_metalfx_settings_roundtrip_without_requesting_sdl_gpu_shaders() {
    let settings = Settings {
        upscaling: Upscaling::MetalFx,
        ..Settings::default()
    };
    assert_eq!(settings.gpu_need(), None);
    assert!(
        !settings.upscaling.is_shader(),
        "MetalFX does not use the sharpness shader setting"
    );
    let stored = serde_json::to_value(&settings).unwrap();
    assert_eq!(stored["upscaling"], "MetalFx");
    let restored: Settings = serde_json::from_value(stored).unwrap();
    assert_eq!(restored.upscaling, Upscaling::MetalFx);
    for (name, value) in [
        ("Bilinear", Upscaling::Bilinear),
        ("Fsr1", Upscaling::Fsr1),
        ("Sgsr1", Upscaling::Sgsr1),
        ("Ai", Upscaling::Ai),
    ] {
        assert_eq!(
            serde_json::from_value::<Upscaling>(serde_json::json!(name)).unwrap(),
            value
        );
    }
}

#[test]
fn pre_641_resolution_layers_do_not_inherit_main_native_scale() {
    let base = Settings {
        width: 0,
        height: 0,
        native_scale: 75,
        ..Settings::default()
    };
    let explicit: Overrides = serde_json::from_str(r#"{"width": 1920, "height": 1080}"#).unwrap();
    let applied_explicit = explicit.apply(&base);
    assert_eq!(
        (
            applied_explicit.width,
            applied_explicit.height,
            applied_explicit.native_scale
        ),
        (1920, 1080, 100)
    );

    let old_native: Overrides = serde_json::from_str(r#"{"width": 0, "height": 0}"#).unwrap();
    let applied_old_native = old_native.apply(&base);
    assert_eq!(
        (
            applied_old_native.width,
            applied_old_native.height,
            applied_old_native.native_scale
        ),
        (0, 0, 100)
    );

    let fps_only: Overrides = serde_json::from_str(r#"{"fps": 120}"#).unwrap();
    let applied_fps = fps_only.apply(&base);
    assert_eq!(
        (
            applied_fps.width,
            applied_fps.height,
            applied_fps.native_scale,
            applied_fps.fps
        ),
        (0, 0, 75, 120)
    );

    let scaled_layer: Overrides =
        serde_json::from_str(r#"{"width": 0, "height": 0, "native_scale": 50}"#).unwrap();
    assert_eq!(scaled_layer.apply(&base).native_scale, 50);
}

#[test]
fn unreadable_auxiliary_store_files_keep_their_place_and_bad_shortcuts_are_backed_up() {
    let dir = std::env::temp_dir().join(format!("nightjar-unreadable-aux-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    let store = Store::at(dir.clone()).unwrap();

    for name in [
        "window.json",
        "recent.json",
        "open_play.json",
        "favourites.json",
        "hidden-games.json",
        "shortcuts.json",
    ] {
        std::fs::create_dir(dir.join(name)).unwrap();
    }
    assert!(store.window_placement().is_none());
    assert!(
        store
            .save_window_placement(&crate::window_place_types::Placement::default())
            .is_err()
    );
    assert!(store.recents().is_empty());
    assert!(store.save_recents(&[]).is_err());
    assert_eq!(store.open_play(), OpenPlayState::default());
    assert!(store.save_open_play(&OpenPlayState::default()).is_err());
    assert!(store.favourites().is_empty());
    assert!(store.save_favourites(&[]).is_err());
    assert!(store.hidden_games().is_empty());
    assert!(store.save_hidden_games(&[]).is_err());
    assert!(store.shortcuts().data.is_empty());
    assert!(
        store
            .save_shortcuts(&crate::shortcuts::Shortcuts::default())
            .is_err()
    );

    let bad_dir = dir.join("bad-shortcuts");
    let bad_store = Store::at(bad_dir.clone()).unwrap();
    std::fs::write(bad_dir.join("shortcuts.json"), b"{not valid json").unwrap();
    assert!(bad_store.shortcuts().data.is_empty());
    assert!(
        bad_dir.join("shortcuts.json.bad").is_file(),
        "unparsable shortcuts keep a .bad copy"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn right_drag_camera_is_opt_in_for_existing_files_and_overrides() {
    let old: Settings = serde_json::from_str(r#"{"mouse_mode":"Automatic"}"#).unwrap();
    assert!(!old.right_drag_camera);
    let mut layer = Overrides::default();
    let enabled = Settings {
        right_drag_camera: true,
        ..old.clone()
    };
    layer.capture(&enabled, &["right_drag_camera"]);
    assert_eq!(layer.apply(&old), enabled);
    layer.clear(&["right_drag_camera"]);
    assert_eq!(layer.apply(&old), old);
}

#[test]
fn game_profile_is_local_to_a_pc_and_yields_to_one_start() {
    use crate::network_types::Kind;
    let mut pc: HostRecord =
        serde_json::from_str(r#"{"app_settings":{"uuid:a":{"fps":90}},"settings":{"fps":60}}"#)
            .unwrap();
    let mut profiles = Profiles {
        entries: vec![
            Profile::new(1, "Desk", Overrides::default()),
            Profile::new(
                2,
                "Couch",
                serde_json::from_str(r#"{"fps":30,"hdr":true}"#).unwrap(),
            ),
        ],
        automatic: true,
        wifi: Some(1),
        ..Default::default()
    };
    let choose = |pc: &HostRecord, profiles: &Profiles, once| {
        profiles
            .for_game(pc.app_profile("a", 7, "Game"), once, Kind::Wifi)
            .map(|p| p.id)
    };
    assert_eq!(choose(&pc, &profiles, None), Some(1));
    pc.save_app_profile("a", 7, "Game", Some(&profiles.entries[1]));
    let mut pc: HostRecord = serde_json::from_str(&serde_json::to_string(&pc).unwrap()).unwrap();
    assert_eq!(pc.app_profile("a", 8, "Game").map(|p| p.id), Some(2));
    assert_eq!(pc.app_profile("", 7, "Game").map(|p| p.id), Some(2));
    assert_eq!(pc.app_profile("b", 7, "Game"), None);
    assert_eq!(HostRecord::default().app_profile("a", 7, "Game"), None);
    assert_eq!(choose(&pc, &profiles, Some(1)), Some(1));
    profiles.entries[1].name = "Living room".into();
    assert_eq!(
        choose(&pc, &profiles, None),
        Some(1),
        "different profile after sync"
    );
    pc.rename_app_profile(2, "Couch", "Living room");
    let chosen = profiles
        .for_game(pc.app_profile("a", 7, "Game"), None, Kind::Wifi)
        .unwrap();
    assert_eq!(chosen.name, "Living room");
    let base = pc.settings(&chosen.apply(&Settings::default()));
    assert_eq!(base.fps, 60);
    assert_eq!(pc.app_settings("a", 7).unwrap().apply(&base).fps, 90);
    profiles.entries.pop();
    assert_eq!(choose(&pc, &profiles, None), Some(1));
    profiles
        .entries
        .push(Profile::new(3, "Living room", Overrides::default()));
    assert_eq!(choose(&pc, &profiles, None), Some(1));
    pc.save_app_profile("a", 7, "Game", None);
    assert!(!serde_json::to_string(&pc).unwrap().contains("app_profiles"));
}

#[test]
fn game_profile_reset_forgets_the_previous_number() {
    let mut pc = HostRecord::default();
    let p = Profile::new(2, "Desk", Overrides::default());
    pc.save_app_profile("stable", 7, "Game", Some(&p));
    pc.save_app_profile("other", 8, "Game", Some(&p));
    pc.save_app_profile("stable", 9, "Game", None);
    assert_eq!(pc.app_profile("", 7, "Game"), None);
    assert_eq!(pc.app_profile("other", 8, "Game").map(|p| p.id), Some(2));
}

#[test]
fn game_profile_numeric_ownership() {
    let mut pc = HostRecord::default();
    let cases = include_str!("../../../../../app/src/test/resources/game-profile-cases.txt");
    for line in cases.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let [action, uuid, id, title, name] = fields[..] else {
            panic!("{line}")
        };
        let uuid = if uuid == "-" { "" } else { uuid };
        let id = id.parse().unwrap();
        if action == "save" {
            let profile = (name != "-").then(|| Profile::new(1, name, Overrides::default()));
            pc.save_app_profile(uuid, id, title, profile.as_ref());
        } else {
            assert_eq!(
                pc.app_profile(uuid, id, title)
                    .map_or("-", |p| p.name.as_str()),
                name,
                "{line}"
            );
        }
    }
}

#[test]
fn shortcut_panel_follows_the_named_profile_and_game_layers() {
    use crate::network_types::Kind;
    use nightjar_policy::shortcut_panel::{Layout, Panel, Placement};
    let base = Settings::default();
    assert!(base.shortcut_panel.is_none());
    let mut drawing = base.clone();
    drawing.shortcut_panel = Some(Box::new(Panel {
        placement: Placement::Left,
        layouts: Layout::examples(|s| s),
        ..Default::default()
    }));
    let mut own = Overrides::default();
    own.capture(&drawing, &["shortcut_panel"]);
    let profiles = Profiles {
        entries: vec![
            Profile::new(1, "Game", Overrides::default()),
            Profile::new(2, "Drawing", own.clone()),
        ],
        ..Default::default()
    };
    let mut pc = HostRecord::default();
    pc.save_app_profile("", 7, "Sketch", Some(&profiles.entries[1]));
    drawing.shortcut_panel.as_mut().unwrap().selected = 1;
    own.capture(&drawing, &["shortcut_panel"]);
    pc.save_app_settings("", 7, own);
    let pc: HostRecord = serde_json::from_str(&serde_json::to_string(&pc).unwrap()).unwrap();
    let chosen = profiles
        .for_game(pc.app_profile("", 7, "Sketch"), None, Kind::Wifi)
        .unwrap();
    assert!(pc.app_profile("", 7, "Other").is_none());
    let from_profile = chosen.apply(&base);
    assert_eq!(
        from_profile
            .shortcut_panel
            .as_ref()
            .unwrap()
            .active()
            .unwrap()
            .name,
        "Photoshop"
    );
    let game = pc.app_settings("", 7).unwrap().apply(&from_profile);
    assert_eq!(game.shortcut_panel, drawing.shortcut_panel);
    assert!(base.shortcut_panel.is_none());
}
