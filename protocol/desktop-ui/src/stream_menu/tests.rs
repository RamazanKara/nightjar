use super::*;

fn test_dock(a: &Available, saved: usize) -> Dock {
    dock(
        a,
        saved,
        &model::Buttons::new(),
        &Gates {
            quick_suspend: a.suspend.is_some(),
            ..Gates::default()
        },
    )
}

fn dock_tile_id(d: &Dock, module: Module, index: usize) -> Option<&'static str> {
    match d.page(module)?.cards.get(index)? {
        Cell::Tile { id, .. } => Some(*id),
        _ => None,
    }
}

#[test]
fn a_button_runs_a_way_out_or_a_tile_the_user_gave_it() {
    let buttons = model::Buttons::from([
        (Hotkey::Y, "close_game".to_owned()),
        (Hotkey::X, "disconnect".to_owned()),
        (Hotkey::Lb, "microphone".to_owned()),
        (Hotkey::Rb, model::NO_TILE.to_owned()),
    ]);
    let menu = dock(&everything(), 0, &buttons, &Gates::default());
    assert_eq!(
        dock_button_leave(&menu, Hotkey::Y),
        Some(Leave::Exit(HostExit::CloseGame))
    );
    assert_eq!(dock_button_leave(&menu, Hotkey::X), Some(Leave::Disconnect));
    assert_eq!(dock_button_leave(&menu, Hotkey::Lb), None);
    assert_eq!(
        menu.hotkey(Hotkey::Lb)
            .and_then(|(m, i)| dock_tile_id(&menu, m, i)),
        Some("microphone")
    );
    assert_eq!(dock_button_leave(&menu, Hotkey::Rb), None);
    assert_eq!(menu.hotkey(Hotkey::Rb), None);
    assert_eq!(Page::ConfirmDisconnect.title(), tr("Leave"));
}

#[test]
fn a_button_whose_tile_is_not_offered_is_not_taken_by_the_menu() {
    let buttons = model::Buttons::from([
        (Hotkey::Lb, "microphone".to_owned()),
        (Hotkey::Rb, model::NO_TILE.to_owned()),
    ]);
    let without_mic = Available {
        microphone: None,
        ..everything()
    };
    let offered: Vec<Hotkey> = dock(&without_mic, 0, &buttons, &Gates::default())
        .buttons
        .keys()
        .copied()
        .collect();
    assert_eq!(
        offered_hotkey(MenuNavButton::LeftShoulder, &offered),
        None,
        "no microphone tile to run"
    );
    assert_eq!(
        offered_hotkey(MenuNavButton::RightShoulder, &offered),
        None,
        "set to nothing"
    );
    let offered: Vec<Hotkey> = dock(&everything(), 0, &buttons, &Gates::default())
        .buttons
        .keys()
        .copied()
        .collect();
    assert_eq!(
        offered_hotkey(MenuNavButton::LeftShoulder, &offered),
        Some(Hotkey::Lb)
    );
    assert_eq!(offered_hotkey(MenuNavButton::South, &offered), None);
}

#[test]
fn every_choice_for_a_button_is_one_the_desktop_can_draw_and_run() {
    let a = everything();
    for (id, name) in ASSIGNABLE {
        assert!(!tr(name).is_empty());
        if leave(id).is_none() {
            assert_eq!(label(id), tr(name), "{id}");
        }
        let tile = model::TILES.iter().find(|tile| tile.id == id).unwrap();
        assert!(model::assignable(tile), "{id}");
    }
    // Nothing the desktop offers as a card is missing from the list.
    let menu = test_dock(&a, 0);
    for page in &menu.pages {
        for cell in &page.cards {
            if let Cell::Tile { id, .. } = cell {
                // Pausing the game is never a button's (model::assignable).
                let pauses = *id == "suspend_game" || *id == "resume_game";
                assert!(
                    pauses || ASSIGNABLE.iter().any(|(tile, _)| tile == id),
                    "{id}"
                );
            }
        }
    }
}

fn everything() -> Available {
    Available {
        keyboard: false,
        pc_keyboard: true,
        magnifier: Some(true),
        mouse: Some(true),
        overlay: true,
        shortcuts: true,
        microphone: Some(false),
        quality: true,
        clipboard: true,
        image_clipboard: true,
        commands: true,
        session: true,
        host_audio: true,
        controller_audio: true,
        usb: true,
        controller_settings: true,
        guests: true,
        split_screen: false,
        suspend: Some(false),
        dvr: None,
        party_audio: false,
        exits: vec![HostExit::End, HostExit::CloseGame],
        ..Default::default()
    }
}

