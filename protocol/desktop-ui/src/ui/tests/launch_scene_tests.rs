//! Headless checks of stream startup, interruption, cancellation and recovery on the same PC.

use super::super::launch_scene::{CardTest, Failure};
use super::*;
use crate::conn_test::Outcome;
use crate::input_source::InputSource;

fn interrupted() -> (Frames, ConnectingView) {
    let (mut f, mut launch) = launching();
    f.ctx.enable_accesskit();
    f.l.reconnecting = true;
    f.l.input_source = InputSource::Pad(crate::glyphs::Style::Xbox);
    launch.stage = "Starting the app on the PC".into();
    f.connecting = Some(launch.clone());
    f.settle();
    (f, launch)
}

/// The player lets go: longer than the presses meant for the game keep the reconnect.
fn rest(f: &mut Frames) {
    for _ in 0..22 {
        assert!(f.frame(Vec::new()).is_empty());
    }
}

#[test]
fn presses_meant_for_the_dropped_game_do_not_stop_the_reconnect() {
    let (mut f, launch) = interrupted();
    for key in [Key::Enter, Key::Escape, Key::Space, Key::Enter] {
        assert!(f.press(key).is_empty(), "{key:?} was for the game");
    }
    rest(&mut f);
    assert!(matches!(
        f.press(Key::Enter).as_slice(),
        [Command::CancelConnect]
    ));

    // The stream came back and dropped again much later, with no frame of the launcher between.
    f.time += 600.0;
    f.connecting = Some(launch);
    assert!(f.press(Key::Escape).is_empty());
    rest(&mut f);
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
}

/// A network that stays away for 30 seconds under a player who goes on pressing.
#[test]
fn steady_tapping_never_stops_the_reconnect() {
    let (mut f, _) = interrupted();
    let dropped = f.time;
    let mut tap = 0;
    while f.time - dropped < 30.0 {
        // A, B, then buttons that mean nothing here: A and B alone are more than a second apart.
        let key = [Some(Key::Enter), Some(Key::Escape), None, None, None, None][tap % 6];
        f.l.pad_pressed = true;
        let events = key.map_or(Vec::new(), |k| tap_key(k).to_vec());
        assert!(f.frame(events).is_empty(), "tap {tap} counted");
        for _ in 0..4 {
            assert!(f.frame(Vec::new()).is_empty());
        }
        tap += 1;
    }
    assert!(tap > 60, "{tap} taps");
    rest(&mut f);
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
}

/// A stick that drifts steps the focus without end, and a trigger held near its edge turns pages.
#[test]
fn a_drifting_stick_and_a_held_trigger_do_not_shut_the_way_out() {
    let (mut f, _) = interrupted();
    f.l.pad_pressed = true;
    for i in 0..30 {
        let key = [Key::ArrowLeft, Key::PageUp][i % 2];
        assert!(f.frame(tap_key(key).to_vec()).is_empty());
    }
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
}

/// A key held in the game repeats for as long as it is held: it neither stops the reconnect nor
/// keeps anybody from stopping it.
#[test]
fn a_held_key_neither_stops_the_reconnect_nor_blocks_it() {
    for held in [Key::Space, Key::Enter] {
        let (mut f, _) = interrupted();
        f.l.input_source = InputSource::Keyboard;
        for _ in 0..60 {
            let [down, _] = tap_key(held);
            assert!(f.frame(vec![down]).is_empty(), "{held:?} is only held");
        }
        assert!(matches!(
            f.press(Key::Escape).as_slice(),
            [Command::CancelConnect]
        ));
    }
}

#[test]
fn a_remotes_back_stops_the_reconnect_at_once() {
    let (mut f, _) = interrupted();
    f.l.input_source = InputSource::Remote;
    assert!(f.press(Key::W).is_empty());
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
}

/// Escape was for the game's menu, held or pressed as the picture froze. A controller without sticks
/// never becomes the input source, so its B looks the same.
#[test]
fn an_escape_meant_for_the_game_does_not_stop_the_reconnect() {
    for source in [InputSource::Keyboard, InputSource::None] {
        let (mut f, _) = interrupted();
        f.l.input_source = source;
        // Windows' own hook had hidden the key, so the first repeat looks like a new press.
        for _ in 0..60 {
            let [down, _] = tap_key(Key::Escape);
            assert!(f.frame(vec![down]).is_empty(), "{source:?} held");
        }
        let [_, up] = tap_key(Key::Escape);
        assert!(f.frame(vec![up]).is_empty());
        assert!(
            matches!(f.press(Key::Escape).as_slice(), [Command::CancelConnect]),
            "{source:?} after a quiet second"
        );
    }
}

