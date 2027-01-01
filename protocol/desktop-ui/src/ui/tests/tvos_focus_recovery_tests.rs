//! Deterministic Apple TV / TV-layout living-room focus recovery and sleep/wake resilience tests.

use super::super::launch_scene::Failure;
use super::*;
use crate::input_source::InputSource;
use crate::pads_view::{PadBrand, PadEntry, PadsView};

fn apple_tv_home() -> Frames {
    let mut f = home_with_games(3);
    f.l.tv = true;
    f.l.apple_tv = true;
    f.l.input_source = InputSource::Remote;
    f.size = vec2(960.0, 540.0);
    f.settle();
    f
}

fn live_focused(f: &Frames) -> Option<Id> {
    let id = f.ctx.memory(|m| m.focused())?;
    let r = f.ctx.read_response(id)?;
    (r.enabled() && r.sense.is_focusable()).then_some(id)
}

#[test]
fn tvos_dialog_lost_focus_recovers_to_dialog_never_background_page() {
    let mut f = apple_tv_home();
    let page_focus = live_focused(&f).expect("page has initial focus");
    assert_eq!(page_focus, Id::unique("hero-play"));

    // Open a modal dialog over the page.
    f.l.ask(Dialog::Message {
        title: "Notice".into(),
        body: "Something happened.".into(),
    });
    f.settle();
    let dialog_focus = live_focused(&f).expect("dialog takes focus");
    assert_ne!(dialog_focus, page_focus);

    // Simulate focus loss while the dialog is up (e.g. Escape/Menu or sleep/wake).
    f.ctx.memory_mut(|m| m.surrender_focus(dialog_focus));
    f.settle();
    let recovered = live_focused(&f).expect("dialog must recover focus immediately");
    assert_ne!(
        recovered, page_focus,
        "keep_tv_focus must never steal focus back to a covered background page widget"
    );
    let r = f.ctx.read_response(recovered).unwrap();
    assert!(
        r.layer_id.order >= egui::Order::Foreground,
        "recovered focus must remain inside the modal dialog layer, got {:?}",
        r.layer_id.order
    );

    // Closing the dialog returns live focus to the page.
    f.press(Key::Enter);
    f.settle();
    assert!(f.no_dialog());
    assert!(
        live_focused(&f).is_some(),
        "closing a dialog on Apple TV must leave a live focused control"
    );
}

#[test]
fn tvos_closing_game_menu_and_removing_focused_pc_recover_focus() {
    let mut f = apple_tv_home();
    let host_id = f.hosts.list[0].id;
    let app_id = f.hosts.list[0]
        .library()
        .expect("library")
        .games[0]
        .app_id;

    // Open and close a game menu on the game details page.
    f.l.open(Screen::Game {
        host: host_id,
        app: app_id,
    });
    f.settle();
    assert_eq!(live_focused(&f), Some(Id::unique("game-play")));

    f.l.open_menu(
        Dialog::GameMenu {
            host: host_id,
            game: GameTarget::Library {
                app: app_id,
                favourite: false,
            },
        },
        Anchor::Center,
        "options".into(),
    );
    f.settle();
    assert!(live_focused(&f).is_some());

    f.press(Key::Escape);
    f.settle();
    assert!(f.no_dialog());
    assert_eq!(
        live_focused(&f),
        Some(Id::unique("game-options")),
        "closing game menu must restore focus to Options"
    );

    // If the game disappears while on its details page, Back takes live focus instead of stranding.
    f.hosts.list[0].native.library = Some(Arc::new(rubylight_native_api::library::Library {
        revision: "gone".into(),
        games: Vec::new(),
    }));
    f.settle();
    assert_eq!(
        live_focused(&f),
        Some(Id::unique("game-gone-back")),
        "disappearing game must recover focus to Back"
    );
}

#[test]
fn tvos_search_close_and_clear_never_strand_focus() {
    let mut f = apple_tv_home();
    f.l.open_search();
    f.settle();
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique(crate::ui::search::FIELD))
    );

    // Pressing Enter on an empty search closes search and hands live focus to the page.
    f.press(Key::Enter);
    f.settle();
    assert!(!f.l.search_open);
    assert!(
        live_focused(&f).is_some(),
        "closing empty search on Apple TV must leave a live focused widget"
    );

    // Re-open search, type a query, and Escape back to Home with live focus.
    f.l.open_search();
    f.settle();
    f.frame(vec![egui::Event::Text("Game".into())]);
    f.settle();
    f.press(Key::Escape);
    f.settle();
    assert!(!f.l.search_open);
    assert!(
        live_focused(&f).is_some(),
        "escaping search on Apple TV must leave a live focused widget"
    );
}

