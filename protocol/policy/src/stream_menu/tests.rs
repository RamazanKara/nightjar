use super::*;
use crate::control_center::{self, Gates};

#[test]
fn live_bitrate_has_one_mode_and_only_the_choices_this_stream_can_take() {
    use LiveBitrate::*;
    for (can_auto, active, kept, selected, choices) in [
        (false, false, None, Manual, vec![Manual]),
        (true, false, None, Manual, vec![Auto, Manual]),
        (false, true, None, Auto, vec![Auto, Manual]),
        (false, false, Some(false), Manual, vec![Manual, Keep]),
        (false, false, Some(true), Keep, vec![Manual, Keep]),
        (true, true, Some(true), Auto, vec![Auto, Manual, Keep]),
        (true, false, Some(true), Keep, vec![Auto, Manual, Keep]),
    ] {
        let editor = BitrateEditor::new(can_auto, active, kept);
        assert_eq!(editor.selected, selected);
        assert_eq!(editor.choices().collect::<Vec<_>>(), choices);
        let request = serde_json::json!({
            "op": "bitrate_editor", "can_auto": can_auto, "automatic": active, "kept": kept,
        });
        let reply: serde_json::Value =
            serde_json::from_str(&json::call(&request.to_string())).unwrap();
        assert_eq!(
            reply["ok"],
            serde_json::json!({"selected": selected, "choices": choices})
        );
    }
}

/// Android's setting lists every choice, in the menu's order, under the tile's own name.
#[test]
fn androids_button_setting_offers_every_assignable_tile() {
    let xml = include_str!("../../../../app/src/main/res/values/stream_menu_buttons.xml");
    let items = |array: &str| -> Vec<String> {
        let body = xml
            .split(&format!("name=\"{array}\""))
            .nth(1)
            .unwrap()
            .split("</string-array>")
            .next()
            .unwrap();
        body.split("<item>")
            .skip(1)
            .map(|item| item.split("</item>").next().unwrap().to_string())
            .collect()
    };
    let tiles: Vec<&Tile> = TILES
        .iter()
        .filter(|tile| assignable(tile))
        .filter(|tile| tile.id != "rate_change")
        .collect();
    let mut values = vec!["default".to_string(), NO_TILE.to_string()];
    values.extend(tiles.iter().map(|tile| tile.id.to_string()));
    assert_eq!(items("stream_menu_button_values"), values);
    let mut names = vec![
        "@string/stream_menu_button_default".to_string(),
        "@string/stream_menu_button_none".to_string(),
    ];
    names.extend(
        tiles
            .iter()
            .map(|tile| format!("@string/stream_tile_{}", tile.label.unwrap().key)),
    );
    assert_eq!(items("stream_menu_button_names"), names);
}

#[test]
fn a_button_runs_the_tile_the_user_chose_for_it() {
    let offers = [
        Offer::action("keyboard"),
        Offer::switch("controller_mouse", false),
        Offer::switch("overlay", false),
        Offer::action("shortcuts"),
        Offer::action("bitrate"),
        Offer::action("disconnect"),
        Offer::action("reconnect"),
    ];
    let buttons = Buttons::from([
        (Hotkey::Y, "bitrate".to_string()),
        (Hotkey::X, NO_TILE.to_string()),
        (Hotkey::Lb, "disconnect".to_string()),
    ]);
    let dock = control_center::dock(&offers, Some(0), &buttons, &Gates::default()).unwrap();
    assert_eq!(dock.buttons.get(&Hotkey::Y), Some(&"bitrate"));
    assert_eq!(dock.buttons.get(&Hotkey::X), None);
    assert_eq!(dock.buttons.get(&Hotkey::Lb), Some(&"disconnect"));
    assert_eq!(dock.buttons.get(&Hotkey::Rb), Some(&"overlay"));
}