#[test]
fn a_dialog_that_ends_the_reconnect_outlasts_the_presses_meant_for_the_game() {
    let (mut f, launch) = interrupted();
    // Long after the last press, too: the dialog comes up under the next one.
    rest(&mut f);
    f.connecting = None;
    f.l.reconnecting = false;
    f.l.ask_after(Dialog::NowPlaying {
        host: launch.host_id,
        app: launch.app_id,
        device: "Phone".into(),
    });
    f.settle();
    for key in [Key::Enter, Key::Escape, Key::Enter] {
        f.press(key);
        assert!(matches!(f.l.dialog, Dialog::NowPlaying { .. }), "{key:?}");
    }
    for _ in 0..22 {
        f.frame(Vec::new());
    }
    f.press(Key::Enter);
    assert!(f.no_dialog(), "OK has the focus and closes it");

    // A dialog of the launcher's own takes the first press.
    f.l.ask(Dialog::NowPlaying {
        host: launch.host_id,
        app: launch.app_id,
        device: "Phone".into(),
    });
    f.settle();
    f.press(Key::Enter);
    assert!(f.no_dialog());
}

/// Once the player let go, the card is theirs: steps to its rows and OK count at any speed.
#[test]
fn after_a_quiet_second_the_failure_card_takes_quick_presses() {
    let (mut f, launch) = interrupted();
    f.connecting = None;
    f.l.reconnecting = false;
    f.l.connection_failed(
        launch,
        "The PC could not be reached.".into(),
        None,
        Failure::Reconnect,
    );
    f.settle();
    rest(&mut f);
    for key in [Key::ArrowDown, Key::ArrowUp] {
        f.l.pad_pressed = true;
        assert!(f.press(key).is_empty());
    }
    f.l.pad_pressed = true;
    assert!(matches!(
        f.press(Key::Enter).as_slice(),
        [Command::RetryLaunch]
    ));
}

#[test]
fn a_click_stops_the_reconnect_at_once() {
    let (mut f, _) = interrupted();
    let commands = click_in_dialog(&mut f, "Stop reconnecting");
    assert!(matches!(commands.as_slice(), [Command::CancelConnect]));
}

#[test]
fn the_interruption_survives_the_workers_stage_changes_until_cancelled() {
    let (mut f, mut launch) = interrupted();
    assert!(shows(&f, "Reconnecting…") && !shows(&f, "Starting the app on the PC"));
    for stage in ["Reconnecting · attempt 2 of 5", "Starting video"] {
        launch.stage = stage.into();
        f.connecting = Some(launch.clone());
        f.settle();
        for word in [
            "Connection interrupted",
            "Stop reconnecting",
            "Racing Game",
            "Living Room PC",
            stage,
        ] {
            assert!(shows(&f, word), "{word}: {:?}", f.drawn);
        }
        let speech = format!("Racing Game, Living Room PC, Connection interrupted, {stage}");
        assert!(
            f.access
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|(_, n)| n.label().or(n.value()) == Some(speech.as_str()))
        );
        assert!(unnamed(&f).is_empty());
        assert_eq!(
            f.ctx.memory(|m| m.focused()),
            Some(Id::unique("launch-cancel"))
        );
    }
    for key in [Key::Enter, Key::Escape] {
        rest(&mut f);
        let events = f.l.controller_key(&f.ctx, key);
        assert!(matches!(
            f.frame(events).as_slice(),
            [Command::CancelConnect]
        ));
        f.settle();
    }
}

/// Until the Control Center was opened once, a start says how to open it, to a screen reader too.
/// It stands beside Cancel, so only a window too low for the words themselves leaves it out, as a
/// reconnect does, and nothing else goes.
#[test]
fn a_start_says_how_to_open_the_control_center() {
    let (mut f, mut launch) = launching();
    f.ctx.enable_accesskit();
    let hint = "Press Start+Back for the menu or to leave";
    launch.hint = Some(hint.into());
    f.connecting = Some(launch);
    f.settle();
    let hint = "In the game: Press Start+Back for the menu or to leave";
    assert!(shows(&f, hint), "{:?}", f.drawn);
    let speech = format!("Racing Game, Living Room PC, Checking network profile, {hint}");
    let said = |f: &Frames| {
        let nodes = &f.access.as_ref().unwrap().nodes;
        nodes
            .iter()
            .any(|(_, n)| n.label().or(n.value()) == Some(speech.as_str()))
    };
    assert!(said(&f));
    f.l.reconnecting = true;
    f.settle();
    assert!(!shows(&f, hint), "{:?}", f.drawn);
    f.l.reconnecting = false;
    f.size = vec2(640.0, 170.0);
    f.settle();
    assert!(!shows(&f, hint), "{:?}", f.drawn);
    for word in ["Racing Game", "Checking network profile", "Cancel"] {
        assert!(shows(&f, word), "{word}: {:?}", f.drawn);
    }
}