/// The controller editor is offered only where Nightjar stays open after the stream to show it.
#[test]
fn controller_settings_needs_an_app_that_stays_open() {
    let has = |a: &Available| {
        offers(a)
            .iter()
            .any(|offer| offer.id == "controller_settings")
    };
    assert!(has(&everything()));
    assert!(!has(&Available {
        controller_settings: false,
        ..everything()
    }));
}

/// A shortcut file from Android can hold keys the caps lack (F13, the right Ctrl): they get caps of their own,
/// and taking one out leaves the rest to save.
#[test]
fn keys_the_picker_lacks_get_caps_of_their_own_and_can_be_taken_out() {
    let file = r#"{"version":1,"data":[{"id":"a","name":"Old","keys":["CTRL_RIGHT","F13","A"]}]}"#;
    let mut saved = Shortcuts::parse(file).unwrap();
    let mut draft = Draft::edit(&saved.data[0]);
    assert_eq!(extra_keys(&draft.keys), ["CTRL_RIGHT", "F13"]);
    draft.toggle("F13");
    assert_eq!(extra_keys(&draft.keys), ["CTRL_RIGHT"]);
    assert!(draft.save(&mut saved));
    assert_eq!(saved.data[0].keys, ["CTRL_RIGHT", "A"]);
}

/// A shortcut named after its keys says them once: the menu showed "Caps Lock / Caps Lock".
#[test]
fn a_shortcut_named_after_its_keys_shows_no_key_line() {
    assert_eq!(keys_under("Caps Lock", &["CAPS_LOCK".into()]), None);
    assert_eq!(
        keys_under("Snip", &["WIN".into(), "SHIFT".into(), "S".into()]).as_deref(),
        Some("Win + Shift + S")
    );
}

#[test]
fn every_desktop_offer_is_a_tile_the_model_knows_with_a_label() {
    let d = test_dock(&everything(), 1);
    let ids: Vec<_> = d
        .pages
        .iter()
        .flat_map(|p| p.cards.iter())
        .filter_map(|cell| match cell {
            Cell::Tile { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    for expected in [
        "pc_keyboard",
        "controller_mouse",
        "overlay",
        "shortcuts",
        "microphone",
        "bitrate",
        "clipboard_send",
        "clipboard_receive",
        "server_commands",
        "native_page",
        "suspend_game",
    ] {
        assert!(ids.contains(&expected), "missing {expected} in {ids:?}");
    }
    for id in ids {
        assert!(!label(id).is_empty());
    }
    let quick = d.page(Module::Quick).unwrap();
    // The shortcut library has its own page, including Add and Edit. Long saved lists must
    // never bury the runtime controls on Quick.
    assert_eq!(quick.cards.len(), 3);
    for (index, id) in ["controller_mouse", "overlay", "shortcuts"]
        .iter()
        .enumerate()
    {
        assert_eq!(dock_tile_id(&d, Module::Quick, index), Some(*id));
    }
    let pc = d.page(Module::Pc).unwrap();
    assert!(matches!(
        pc.cards[0],
        Cell::Tile {
            id: "clipboard_send",
            ..
        }
    ));
    assert!(matches!(
        pc.cards[1],
        Cell::Tile {
            id: "clipboard_receive",
            ..
        }
    ));
    assert!(
        !pc.rows.contains(&"image_clipboard_send") && !pc.rows.contains(&"image_clipboard_receive")
    );
    let picture = d.page(Module::Picture).expect("Picture module");
    assert!(picture.cards.iter().any(|cell| matches!(
        cell,
        Cell::Tile {
            id: "overlay_page",
            ..
        }
    )));
    assert_eq!(d.footer, ["close", "disconnect", "close_game"]);
    let rows: Vec<_> = d
        .pages
        .iter()
        .flat_map(|p| p.rows.iter().copied())
        .collect();
    for expected in [
        "picture",
        "night_mode",
        "usb_devices",
        "controller_settings",
        "guests",
        "controller_audio",
        "help",
        "reconnect",
        "end_host_session",
    ] {
        assert!(
            rows.contains(&expected),
            "missing row {expected} in {rows:?}"
        );
    }
    for built_in in format::BUILT_INS {
        assert!(!built_in_label(built_in.id).is_empty());
    }
}

/// Android's `stream_tile_<key>` strings in one language's folder (`values`, `values-de`).
fn android_tile_labels(folder: &str) -> std::collections::HashMap<String, String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../app/src/main/res")
        .join(folder)
        .join("strings_stream_menu.xml");
    let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    xml.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("<string name=\"stream_tile_")?;
            let (key, rest) = rest.split_once("\">")?;
            let text = rest
                .strip_suffix("</string>")?
                .replace("\\'", "'")
                .replace("&amp;", "&");
            Some((key.to_owned(), text))
        })
        .collect()
}