#[test]
fn a_button_cannot_be_given_what_the_menu_does_not_show_on_its_first_page() {
    let offers = [Offer::action("keyboard"), Offer::action("reconnect")];
    for id in [
        "reconnect",
        "more",
        "close",
        "rate_change",
        "from_a_later_version",
    ] {
        let buttons = Buttons::from([(Hotkey::Y, id.to_string())]);
        let resolved = resolve_buttons(&offers, &buttons).unwrap();
        assert_eq!(resolved[&Hotkey::Y], "keyboard", "{id}");
    }
    // A tile this stream does not offer leaves the button doing nothing, not something else.
    let buttons = Buttons::from([(Hotkey::Y, "zoom".to_string())]);
    assert_eq!(
        resolve_buttons(&offers, &buttons).unwrap().get(&Hotkey::Y),
        None
    );
    // Quality is whichever tile this stream has for it.
    let offers = [Offer::action("rate_change")];
    let buttons = Buttons::from([(Hotkey::Rb, "bitrate".to_string())]);
    assert_eq!(
        resolve_buttons(&offers, &buttons).unwrap()[&Hotkey::Rb],
        "rate_change"
    );
}

#[test]
fn folded_control_center_tiles_map_legacy_saved_buttons_and_wheel_slots() {
    use crate::wheel_slots::Slot;
    assert_eq!(saved_choice("image_clipboard_send"), "clipboard_send");
    assert_eq!(saved_choice("image_clipboard_receive"), "clipboard_receive");
    assert_eq!(saved_choice("zoom_reset"), "zoom");
    assert_eq!(saved_choice("stream_health"), "overlay_page");
    assert_eq!(saved_choice("export_statistics"), "overlay_page");

    let offers = [
        Offer::action("clipboard_send"),
        Offer::action("clipboard_receive"),
        Offer::switch("zoom", false),
        Offer::action("overlay_page"),
    ];
    let buttons = Buttons::from([
        (Hotkey::Y, "image_clipboard_send".to_string()),
        (Hotkey::X, "image_clipboard_receive".to_string()),
        (Hotkey::Lb, "zoom_reset".to_string()),
        (Hotkey::Rb, "stream_health".to_string()),
    ]);
    let resolved = resolve_buttons(&offers, &buttons).unwrap();
    assert_eq!(resolved.get(&Hotkey::Y), Some(&"clipboard_send"));
    assert_eq!(resolved.get(&Hotkey::X), Some(&"clipboard_receive"));
    assert_eq!(resolved.get(&Hotkey::Lb), Some(&"zoom"));
    assert_eq!(resolved.get(&Hotkey::Rb), Some(&"overlay_page"));

    assert_eq!(
        Slot::parse("tile:image_clipboard_send"),
        Some(Slot::Tile("clipboard_send"))
    );
    assert_eq!(
        Slot::parse("tile:image_clipboard_receive"),
        Some(Slot::Tile("clipboard_receive"))
    );
    assert_eq!(Slot::parse("tile:zoom_reset"), Some(Slot::Tile("zoom")));
    assert_eq!(
        Slot::parse("tile:export_statistics"),
        Some(Slot::Tile("overlay_page"))
    );
}

/// The native Close game and the classic Quit both read Quit game, so a button's setting has one
/// Quit game, and it runs whichever the stream offers; a saved close_game still works.
#[test]
fn quit_game_is_one_choice_and_runs_whichever_way_the_stream_offers() {
    let close = tile("close_game").unwrap();
    assert!(!assignable(close), "one Quit game in the setting");
    assert_eq!(saved_choice("close_game"), "quit_game");
    assert_eq!(saved_choice("overlay"), "overlay");
    for (offered, runs) in [("quit_game", "quit_game"), ("close_game", "close_game")] {
        let offers = [
            Offer::action("keyboard"),
            Offer::action("disconnect"),
            Offer::action(offered),
        ];
        for chosen in ["quit_game", "close_game"] {
            let resolved =
                resolve_buttons(&offers, &Buttons::from([(Hotkey::Lb, chosen.to_string())]))
                    .unwrap();
            assert_eq!(
                resolved.get(&Hotkey::Lb),
                Some(&runs),
                "{chosen} with {offered} offered"
            );
        }
    }
    let offers = [Offer::action("keyboard")];
    let resolved = resolve_buttons(
        &offers,
        &Buttons::from([(Hotkey::Lb, "quit_game".to_string())]),
    )
    .unwrap();
    assert_eq!(
        resolved.get(&Hotkey::Lb),
        None,
        "no way to quit offered: the button does nothing"
    );
}