#[test]
fn reconnect_failure_does_not_offer_to_start_another_game_or_quit() {
    let (mut f, launch) = interrupted();
    f.connecting = None;
    f.l.reconnecting = false;
    f.l.connection_failed(
        launch,
        "The PC could not be reached.".into(),
        None,
        Failure::Reconnect,
    );
    f.settle();
    assert!(shows(&f, "Connection interrupted") && shows(&f, "Reconnect"));
    assert!(!shows(&f, "Try again") && !shows(&f, "The stream could not start"));
    assert_eq!(
        f.l.message_shown().as_deref(),
        Some("Connection interrupted: The PC could not be reached.")
    );
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique("launch-retry"))
    );
    let access = f.access.as_ref().unwrap();
    let focused = access.nodes.iter().find(|(id, _)| *id == access.focus);
    assert_eq!(
        focused.unwrap().1.description(),
        Some("Connection interrupted. The PC could not be reached."),
        "a screen reader hears why on the focused button"
    );
    // A press still meant for the game leaves the card up.
    assert!(f.press(Key::Escape).is_empty());
    assert!(!f.no_dialog());
    rest(&mut f);
    assert!(matches!(
        f.frame(tap_key(Key::Enter).to_vec()).as_slice(),
        [Command::RetryLaunch]
    ));
    assert!(f.no_dialog());
}

#[test]
fn launch_diagnostics_open_on_request_and_reset_on_the_next_failure() {
    let (mut f, launch) = launching();
    f.ctx.enable_accesskit();
    f.connecting = None;
    let summary = "The PC did not answer.";
    let technical = "TCP 48010\nUDP 47998";
    let body = format!("{summary}\n\n{technical}");
    for _ in 0..2 {
        f.l.start_failed(launch.clone(), &body, None);
        f.settle();
        assert!(shows(&f, summary) && !shows(&f, technical));
        assert!(focus_shows(&f, "Try again") && !shows(&f, "Test the network"));
        let access = f.access.as_ref().unwrap();
        let node = access
            .nodes
            .iter()
            .find(|(id, _)| *id == access.focus)
            .unwrap();
        assert_eq!(
            node.1.description(),
            Some("The stream could not start. The PC did not answer.")
        );
        assert!(f.l.message_shown().unwrap().ends_with(&body));
        f.press(Key::Tab);
        assert!(focus_shows(&f, "Details"));
        f.press(Key::Enter);
        f.settle();
        assert!(focus_shows(&f, "Hide details") && shows(&f, technical));
        assert!(shows(&f, "Test the network"));
        f.press(Key::Escape);
        assert!(f.no_dialog());
    }
}

#[test]
fn a_stream_that_ended_with_an_error_offers_the_way_back_to_it() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.connection_failed(
        launch,
        "The connection to the PC was lost.".into(),
        Some(settings_line((1920, 1080, 60, 20_000))),
        Failure::Stream,
    );
    f.settle();
    for word in [
        "The stream ended",
        "The connection to the PC was lost.",
        "Reconnect",
        "Details",
        "Back",
    ] {
        assert!(shows(&f, word), "{word}: {:?}", f.drawn);
    }
    assert!(!shows(&f, "Stream settings") && !shows(&f, "Test the network"));
    assert!(!shows(&f, "Try again") && !shows(&f, "The stream could not start"));
    assert!(matches!(
        f.frame(tap_key(Key::Enter).to_vec()).as_slice(),
        [Command::RetryLaunch]
    ));
    assert!(f.no_dialog());
}