/// nightjar#63: a tile has the same short name on the desktop and on Android, in English and in
/// German: the model's label, and Android's string for its key.
#[test]
fn the_desktop_names_each_tile_as_the_model_and_android_do() {
    use crate::strings::{Lang, en, with_lang};
    let d = test_dock(&everything(), 0);
    let mut named: Vec<(&str, &str)> = d
        .pages
        .iter()
        .flat_map(|p| p.cards.iter())
        .filter_map(|cell| match cell {
            Cell::Tile { id, .. } => Some(*id),
            _ => None,
        })
        .map(|id| (id, with_lang(Lang::En, || label(id))))
        .collect();
    named.push((model::ADD, en("Add shortcut")));
    named.push((model::CLOSE, en("Return to stream")));
    named.push(("disconnect", en("Leave")));
    named
        .extend([HostExit::CloseGame, HostExit::QuitApp].map(|exit| (exit_id(exit), exit.label())));
    let (english, german) = (
        android_tile_labels("values"),
        android_tile_labels("values-de"),
    );
    for (id, text) in named {
        let model = model::label(id).unwrap_or_else(|| panic!("{id} has no label in the model"));
        assert_eq!(
            text, model.en,
            "{id}: the desktop's English differs from the model's"
        );
        assert_eq!(
            english.get(model.key).map(String::as_str),
            Some(model.en),
            "{id}: Android's stream_tile_{}",
            model.key
        );
        let desktop = with_lang(Lang::De, || tr(text).to_owned());
        assert_eq!(
            german.get(model.key),
            Some(&desktop),
            "{id}: Android's German stream_tile_{}",
            model.key
        );
    }
    for label in model::labels() {
        assert_eq!(
            english.get(label.key).map(String::as_str),
            Some(label.en),
            "Android has no stream_tile_{}",
            label.key
        );
    }
    // The native Close game and the classic Quit end the same game: one word for both, in every
    // language on both clients.
    assert_eq!(HostExit::CloseGame.label(), HostExit::QuitApp.label());
    let res = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src/main/res");
    let mut locales = 0;
    for dir in std::fs::read_dir(&res).unwrap().flatten() {
        let folder = dir.file_name().into_string().unwrap();
        if !dir.path().join("strings_stream_menu.xml").exists() {
            continue;
        }
        let android = android_tile_labels(&folder);
        assert_eq!(
            android.get("close_game"),
            android.get("quit_game"),
            "{folder}: Android's two ways to quit the game"
        );
        // One wording per language for quitting a game: the menu's tiles, its confirmation, the game
        // page and the app list's Quit, on Android and in the desktop's table.
        let mut xml = std::fs::read_to_string(dir.path().join("strings_stream_menu.xml")).unwrap();
        xml += &std::fs::read_to_string(dir.path().join("strings.xml")).unwrap_or_default();
        let text = |name: &str| {
            xml.lines().find_map(|line| {
                line.trim()
                    .strip_prefix(&format!("<string name=\"{name}\">"))?
                    .strip_suffix("</string>")
                    .map(str::to_owned)
            })
        };
        let code = folder
            .strip_prefix("values-")
            .map(|code| code.replace("-r", "-"))
            .unwrap_or_else(|| "en".to_owned());
        let lang = crate::strings::from_code(&code)
            .unwrap_or_else(|| panic!("{folder} is no desktop language"));
        let desktop = with_lang(lang, || tr("Quit game").to_owned());
        if folder == "values" {
            assert_eq!(desktop, "Quit game");
        }
        assert_eq!(
            android.get("quit_game"),
            text("stream_quit_game").as_ref(),
            "{folder}: the tile and the confirmation word it alike"
        );
        assert_eq!(
            android.get("quit_game"),
            Some(&desktop),
            "{folder}: Android and the desktop word it alike"
        );
        for name in [
            "stream_tile_close_game",
            "stream_tile_quit_game",
            "stream_close_game",
            "stream_quit_game",
            "applist_menu_quit",
        ] {
            assert_eq!(
                text(name).as_deref(),
                Some(desktop.as_str()),
                "{folder}: {name} words Quit game otherwise"
            );
        }
        locales += 1;
    }
    assert!(locales >= 14, "{locales} locales");
    for lang in Lang::all() {
        assert_eq!(
            with_lang(lang, || tr(HostExit::CloseGame.label())),
            with_lang(lang, || tr(HostExit::QuitApp.label())),
            "{lang:?}"
        );
    }
}