#[test]
fn two_buttons_on_one_tile_show_the_first_and_both_run_it() {
    let offers = [Offer::switch("overlay", false)];
    let dock = control_center::dock(
        &offers,
        None,
        &Buttons::from([(Hotkey::Y, "overlay".to_string())]),
        &Gates::default(),
    )
    .unwrap();
    assert_eq!(
        dock.page(control_center::Module::Quick).unwrap().cards[0],
        Cell::Tile {
            id: "overlay",
            on: Some(false),
            hotkey: Some(Hotkey::Y)
        }
    );
    assert_eq!(
        dock.hotkey(Hotkey::Y),
        Some((control_center::Module::Quick, 0))
    );
    assert_eq!(
        dock.hotkey(Hotkey::Rb),
        Some((control_center::Module::Quick, 0))
    );
}

#[test]
fn hotkeys_reach_only_offered_tiles() {
    let dock = control_center::dock(
        &[Offer::switch("overlay", false), Offer::action("shortcuts")],
        Some(0),
        &Buttons::new(),
        &Gates::default(),
    )
    .unwrap();
    assert_eq!(
        dock.hotkey(Hotkey::Rb),
        Some((control_center::Module::Quick, 0))
    );
    assert_eq!(
        dock.hotkey(Hotkey::Lb),
        Some((control_center::Module::Quick, 1))
    );
    assert_eq!(dock.hotkey(Hotkey::Y), None);
    assert_eq!(dock.hotkey(Hotkey::X), None);
    // Each button belongs to one tile.
    for key in Hotkey::ALL {
        assert_eq!(
            TILES.iter().filter(|t| t.hotkey == Some(key)).count(),
            1,
            "{key:?}"
        );
    }
    assert!(
        TILES
            .iter()
            .filter(|t| t.hotkey.is_some())
            .all(|t| t.place == Place::Grid)
    );
}

#[test]
fn unknown_or_reserved_offers_are_refused() {
    assert_eq!(
        resolve_buttons(&[Offer::action("teleport")], &Buttons::new()),
        Err(UnknownTile("teleport".into()))
    );
    assert_eq!(
        resolve_buttons(&[Offer::action("more")], &Buttons::new()),
        Err(UnknownTile("more".into()))
    );
    assert_eq!(
        resolve_buttons(&[Offer::action(CLOSE)], &Buttons::new()),
        Err(UnknownTile(CLOSE.into()))
    );
    let mut seen = std::collections::HashSet::new();
    assert!(
        TILES.iter().all(|t| seen.insert(t.id)),
        "a tile listed twice"
    );
}