#[test]
fn backing_out_wins_if_an_activation_arrives_in_the_same_frame() {
    let (mut f, launch) = interrupted();
    rest(&mut f);
    let both = || [tap_key(Key::Escape), tap_key(Key::Enter)].concat();
    assert!(matches!(
        f.frame(both()).as_slice(),
        [Command::CancelConnect]
    ));
    f.connecting = None;
    f.l.start_failed(launch, "The PC could not be reached.", None);
    f.settle();
    rest(&mut f);
    assert!(f.frame(both()).is_empty());
    assert!(f.no_dialog(), "Back closed the card");
    assert!(f.no_dialog());
}

#[test]
fn a_new_app_is_chosen_only_on_the_original_pc() {
    for reason in [
        nightjar_policy::continue_here::APP_GONE,
        "The PC’s app list has no entry for this game.",
    ] {
        let (mut f, launch) = launching();
        let host = launch.host_id;
        f.connecting = None;
        f.l.start_failed(launch, reason, None);
        f.settle();
        assert!(
            shows(&f, "Choose an app") && !shows(&f, "Try again") && !shows(&f, "Test the network")
        );
        let commands = f.frame(tap_key(Key::Enter).to_vec());
        assert!(matches!(commands.as_slice(), [Command::OpenApps(id)] if *id == host));
    }
}

#[test]
fn only_a_missing_game_refreshes_the_original_pcs_loaded_list_and_keeps_details() {
    for (reason, failure) in [
        ("application not found", Failure::AppMissing),
        ("Endpoint not found", Failure::Start),
    ] {
        let (mut f, launch) = launching();
        let host = launch.host_id;
        f.connecting = None;
        let body = nightjar_desktop_config::failure_text::refused_text(404, reason);
        f.l.connection_failed(launch, body.clone(), None, failure);
        f.settle();
        let missing = failure == Failure::AppMissing;
        assert_eq!(shows(&f, "Choose an app"), missing);
        assert_eq!(shows(&f, "Try again"), !missing);
        if missing {
            // The library is read again: the PC's words only repeat why.
            let (summary, detail) = body.split_once("\n\n").unwrap();
            assert!(shows(&f, summary) && !shows(&f, detail));
            click_text(&mut f, "Details");
            f.settle();
            assert!(shows(&f, detail));
            assert!(!shows(&f, "Test the network") && !shows(&f, "Stream settings"));
            let commands = click_in_dialog(&mut f, "Choose an app");
            assert!(matches!(commands.as_slice(),
                [Command::ReadAppsAgain(read), Command::OpenApps(open)] if *read == host && *open == host));
        } else {
            let page = body.lines().all(|said| shows(&f, said));
            assert!(page, "the PC's reason stands on the page");
            assert!(matches!(
                click_in_dialog(&mut f, "Try again").as_slice(),
                [Command::RetryLaunch]
            ));
        }
    }
}

#[test]
fn a_start_without_hdr_offers_this_one_stream_in_sdr() {
    // Beside the first button where there is room, under it on a narrow window.
    for size in [vec2(1280.0, 800.0), vec2(390.0, 844.0)] {
        for (failure, offered) in [(Failure::NoHdr, true), (Failure::Start, false)] {
            let (mut f, launch) = launching();
            f.size = size;
            f.connecting = None;
            // As `launch::refusal_text` puts it: the reason stands on the card without Details.
            let body = "On battery, Windows keeps HDR off. Plug in.\n\nHDR output unavailable";
            f.l.connection_failed(launch, body.into(), None, failure);
            f.settle();
            assert!(shows(&f, "On battery, Windows keeps HDR off. Plug in."));
            assert!(shows(&f, "Try again"), "{size:?}");
            assert_eq!(shows(&f, "Play in SDR"), offered, "{size:?}");
            if offered {
                let at = |text| f.placed.iter().find(|(t, ..)| t == text).unwrap().1;
                let (first, sdr) = (at("Try again"), at("Play in SDR"));
                assert!(
                    !first.intersects(sdr) && sdr.right() <= size.x,
                    "{first:?} {sdr:?}"
                );
                let commands = click_in_dialog(&mut f, "Play in SDR");
                assert!(matches!(commands.as_slice(), [Command::RetryLaunchInSdr]));
                assert!(f.no_dialog());
            }
        }
    }
}