/// nightjar#63: every way out the model may put in the footer runs on the desktop (no footer ID
/// it cannot draw), Disconnect first and Quit game after it. End session, which leaves the game
/// running, is Power's row instead of a third way out beside them.
#[test]
fn every_way_out_the_desktop_offers_runs_from_the_footer() {
    for exits in [
        vec![],
        vec![HostExit::QuitApp],
        vec![HostExit::End, HostExit::QuitApp],
        vec![HostExit::End, HostExit::CloseGame],
    ] {
        let d = test_dock(
            &Available {
                exits: exits.clone(),
                ..everything()
            },
            0,
        );
        let leaves: Vec<_> = d
            .footer
            .iter()
            .map(|id| leave(id).unwrap_or_else(|| panic!("{id} has no way to run")))
            .collect();
        let want: Vec<_> = [Leave::Close, Leave::Disconnect]
            .into_iter()
            .chain(
                exits
                    .iter()
                    .copied()
                    .filter(|e| *e != HostExit::End)
                    .map(Leave::Exit),
            )
            .collect();
        assert_eq!(leaves, want);
        let has_end = d
            .page(Module::Power)
            .is_some_and(|p| p.rows.contains(&"end_host_session"));
        assert_eq!(has_end, exits.contains(&HostExit::End), "{exits:?}");
    }
    assert_eq!(
        leave("end_session"),
        None,
        "a remote monitor's End session is Android's"
    );
    for exit in [HostExit::CloseGame, HostExit::QuitApp] {
        assert_eq!(
            model::tile(exit_id(exit)).map(|t| t.place),
            Some(model::Place::Footer)
        );
    }
    assert_eq!(
        model::tile(exit_id(HostExit::End)).map(|t| t.place),
        Some(model::Place::More)
    );
}

/// One frame in a fixed-width panel: each named widget's place, and the focused one's name.
fn frame(
    ctx: &egui::Context,
    add: impl FnOnce(&mut Ui),
) -> (Vec<(String, egui::Rect)>, Option<String>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let mut add = Some(add);
    let mut output = ctx.run_ui(input, |ui| {
        egui::Window::new("Control Center")
            .id(egui::Id::unique("footer-test"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .min_width(412.0)
            .max_width(412.0)
            .show(ui.ctx(), |ui| {
                ui.set_width(412.0);
                (add.take().unwrap())(ui);
            });
    });
    output.textures_delta.clear();
    let tree = output
        .platform_output
        .accesskit_update
        .expect("AccessKit is on");
    let focus = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .and_then(|(_, n)| n.label())
        .map(str::to_owned);
    let nodes = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((
                n.label()?.to_owned(),
                egui::Rect::from_min_max(
                    egui::pos2(b.x0 as f32, b.y0 as f32),
                    egui::pos2(b.x1 as f32, b.y1 as f32),
                ),
            ))
        })
        .collect();
    (nodes, focus)
}

/// The row's tiles for a stream that offers `available`: the ones at the left of Return to stream, and the
/// ones at its right.
fn row_of(available: &Available, leaving: Leaving) -> [Vec<Item<'static>>; 2] {
    let ctx = egui::Context::default();
    let now = Box::leak(Box::new(Now {
        sound: Some((false, "80%".into())),
        screenshot: true,
        picture: Some("40 Mbps".into()),
    }));
    let row = row(
        &ctx,
        &test_dock(available, 0),
        now,
        leaving,
        None,
        "",
    );
    [row.left, row.right]
}