#[test]
fn json_calls_answer_or_name_the_error() {
    let answer: serde_json::Value = serde_json::from_str(&json::call("not json")).unwrap();
    assert_eq!(answer["error"], "invalid");

    let answer: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"validate","name":"Snip","keys":["win","Shift","s"]}"#,
    ))
    .unwrap();
    assert_eq!(answer["ok"], serde_json::json!(["WIN", "SHIFT", "S"]));
    let answer: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"validate","name":"Twice","keys":["CTRL","CTRL_LEFT"]}"#,
    ))
    .unwrap();
    assert_eq!(
        (answer["error"].as_str(), answer["detail"].as_str()),
        (Some("repeated_key"), Some("CTRL_LEFT"))
    );
    let answer: serde_json::Value =
        serde_json::from_str(&json::call(r#"{"op":"validate","name":" ","keys":["A"]}"#)).unwrap();
    assert_eq!(answer["error"], "bad_name");

    let answer: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"built_ins","saved":[["ALT","TAB"],["NOPE"]]}"#,
    ))
    .unwrap();
    let built: Vec<_> = answer["ok"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        built,
        [
            "task_manager",
            "close_window",
            "start_menu",
            "show_desktop",
            "game_bar",
            "record_that",
            "security_screen"
        ]
    );
    assert_eq!(answer["ok"][0]["label"], "Ctrl + Shift + Esc");

    let answer: serde_json::Value =
        serde_json::from_str(&json::call(r#"{"op":"picker"}"#)).unwrap();
    assert_eq!(
        answer["ok"].as_array().unwrap().len(),
        shortcuts::PICKER.len()
    );
    assert_eq!(
        answer["ok"][0],
        serde_json::json!({"key": "CTRL", "label": "Ctrl", "modifier": true})
    );
    let answer: serde_json::Value =
        serde_json::from_str(&json::call(r#"{"op":"chord_label","keys":["ALT","F4"]}"#)).unwrap();
    assert_eq!(answer["ok"], "Alt + F4");

    let answer: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"mode_line","width":2560,"height":1440,"fps":144,"format":512,"hdr":true}"#,
    ))
    .unwrap();
    assert_eq!(answer["ok"], "2560 × 1440 · 144 fps · HEVC HDR");
    let answer: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"mode_line","width":0,"height":0,"fps":0,"format":0,"hdr":false}"#,
    ))
    .unwrap();
    assert_eq!(answer, serde_json::json!({"ok": null}));
}