#[test]
fn a_removed_or_unpaired_pc_cannot_be_retried_from_a_stale_card() {
    for removed in [true, false] {
        let (mut f, launch) = launching();
        f.connecting = None;
        f.l.connection_failed(
            launch,
            "The PC could not be reached.".into(),
            None,
            Failure::Reconnect,
        );
        f.settle();
        if removed {
            // A different PC occupies the first position now.
            f.hosts.list[0].id += 1;
        } else {
            f.hosts.list[0].record.server_certificate = None;
        }
        f.settle();
        assert!(shows(
            &f,
            if removed {
                "This PC is no longer in your list."
            } else {
                "Pair with this PC first"
            }
        ));
        assert!(!shows(&f, "Reconnect") && !shows(&f, "Test the network"));
        let focus = if removed {
            "launch-back"
        } else {
            "launch-pair"
        };
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(Id::unique(focus)));
        let host = f.hosts.list[0].id;
        let commands = f.frame(tap_key(Key::Enter).to_vec());
        // An unpaired PC is paired from here; a removed one leaves only the way back.
        assert!(match commands.as_slice() {
            [] => removed,
            [Command::Pair(id)] => !removed && *id == host,
            _ => false,
        });
        assert!(f.no_dialog());
    }
}

#[test]
fn why_a_stream_ended_outlasts_a_late_notice_and_what_blocks_going_back() {
    for failure in [Failure::Stream, Failure::Start] {
        let (mut f, launch) = launching();
        f.connecting = None;
        let why = "The connection to the PC was lost.";
        f.l.connection_failed(launch, why.into(), None, failure);
        f.settle();
        f.hosts.list[0].record.server_certificate = None;
        f.settle();
        assert!(shows(&f, "Pair"), "{:?}", f.drawn);
        assert!(shows(&f, "Pair with this PC first") && !shows(&f, why));
        // A dropped stream keeps the original diagnosis under the current obstacle.
        assert_eq!(shows(&f, "Details"), failure == Failure::Stream);
        if failure == Failure::Stream {
            click_text(&mut f, "Details");
            f.settle();
            assert!(shows(&f, why) && !shows(&f, "Test the network"));
        }
        // The notice of a controller, say, waits behind the end of a stream.
        f.l.notify(
            "Controller not connected",
            "Unplug it and plug it in again.",
        );
        f.settle();
        let stays = matches!(f.l.dialog, Dialog::ConnectFailed { .. });
        assert_eq!(stays, failure == Failure::Stream);
        f.press(Key::Escape);
        f.settle();
        assert_eq!(
            shows(&f, "Controller not connected"),
            stays,
            "{:?}",
            f.drawn
        );
    }
}

/// Changing the main settings would not help where the game or its PC has its own.
#[test]
fn stream_settings_opens_the_layer_that_decides() {
    let own = || serde_json::from_str::<crate::config::Overrides>(r#"{"hdr":true}"#).unwrap();
    for layer in ["main", "pc", "game"] {
        let (mut f, launch) = launching();
        f.connecting = None;
        let (host, app) = (launch.host_id, launch.app_id);
        let Apps::Loaded(apps) = &f.hosts.list[0].apps else {
            panic!("the PC's games are loaded");
        };
        let game = apps.iter().find(|a| a.id == app).unwrap().clone();
        let record = &mut f.hosts.list[0].record;
        if layer != "main" {
            record.settings = Some(own());
        }
        if layer == "game" {
            record.save_app_settings(&game.uuid, game.id, own());
        }
        let line = Some(settings_line((1920, 1080, 60, 20_000)));
        f.l.start_failed(launch, "HDR output unavailable", line);
        f.settle();
        click_text(&mut f, "Details");
        f.settle();
        let at = f
            .ctx
            .read_response(Id::unique("launch-settings"))
            .unwrap()
            .rect
            .center();
        f.click_at(at, egui::PointerButton::Primary);
        let expected = match layer {
            "main" => Screen::Settings,
            "pc" => Screen::HostSettings(host),
            _ => Screen::AppSettings(host),
        };
        assert_eq!(f.l.screen, expected, "{layer}");
        assert!(f.no_dialog());
    }
}

#[test]
fn an_unsupported_video_leaves_one_way_back_without_settings_advice() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.start_failed(launch, "This device can’t play this video.", None);
    f.settle();
    assert!(
        shows(&f, "Back")
            && !shows(&f, "Stream settings")
            && !shows(&f, "Test the network")
            && !shows(&f, "Try again")
    );
    assert!(f.frame(tap_key(Key::Enter).to_vec()).is_empty());
    assert!(f.no_dialog());
}