fn ids(items: &[Item<'_>]) -> Vec<&'static str> {
    items.iter().map(|item| item.id).collect()
}

/// What is switched while playing at the left, what leads on and the ways out at the right.
#[test]
fn the_row_has_the_quick_tiles_and_the_ways_out() {
    let available = Available {
        pc_keyboard: true,
        ..everything()
    };
    let [left, right] = row_of(&available, Leaving::Game);
    assert_eq!(
        ids(&left),
        [
            "pc_keyboard",
            SCREENSHOT,
            "overlay",
            "microphone",
            MUTE_AUDIO
        ]
    );
    assert_eq!(
        ids(&right),
        [PICTURE, "clipboard_send", MORE, "disconnect", "close_game"]
    );
    // An iPhone's or iPad's way to its Home Screen waits under More: it takes no button's place.
    let [_, phone] = row_of(
        &Available {
            home_screen: true,
            ..available
        },
        Leaving::Game,
    );
    assert_eq!(ids(&phone), ids(&right));
    // What the stream can't do has no tile, not one that does nothing. The overlay is this device's own.
    let [left, right] = {
        let ctx = egui::Context::default();
        let bare = test_dock(&Available::default(), 0);
        let now = Now::default();
        let row = row(&ctx, &bare, &now, Leaving::Game, None, "");
        [ids(&row.left), ids(&row.right)]
    };
    assert_eq!(left, ["overlay"]);
    assert_eq!(right, [PICTURE, MORE, "disconnect"]);
}

/// Quit game stands in danger's tone and Leave does not; its keys are read out. End session is not a third
/// way out on the row.
#[test]
fn the_ways_out_say_what_they_end() {
    let [_, right] = row_of(&everything(), Leaving::Game);
    let find = |id: &str| right.iter().find(|item| item.id == id);
    // This PC closes the game by a command of its own, which takes the place of the classic one.
    let (leave, quit) = (find("disconnect").unwrap(), find("close_game").unwrap());
    assert_eq!((leave.label, leave.danger), (tr("Leave"), false));
    assert_eq!((quit.label, quit.danger), (tr("Quit game"), true));
    assert!(leave.keys.as_ref().is_some_and(|keys| !keys.is_empty()));
    assert!(!right.iter().any(|item| item.id == "end_host_session"));
    assert_eq!(row_leave("disconnect"), Some(Leave::Disconnect));
    assert_eq!(
        row_leave("close_game"),
        Some(Leave::Exit(HostExit::CloseGame))
    );
    assert_eq!(row_leave("quit_game"), Some(Leave::Exit(HostExit::QuitApp)));
    // Return to stream asks nothing, and a tile that does something else is no way out.
    assert_eq!(row_leave("close"), None);
    assert_eq!(row_leave(MORE), None);
}

#[test]
fn quitting_on_disconnect_shows_one_clear_exit() {
    for exits in [
        vec![],
        vec![HostExit::QuitApp],
        vec![HostExit::End, HostExit::CloseGame],
    ] {
        let available = Available {
            exits,
            ..everything()
        };
        let [_, right] = row_of(&available, Leaving::QuitsGame);
        let out: Vec<_> = right
            .iter()
            .filter(|item| row_leave(item.id).is_some())
            .map(|item| (item.id, item.label, item.danger))
            .collect();
        assert_eq!(out, [("disconnect", tr("Quit game"), true)]);
        // The PC's desktop has one way out too: Leave, as easy to find as Quit game, with its own icon.
        let [_, right] = row_of(&available, Leaving::Desktop);
        let out: Vec<_> = right
            .iter()
            .filter(|item| row_leave(item.id).is_some())
            .map(|item| (item.id, item.label, item.danger, item.icon == Icon::Leave))
            .collect();
        assert_eq!(out, [("disconnect", tr("Leave"), true, true)]);
    }
}

/// Leaving, ending the PC's game and updating the PC all ask first, in words that name what ends.
#[test]
fn every_way_out_asks_first() {
    let update = Page::ConfirmUpdateHost {
        version: "7.0.1".into(),
    };
    let asked = |page: &Page, leaving: Leaving| page.question(leaving).expect("it asks");
    let leave = asked(&Page::ConfirmDisconnect, Leaving::Game);
    assert_eq!(leave.yes, tr("Leave"));
    assert!(leave.text.contains("won’t quit the game"));
    let quits = asked(&Page::ConfirmDisconnect, Leaving::QuitsGame);
    assert_eq!(quits.yes, tr("Quit game"));
    assert!(quits.text.contains("Unsaved progress will be lost"));
    let desktop = asked(&Page::ConfirmDisconnect, Leaving::Desktop);
    assert_eq!(desktop.yes, tr("Leave"));
    assert!(!desktop.text.contains("game") && !desktop.text.contains("lost"));
    for exit in [HostExit::CloseGame, HostExit::QuitApp] {
        let quit = asked(&Page::Confirm(exit), Leaving::Game);
        assert_eq!(quit.yes, tr("Quit game"));
        assert_eq!(quit.text, tr(exit.confirm(Leaving::Game)));
    }
    let settings = asked(&Page::ConfirmSettings, Leaving::Game);
    assert_eq!(settings.yes, tr("Leave"));
    assert!(settings.text.contains("The game keeps running"));
    let settings = asked(&Page::ConfirmSettings, Leaving::Desktop);
    assert_eq!(settings, desktop);
    let update = asked(&update, Leaving::Game);
    assert_eq!(update.yes, tr("Update"));
    assert!(update.text.contains("7.0.1"));
    assert_eq!(Page::Confirm(HostExit::CloseGame).title(), tr("Quit game"));
    // A page is no question.
    for page in [Page::Grid, Page::Shortcuts, Page::Commands] {
        assert_eq!(page.question(Leaving::Game), None);
    }
}

/// nightjar#61: Game Bar and Record that, new built-ins, landed ahead of a user's own list. The
/// saved shortcuts keep their order at the start, whatever built-ins a version adds.
#[test]
fn the_saved_shortcuts_come_before_the_built_ins() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    let mut saved = Shortcuts::default();
    saved.data.push(Shortcut {
        steps: vec![],
        id: "s".into(),
        name: "Steam overlay".into(),
        keys: vec!["SHIFT".into(), "TAB".into()],
    });
    let mut nodes = Vec::new();
    for _ in 0..4 {
        nodes = frame(&ctx, |ui| {
            assert_eq!(shortcuts_page(ui, &saved, false), None);
        })
        .0;
    }
    // A saved shortcut also has a row to edit it, under the tiles: the topmost is the tile.
    let find = |name: &str| {
        nodes
            .iter()
            .filter(|(label, _)| label.starts_with(name))
            .map(|(_, r)| *r)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("{name} in {nodes:#?}"))
    };
    let (own, task_manager, add) = (
        find("Steam overlay"),
        find(built_in_label("task_manager")),
        find(tr("Add shortcut")),
    );
    let reading_order = |a: egui::Rect, b: egui::Rect| {
        a.top() < b.top() - 1.0 || ((a.top() - b.top()).abs() <= 1.0 && a.left() < b.left())
    };
    assert!(
        reading_order(own, task_manager),
        "{own:?} before {task_manager:?}"
    );
    assert!(
        reading_order(task_manager, add),
        "{task_manager:?} before {add:?}"
    );
}