/// nightjar#63: a tile has one short name on both clients, so every tile the grid or its footer
/// can show has a label, one key always means the same words, and the words stay short.
#[test]
fn every_tile_in_the_grid_or_under_it_has_one_short_label() {
    for tile in TILES {
        match tile.place {
            Place::Grid => assert!(tile.label.is_some(), "{} has no label", tile.id),
            Place::More => assert_eq!(
                tile.label, None,
                "{}: a More row keeps the client's words",
                tile.id
            ),
            Place::Footer => {}
        }
    }
    for id in ["disconnect", "close_game", "quit_game", CLOSE, ADD] {
        assert!(label(id).is_some(), "{id}");
    }
    // The footer holds Disconnect and Quit game only; End session is a More row.
    assert_eq!(tile("end_host_session").map(|t| t.place), Some(Place::More));
    assert_eq!(label("end_host_session"), None);
    assert_eq!(
        label("bitrate"),
        label("rate_change"),
        "both change the quality"
    );
    // The native Close game and the classic Quit end the same game: one word for both.
    assert_eq!(
        label("close_game").map(|l| l.en),
        label("quit_game").map(|l| l.en)
    );
    assert_eq!(label("controller_mouse").map(|l| l.en), Some("Mouse"));
    assert_eq!(label("server_commands").map(|l| l.en), Some("PC commands"));
    assert_eq!(
        label("clipboard_receive").map(|l| l.en),
        Some("Get clipboard")
    );
    assert_eq!(label("reconnect"), None);
    assert_eq!(label("teleport"), None);
    let all = labels();
    for label in &all {
        let same: Vec<_> = TILES
            .iter()
            .filter_map(|t| t.label)
            .filter(|l| l.key == label.key)
            .collect();
        assert!(
            same.iter().all(|l| l == label),
            "{} names two texts",
            label.key
        );
        assert!(
            label
                .key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_'),
            "{} is not a resource name",
            label.key
        );
        assert!(
            label.en.chars().count() <= 20,
            "{:?} is too long for a tile",
            label.en
        );
        assert!(
            label.en.split(' ').count() <= 3,
            "{:?} takes more than two lines",
            label.en
        );
    }
    assert_eq!(
        all.len(),
        all.iter()
            .map(|l| l.key)
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
}

#[test]
fn the_labels_call_names_each_tile_s_key() {
    let answer: serde_json::Value =
        serde_json::from_str(&json::call(r#"{"op":"labels"}"#)).unwrap();
    assert_eq!(answer["ok"]["bitrate"], "quality");
    assert_eq!(answer["ok"]["rate_change"], "quality");
    assert_eq!(answer["ok"]["close"], "return");
    assert_eq!(answer["ok"]["add"], "add_shortcut");
    assert_eq!(answer["ok"]["quit_game"], "quit_game");
    assert!(answer["ok"].get("reconnect").is_none());
}

#[test]
fn mode_line_keeps_hdr_before_the_codec_when_the_line_is_long() {
    assert_eq!(
        mode_line(1920, 1080, 60, 0x0001, false).as_deref(),
        Some("1920 × 1080 · 60 fps · H.264")
    );
    assert_eq!(
        mode_line(2560, 1440, 144, 0x0200, true).as_deref(),
        Some("2560 × 1440 · 144 fps · HEVC HDR")
    );
    assert_eq!(
        mode_line(3840, 2160, 120, 0x1000, true).as_deref(),
        Some("3840 × 2160 · 120 fps · AV1 HDR")
    );
    assert_eq!(
        mode_line(3440, 1440, 120, 0x0001_0000, true).as_deref(),
        Some("3440 × 1440 · 120 fps · HDR")
    );
    assert_eq!(
        mode_line(3440, 1440, 120, 0x0200, true).as_deref(),
        Some("3440 × 1440 · 120 fps · HEVC HDR")
    );
    assert_eq!(
        mode_line(12288, 6480, 120, 0x0200, true).as_deref(),
        Some("12288 × 6480 · 120 fps · HDR")
    );
    assert_eq!(
        mode_line(3440, 1440, 120, 0x0200, false).as_deref(),
        Some("3440 × 1440 · 120 fps · HEVC")
    );
    assert_eq!(
        mode_line(1440, 2560, 60, 0, false).as_deref(),
        Some("1440 × 2560 · 60 fps")
    );
    assert_eq!(
        mode_line(1366, 768, 60, 0, false).as_deref(),
        Some("1366 × 768 · 60 fps")
    );
    assert_eq!(
        mode_line(7680, 4320, 60, 0x1000, false).as_deref(),
        Some("7680 × 4320 · 60 fps · AV1")
    );
    assert_eq!(mode_line(0, 1080, 60, 0x0200, false), None);
    assert_eq!(mode_line(1920, 1080, 0, 0x0200, false), None);
}

#[test]
fn stream_menu_json_calls_honor_host_platform_hints() {
    let mac_chord: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"chord_label","keys":["WIN","Q"],"host_platform":"macos"}"#,
    ))
    .unwrap();
    assert_eq!(mac_chord["ok"], "Cmd + Q");

    let linux_chord: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"chord_label","keys":["WIN","D"],"host_platform":"linux"}"#,
    ))
    .unwrap();
    assert_eq!(linux_chord["ok"], "Super + D");

    let mac_built_ins: serde_json::Value = serde_json::from_str(&json::call(
        r#"{"op":"built_ins","saved":[],"host_platform":"macos"}"#,
    ))
    .unwrap();
    let arr = mac_built_ins["ok"].as_array().unwrap();
    assert!(
        arr.iter()
            .any(|b| b["id"] == "switch_window" && b["label"] == "Cmd + Tab")
    );
    assert!(!arr.iter().any(|b| b["id"] == "game_bar"));

    let linux_picker: serde_json::Value =
        serde_json::from_str(&json::call(r#"{"op":"picker","host_platform":"linux"}"#)).unwrap();
    let win_cap = linux_picker["ok"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["key"] == "WIN")
        .unwrap();
    assert_eq!(win_cap["label"], "Super");
}