#[test]
fn a_failed_start_on_a_tv_offers_the_network_test() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.tv = true;
    f.l.start_failed(
        launch,
        "The PC did not answer.",
        Some(settings_line((1920, 1080, 60, 20_000))),
    );
    f.settle();
    assert!(shows(&f, "Try again") && !shows(&f, "Stream settings"));
    f.press(Key::Tab);
    assert!(focus_shows(&f, "Details"));
    pad_press(&mut f, Key::Enter);
    f.settle();
    assert!(shows(&f, "Stream settings") && shows(&f, "Hide details"));
    let row = f.ctx.read_response(Id::unique("launch-test")).unwrap();
    let commands = f.click_at(row.rect.center(), egui::PointerButton::Primary);
    assert!(matches!(commands[..], [Command::TestConnection]));
}

#[test]
fn a_pending_port_check_is_neither_a_success_nor_a_second_request() {
    let (mut f, launch) = launching();
    f.connecting = None;
    f.l.start_failed(
        launch,
        "The PC did not answer.",
        Some(settings_line((1920, 1080, 60, 20_000))),
    );
    let (tx, rx) = std::sync::mpsc::channel();
    let Dialog::ConnectFailed { test, .. } = &mut f.l.dialog else {
        unreachable!()
    };
    *test = CardTest::Running(rx);
    f.settle();
    click_text(&mut f, "Details");
    f.settle();
    let row = f.ctx.read_response(Id::unique("launch-test")).unwrap();
    let clear =
        "This network lets streams out. If the stream still fails, check the firewall on the PC.";
    assert!(shows(&f, "Testing…") && !shows(&f, clear));
    assert!(
        f.click_at(row.rect.center(), egui::PointerButton::Primary)
            .is_empty()
    );
    tx.send(Outcome::Clear).unwrap();
    f.settle();
    assert!(shows(&f, clear) && !shows(&f, "Testing…"));
    let (_, rect, clip) = f.placed.iter().find(|(t, ..)| t == "Back").unwrap();
    assert!(
        clip.contains_rect(*rect),
        "a new detail must not push Back outside the card"
    );
}

#[test]
fn a_short_window_keeps_stop_visible_with_an_advisory_and_long_names() {
    let (mut f, mut launch) = interrupted();
    f.size = vec2(480.0, 320.0);
    f.l.settings.language = Language::German;
    launch.app = "A game with a very long edition and expansion title".repeat(2);
    launch.host = "A gaming computer with a very long name".repeat(2);
    launch.stage = "Verbindung wird wiederhergestellt · Versuch 2 von 5".into();
    launch.notice = Some("Steam Performance Overlay is off. ".repeat(10));
    f.connecting = Some(launch);
    f.settle();
    let cancel = f.ctx.read_response(Id::unique("launch-cancel")).unwrap();
    assert!(cancel.has_focus());
    assert!(
        f.ctx.content_rect().contains_rect(cancel.rect.expand(5.0)),
        "{:?}",
        cancel.rect
    );
}

#[test]
fn wheel_scrolling_can_reveal_the_whole_diagnostic_without_moving_focus() {
    let (mut f, launch) = launching();
    f.size = vec2(720.0, 480.0);
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.connecting = None;
    f.l.start_failed(launch, "The PC did not answer. ".repeat(120), None);
    f.settle();
    assert!(
        f.ctx
            .read_response(Id::unique("launch-retry"))
            .unwrap()
            .has_focus()
    );
    f.press(Key::Tab);
    assert!(focus_shows(&f, "Details"));
    f.press(Key::Enter);
    f.settle();
    assert!(focus_shows(&f, "Hide details"));
    assert!(f.drawn.iter().any(|text| text.len() > 2_000));
    f.frame(vec![egui::Event::PointerMoved(pos2(360.0, 120.0))]);
    f.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }]);
    for _ in 0..10 {
        f.settle();
    }
    let (_, rect, clip) = f
        .placed
        .iter()
        .find(|(t, ..)| t == "The stream could not start")
        .unwrap();
    assert!(
        clip.contains_rect(*rect),
        "the start of the message should stay on screen"
    );
    f.press(Key::Tab);
    let test = f.ctx.read_response(Id::unique("launch-test")).unwrap();
    assert!(test.has_focus() && f.ctx.content_rect().contains_rect(test.rect));
}