#[test]
fn a_remote_monitor_gets_no_shortcuts_and_the_buttons_reach_their_tiles() {
    let d = test_dock(
        &Available {
            shortcuts: false,
            ..everything()
        },
        3,
    );
    assert!(
        !d.pages
            .iter()
            .flat_map(|p| &p.cards)
            .any(|cell| matches!(cell, Cell::Shortcut(_) | Cell::Add))
    );
    assert_eq!(d.hotkey(Hotkey::Lb), None);
    let d = test_dock(&everything(), 0);
    assert_eq!(
        hotkey(MenuNavButton::West)
            .and_then(|k| d.hotkey(k))
            .and_then(|(m, i)| dock_tile_id(&d, m, i)),
        Some("controller_mouse")
    );
    assert_eq!(
        hotkey(MenuNavButton::RightShoulder)
            .and_then(|k| d.hotkey(k))
            .and_then(|(m, i)| dock_tile_id(&d, m, i)),
        Some("overlay")
    );
    assert_eq!(
        hotkey(MenuNavButton::LeftShoulder)
            .and_then(|k| d.hotkey(k))
            .and_then(|(m, i)| dock_tile_id(&d, m, i)),
        Some("shortcuts")
    );
    assert_eq!(
        hotkey(MenuNavButton::North).and_then(|k| d.hotkey(k)),
        None,
        "no keyboard tile on the desktop"
    );
    assert_eq!(hotkey(MenuNavButton::South), None);
}

#[test]
fn a_shortcut_written_in_the_stream_is_saved_named_after_its_keys_and_can_be_deleted() {
    let mut saved = Shortcuts::default();
    let mut draft = Draft::default();
    for key in ["WIN", "SHIFT", "S", "S"] {
        draft.toggle(key);
    }
    assert_eq!(draft.keys, ["WIN", "SHIFT"]);
    draft.toggle("S");
    assert!(draft.save(&mut saved));
    assert_eq!(
        (saved.data[0].name.as_str(), &saved.data[0].keys[..]),
        (
            "Win + Shift + S",
            &["WIN".to_owned(), "SHIFT".into(), "S".into()][..]
        )
    );
    let mut edit = Draft::edit(&saved.data[0]);
    edit.name = "Snip".into();
    assert!(edit.save(&mut saved));
    assert_eq!(saved.data.len(), 1);
    assert_eq!(saved.data[0].name, "Snip");
    let mut empty = Draft::default();
    assert!(!empty.save(&mut saved));
    assert_eq!(
        empty.error.as_deref(),
        Some(tr("Use between 1 and 8 keys in each chord."))
    );
    for key in format::PICKER.iter().take(9) {
        empty.toggle(key);
    }
    assert_eq!(
        empty.keys.len(),
        format::MAX_KEYS,
        "a ninth key is not taken"
    );
}