#[test]
fn tvos_reconnect_failure_remedy_change_and_cancel_recover_focus() {
    let mut f = apple_tv_home();
    let host_id = f.hosts.list[0].id;
    let launch = ConnectingView {
        host_id,
        app_id: 1000,
        host: "Living Room PC".into(),
        app: "Game 00".into(),
        stage: "Reconnecting · attempt 1 of 5".into(),
        notice: None,
        hint: None,
    };

    // Reconnecting overlay keeps Cancel focused, then cancels back to a live launcher widget.
    f.l.reconnecting = true;
    f.connecting = Some(launch.clone());
    f.settle();
    assert_eq!(live_focused(&f), Some(Id::unique("launch-cancel")));

    f.connecting = None;
    f.l.reconnecting = false;
    f.l.refocus();
    f.settle();
    assert!(
        live_focused(&f).is_some(),
        "cancelling reconnect must restore live focus on the launcher"
    );

    // Reconnect fails -> Retry is focused -> PC unpairs/app disappears while card is up ->
    // primary button id swaps cleanly without stranding focus on the vanished Retry id.
    f.l.connection_failed(
        launch,
        "The PC could not be reached.".into(),
        None,
        Failure::Reconnect,
    );
    f.settle();
    assert_eq!(live_focused(&f), Some(Id::unique("launch-retry")));

    // Simulate PC unpairing while the failure card stays open (Retry -> Pair).
    f.hosts.list[0].info = Some(answer(false, 0));
    f.settle();
    assert_eq!(
        live_focused(&f),
        Some(Id::unique("launch-pair")),
        "swapping primary remedy must immediately refocus the new primary button"
    );

    // Simulate focus loss on TV while the failure card is open -> recovers to primary button.
    f.ctx
        .memory_mut(|m| m.surrender_focus(Id::unique("launch-pair")));
    f.settle();
    assert_eq!(
        live_focused(&f),
        Some(Id::unique("launch-pair")),
        "lost focus on failure card in TV mode must recover to primary button"
    );
}

#[test]
fn tvos_controller_disconnect_during_test_recovers_focus() {
    let mut f = apple_tv_home();
    f.l.input_source = InputSource::Pad(crate::glyphs::Style::PlayStation);
    let pad = PadEntry {
        id: 1,
        index: 0,
        key: "dualsense".into(),
        name: "DualSense".into(),
        brand: PadBrand::PlayStation,
        read_raw: None,
    };
    f.pads = PadsView {
        pads: vec![pad],
        ..PadsView::default()
    };
    f.l.open_controllers(ControllerScope::Main, &f.pads);
    f.settle();
    f.l.controller_test.start();
    f.settle();
    assert!(f.l.controller_test.running());

    // Controller disconnects mid-test (battery died / Bluetooth dropped).
    f.pads.pads.clear();
    f.settle();
    assert!(
        !f.l.controller_test.running(),
        "controller disconnect must end the active controller test"
    );
    assert!(
        live_focused(&f).is_some(),
        "Controllers page must recover live focus after controller disconnect"
    );
}

#[test]
fn tvos_resume_from_foreground_recovers_focus_on_page_and_dialog() {
    let mut f = apple_tv_home();
    let initial = live_focused(&f).expect("initial focus");

    // Simulate tvOS background/sleep dropping egui focus.
    f.ctx.memory_mut(|m| m.surrender_focus(initial));
    f.l.resume_from_foreground();
    f.settle();
    assert_eq!(
        live_focused(&f),
        Some(initial),
        "returning from sleep must restore focus to the last focused item"
    );

    // If a dialog was open before sleep, returning from foreground must refocus the dialog.
    f.l.ask(Dialog::Message {
        title: "Offline".into(),
        body: "PC is asleep.".into(),
    });
    f.settle();
    let dialog_btn = live_focused(&f).expect("dialog button");
    f.ctx.memory_mut(|m| m.surrender_focus(dialog_btn));
    f.l.resume_from_foreground();
    f.settle();
    let after_wake = live_focused(&f).expect("dialog refocused after wake");
    let r = f.ctx.read_response(after_wake).unwrap();
    assert!(
        r.layer_id.order >= egui::Order::Foreground,
        "wake over a dialog must refocus the dialog, not the background page"
    );
}