/// Why no picture came, the way to try again, back and to the details: all in sight without a scroll, on a
/// phone held sideways and on a small screen too.
#[test]
fn a_start_without_a_picture_is_explained_at_one_look_in_a_low_window() {
    for (size, ios, tv) in [
        (vec2(844.0, 390.0), true, false),
        (vec2(720.0, 480.0), false, false),
        (vec2(960.0, 540.0), false, true),
    ] {
        for language in [Language::English, Language::German] {
            let (mut f, launch) = launching();
            f.size = size;
            f.l.settings.language = language;
            f.l.settings.reduce_motion = ReduceMotion::Reduce;
            (f.l.ios, f.l.tv) = (ios, tv);
            f.settle();
            let timed_out = 0x8000_4005_u32 as i32;
            let body = nightjar_desktop_config::failure_text::end_text(
                timed_out,
                47989,
                Some(true),
                Some("client video ping timed out"),
            );
            f.connecting = None;
            let body = body.expect("words for it");
            f.l.connection_failed(launch, body, None, Failure::Start);
            f.settle();
            for id in ["launch-retry", "launch-details", "launch-back"] {
                let rect = f.ctx.read_response(Id::unique(id)).expect(id).rect;
                assert!(
                    f.ctx.content_rect().contains_rect(rect),
                    "{size:?} {language:?} {id}: {rect:?}"
                );
            }
        }
    }
}

#[test]
fn the_actions_fit_small_windows_and_scroll_to_keyboard_focus() {
    let (mut f, launch) = launching();
    f.size = vec2(720.0, 480.0);
    f.l.settings.language = Language::German;
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.connecting = None;
    f.l.connection_failed(
        launch,
        "The PC did not answer. ".repeat(30),
        Some(settings_line((3840, 2160, 120, 45_000))),
        Failure::Reconnect,
    );
    for id in [
        "launch-retry",
        "launch-details",
        "launch-settings",
        "launch-test",
        "launch-back",
    ] {
        f.settle();
        let response = f.ctx.read_response(Id::unique(id)).expect(id);
        assert!(
            response.has_focus(),
            "{id} in {:?}",
            f.ctx.memory(|m| m.focused())
        );
        assert!(response.rect.height() >= 48.0);
        assert!(
            f.ctx.content_rect().contains_rect(response.rect),
            "{id}: {:?}",
            response.rect
        );
        if id == "launch-details" {
            f.press(Key::Enter);
            f.settle();
        }
        f.press(Key::Tab);
    }
}

/// The start of a stream gives up the covers of other pages, and no page but this one asks for the next
/// game's.
#[test]
fn a_start_loads_art_given_up_and_asks_the_pc_for_nothing_else() {
    let mut f = demo_frames(vec2(951., 669.));
    let (id, app) = (f.hosts.list[0].id, 1002);
    let host = &mut f.hosts.list[0];
    let version = host.cover_version(app).to_owned();
    Arc::make_mut(&mut host.art_versions).insert(app, version);
    f.connecting = Some(ConnectingView {
        app: "Open World".into(),
        host: "Living Room PC".into(),
        stage: "Starting video".into(),
        host_id: id,
        app_id: app,
        notice: None,
        hint: None,
    });
    let shown = |f: &Frames, wide: bool| {
        let host = &f.hosts.list[0];
        let art = if wide { &host.hero_art } else { &host.art };
        let Some(Art::Ready(texture)) = art.get(&app) else {
            return false;
        };
        meshes_drawn(f)
            .iter()
            .any(|(mesh, _)| mesh.texture_id == texture.id())
    };
    let asked = |commands: Vec<Command>| {
        let mut wanted = (0, 0);
        for command in commands {
            match command {
                Command::RequestArt { host, app: a, .. } if (host, a) == (id, app) => wanted.0 += 1,
                Command::RequestHeroArt { host, app: a, .. } if (host, a) == (id, app) => {
                    wanted.1 += 1
                }
                _ => {}
            }
        }
        wanted
    };
    for _ in 0..6 {
        f.settle();
    }
    assert!(shown(&f, true), "wide art");
    assert!(!shown(&f, false), "no cover over it");
    assert_eq!(asked(f.frame(Vec::new())), (0, 0), "they are here");

    let host = &mut f.hosts.list[0];
    Arc::make_mut(&mut host.art).insert(app, Art::Dropped);
    Arc::make_mut(&mut host.hero_art).insert(app, Art::Dropped);
    assert_eq!(asked(f.frame(Vec::new())), (1, 1));

    // Art that was never here is not fetched while the stream starts.
    let host = &mut f.hosts.list[0];
    Arc::make_mut(&mut host.art).remove(&app);
    Arc::make_mut(&mut host.hero_art).remove(&app);
    assert_eq!(asked(f.frame(Vec::new())), (0, 0));
}