/// Named in the order it is saved and pressed, not the order picked: a Caps Lock then Shift
/// draft was named "Caps Lock + Shift" though it sends Shift first.
#[test]
fn a_draft_is_named_modifiers_first_whatever_order_its_keys_were_picked_in() {
    let mut saved = Shortcuts::default();
    let mut draft = Draft::default();
    draft.toggle("CAPS_LOCK");
    draft.toggle("SHIFT");
    assert!(draft.save(&mut saved));
    assert_eq!(
        (saved.data[0].name.as_str(), &saved.data[0].keys[..]),
        (
            "Shift + Caps Lock",
            &["SHIFT".to_owned(), "CAPS_LOCK".into()][..]
        )
    );
}

/// Instant Replay's cards stand on Clips only while the host offers Stream DVR for the stream, and
/// Recording says what pressing it does.
#[test]
fn instant_replay_cards_stand_on_clips_only_behind_their_gate() {
    let open = Gates {
        stream_dvr: true,
        ..Gates::default()
    };
    let offered = Available {
        dvr: Some(true),
        ..everything()
    };
    let shown = dock(&offered, 0, &Default::default(), &open);
    let clips = shown.page(Module::Clips).expect("the gate is open");
    assert_eq!(
        clips.cards,
        [
            Cell::Tile {
                id: "save_clip",
                on: None,
                hotkey: None
            },
            Cell::Tile {
                id: "record",
                on: Some(true),
                hotkey: None
            }
        ]
    );
    assert!(
        dock(&offered, 0, &Default::default(), &Gates::default())
            .page(Module::Clips)
            .is_none()
    );
    assert!(
        dock(&everything(), 0, &Default::default(), &open)
            .page(Module::Clips)
            .is_none(),
        "nothing offered"
    );
    assert_eq!(
        card_text("record", Some(true)),
        (tr("Stop recording"), None)
    );
    assert_eq!(
        card_text("record", Some(false)),
        (tr("Start recording"), None)
    );
    assert_eq!(
        (card_text("save_clip", None).0, icon("save_clip")),
        (tr("Save clip"), Icon::Download)
    );
}

#[test]
fn the_keyboard_tile_comes_first_where_an_on_screen_keyboard_types_into_the_pc() {
    let tv = Available {
        keyboard: true,
        ..everything()
    };
    assert_eq!(offers(&tv).first().map(|o| o.id.as_str()), Some("keyboard"));
    assert_eq!(label("keyboard"), "Keyboard");
    let desktop = Available {
        keyboard: false,
        ..everything()
    };
    assert!(offers(&desktop).iter().all(|o| o.id != "keyboard"));
    assert!(offers(&desktop).iter().any(|o| o.id == "pc_keyboard"));
}

#[test]
fn pc_keyboard_tile_is_offered_on_desktop_and_assignable_to_controller_buttons() {
    let buttons = model::Buttons::from([(Hotkey::Y, "pc_keyboard".to_owned())]);
    let d = dock(&everything(), 0, &buttons, &Gates::default());
    assert_eq!(label("pc_keyboard"), "PC keyboard");
    assert_eq!(icon("pc_keyboard"), Icon::Keyboard);
    assert!(ASSIGNABLE.iter().any(|(id, _)| *id == "pc_keyboard"));
    assert_eq!(
        d.hotkey(Hotkey::Y)
            .and_then(|(m, i)| dock_tile_id(&d, m, i)),
        Some("pc_keyboard")
    );
    assert_eq!(
        nightjar_policy::control_center::module_of("pc_keyboard"),
        Some(Module::Controller)
    );
}

#[test]
fn the_key_picker_keeps_eight_caps_where_they_fit_and_fewer_where_the_menu_is_narrow() {
    // A desktop menu: 8 caps of a 60-point label fit in 600 points.
    assert_eq!(picker_columns(600.0, 60.0, 8.0, 4.0), 8);
    // A TV's larger text in the same menu: Backspace at 110 points leaves room for 4.
    assert_eq!(picker_columns(500.0, 110.0, 8.0, 4.0), 4);
    // Never fewer than one, never more than eight.
    assert_eq!(picker_columns(50.0, 200.0, 8.0, 4.0), 1);
    assert_eq!(picker_columns(5000.0, 10.0, 8.0, 4.0), 8);
}