#[test]
#[ignore = "writes PNGs with NIGHTJAR_SHOTS"]
fn launch_scene_screenshots() {
    use crate::config::Theme;
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    use Language::{English as En, German as De, Japanese as Ja};
    use Theme::{Dark, Light, Oled};
    for (name, width, height, scale, theme, language, failure) in [
        ("start", 1280., 800., 1., Dark, En, false),
        ("start-day", 1280., 800., 1., Light, En, false),
        ("start-hc", 1280., 800., 1., Dark, En, false),
        ("start-4k", 1920., 1080., 2., Dark, En, false),
        ("start-ja", 1280., 720., 1., Dark, Ja, false),
        ("start-tv-de", 960., 540., 2., Dark, De, false),
        ("start-phone-de", 390., 844., 2., Dark, De, false),
        ("start-phone-day", 390., 844., 2., Light, En, false),
        ("start-phone-wide-de", 844., 390., 2., Light, De, false),
        ("start-short-de", 720., 300., 1., Dark, De, false),
        ("retry", 1280., 720., 1., Dark, En, false),
        ("retry-de", 720., 480., 1., Light, De, false),
        ("error", 1280., 800., 1., Dark, En, true),
        ("error-day", 1280., 800., 1., Light, En, true),
        ("error-tv-de", 960., 540., 2., Dark, De, true),
        ("failed-de", 1280., 720., 1., Light, De, true),
        ("failed-ja", 720., 480., 1., Oled, Ja, true),
        ("failed-4k", 1920., 1080., 2., Dark, En, true),
        ("failed-hc", 840., 480., 1., Dark, De, true),
        ("failed-small", 390., 695., 1., Dark, En, true),
    ] {
        // The demo's PC, whose games have art.
        let mut f = demo_frames(vec2(width, height));
        let mut launch = ConnectingView {
            app: "Open World".into(),
            host: "Living Room PC".into(),
            stage: String::new(),
            host_id: f.hosts.list[0].id,
            app_id: 1002,
            notice: None,
            hint: None,
        };
        f.shots = true;
        f.l.tv = name.contains("tv");
        f.native_ppp = scale;
        f.l.settings.ui_zoom = 100;
        f.l.settings.language = language;
        f.l.settings.theme = theme;
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        f.l.settings.high_contrast = name.ends_with("hc");
        f.settle();
        if language == Language::Japanese {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        }
        if failure {
            let (body, failure) = if name.starts_with("error") {
                (
                    tr("The PC did not answer in time.").to_owned(),
                    Failure::Start,
                )
            } else if matches!(name, "failed-de" | "failed-small") {
                // The longest body: a stream a firewall blocks, with the ports to allow.
                let body = format!(
                    "{}\n\n{}\nTCP 48010\nUDP 47998\nUDP 47999\nUDP 48000",
                    tr(
                        "The PC answered, but the stream could not connect to it. A firewall is probably blocking the stream."
                    ),
                    tr(
                        "Ports to allow in the PC’s firewall, and to forward on the router if you play over the internet:"
                    ),
                );
                (body, Failure::Stream)
            } else {
                let body = format!(
                    "{}\n\n{}",
                    tr("The PC did not answer in time."),
                    tr(
                        "Automatic reconnecting stopped. Your game was not quit; check the connection and try again."
                    )
                );
                (body, Failure::Reconnect)
            };
            f.l.connection_failed(
                launch,
                body,
                Some(settings_line((1920, 1080, 60, 20_000))),
                failure,
            );
            if let Dialog::ConnectFailed { test, .. } = &mut f.l.dialog
                && !name.starts_with("error")
            {
                *test = CardTest::Done(Outcome::Clear);
            }
        } else {
            f.l.reconnecting = name.starts_with("retry");
            // The longest of the hints is the TV's.
            launch.hint = Some(if name.contains("tv") || name.contains("phone") {
                "Hold BACK on the remote for the menu or to leave".into()
            } else {
                "Press Start+Back for the menu or to leave".into()
            });
            launch.stage = if f.l.reconnecting {
                trf(
                    "Reconnecting · attempt {} of {}",
                    &[&2, &nightjar_policy::recovery::MAX_ATTEMPTS],
                )
            } else {
                "Starting video".into()
            };
            f.connecting = Some(launch);
        }
        f.settle();
        f.settle();
        f.shoot(&dir, &format!("launch-{name}"));
    }
}