/// The ring round a key cap has room on every side, on a TV too, where it is wider.
#[test]
fn a_key_caps_focus_ring_touches_no_other_cap() {
    crate::theme::own_palette();
    for tv in [false, true] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::apply(&ctx);
        crate::ui::safe_area::set_tv(&ctx, tv);
        let mut saved = Shortcuts::default();
        let mut draft = Draft::default();
        let mut nodes = Vec::new();
        for _ in 0..3 {
            (nodes, _) = frame(&ctx, |ui| {
                editor(ui, &mut draft, &mut saved, false);
            });
        }
        let caps: Vec<_> = format::PICKER
            .iter()
            .map(|key| {
                let name = format::key_label_for_platform(key, HostPlatform::Windows);
                let at = nodes.iter().find(|(label, _)| *label == name);
                (at.unwrap_or_else(|| panic!("no cap {name}")).1, name)
            })
            .collect();
        let reach = crate::ui::glass::focus_reach(&ctx);
        for (i, (rect, name)) in caps.iter().enumerate() {
            for (other, beside) in &caps[i + 1..] {
                assert!(
                    !rect.expand(reach).intersects(*other),
                    "tv {tv}: the ring round {name} reaches {beside}"
                );
            }
        }
    }
}

/// A tile's button is named as the controller in hand labels it, and not at all without one.
#[test]
fn tile_buttons_follow_the_controller_in_hand() {
    use crate::glyphs::Style;
    let ctx = egui::Context::default();
    let caps = |ctx: &egui::Context| Hotkey::ALL.map(|key| hotkey_cap(ctx, key));
    assert_eq!(
        caps(&ctx),
        [Some("Y"), Some("X"), Some("LB"), Some("RB")],
        "an Xbox controller's until told"
    );
    set_pad_style(&ctx, Some(Style::PlayStation));
    assert_eq!(caps(&ctx), [Some("△"), Some("□"), Some("L1"), Some("R1")]);
    set_pad_style(&ctx, Some(Style::Nintendo));
    assert_eq!(caps(&ctx), [Some("X"), Some("Y"), Some("L"), Some("R")]);
    set_pad_style(&ctx, None);
    assert_eq!(
        caps(&ctx),
        [None; 4],
        "a remote or a keyboard can't press them"
    );
}

/// Offered only with a Siri Remote, as a row the model keeps under Controller and never gives a button.
#[test]
fn the_siri_remote_switch_is_offered_only_with_its_state() {
    let offered = |on| {
        offers(&Available {
            remote_pointer: on,
            ..everything()
        })
        .into_iter()
        .find(|offer| offer.id == "remote_pointer")
    };
    assert_eq!(offered(None), None);
    assert_eq!(offered(Some(false)).and_then(|o| o.on), Some(false));
    assert_eq!(offered(Some(true)).and_then(|o| o.on), Some(true));
    let d = test_dock(
        &Available {
            remote_pointer: Some(false),
            ..everything()
        },
        1,
    );
    assert!(
        d.page(Module::Controller)
            .unwrap()
            .rows
            .contains(&"remote_pointer")
    );
    assert!(ASSIGNABLE.iter().all(|(id, _)| *id != "remote_pointer"));
    let tile = remote_pointer_tile(true);
    assert_eq!((tile.id, tile.on), ("remote_pointer", Some(true)));
}

#[test]
fn pins_follow_live_offers_without_moving_the_exits() {
    let ctx = egui::Context::default();
    let now = Now::default();
    let saved = "compact:screenshot,overlay,microphone,privacy_curtain,pc_keyboard";
    for mic in [Some(false), None, Some(true)] {
        let dock = test_dock(
            &Available {
                microphone: mic,
                pc_keyboard: true,
                ..Default::default()
            },
            0,
        );
        let row = row(&ctx, &dock, &now, Leaving::Game, None, saved);
        assert!(row.compact);
        let mut tiles = ids(&row.left);
        tiles.extend(ids(&row.right));
        let mut expected = vec!["overlay"];
        if mic.is_some() {
            expected.push("microphone");
        }
        expected.extend(["pc_keyboard", MORE, "disconnect"]);
        assert_eq!(tiles, expected);
    }
}

#[test]
fn editor_slots_are_named_and_reachable_at_both_target_sizes() {
    for tv in [false, true] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        ctx.enable_accesskit();
        let mut saved = "compact:overlay,clipboard_receive".to_owned();
        let mut nodes = vec![];
        for _ in 0..3 {
            nodes = frame(&ctx, |ui| {
                assert!(!favorites::edit(ui, &mut saved, tv));
            })
            .0;
        }
        for name in [
            format!("1. {}", tr("Overlay")),
            format!("2. {}", tr("Get clipboard")),
            tr("Add").to_owned(),
            tr("Reset").to_owned(),
        ] {
            let (_, rect) = nodes.iter().find(|(n, _)| *n == name).expect(&name);
            let target = if tv { 72.0 } else { 48.0 };
            assert!(
                rect.height() >= target && rect.width() >= target,
                "{name} {rect:?}"
            );
        }
    }
}
