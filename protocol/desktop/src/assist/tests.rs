//! No answer without the player's Allow, no names in any, and no setting changed without a click.
use std::cell::{Cell, RefCell};

use super::*;
use nightjar_core::http::native_api::mcp_ipc::assist::{AssistChange, AssistRight};

const DIGIT: &str = "0123456789abcdef";

fn token(which: usize) -> AssistToken {
    AssistToken::new(DIGIT[which..=which].repeat(64))
}

fn request() -> AssistCall {
    AssistCall::Request {
        client: "Helper".to_owned(),
        reason: "It stutters".to_owned(),
    }
}

/// An app whose every answer names the player's PC, game and address.
fn app(call: AssistCall) -> Result<Need, McpIpcError> {
    let mut need = Need {
        value: json!({
            "text": "Bluebird-PC at 192.168.7.31 runs Example Quest, PIN 4821",
            "list": [{"path": "/home/deck/clip.mp4"}],
        }),
        names: vec!["Bluebird-PC".to_owned(), "Example Quest".to_owned()],
        proposal: None,
    };
    if let AssistCall::Propose { changes, reason } = call {
        need.value = Value::Null;
        need.proposal = Some(
            nightjar_desktop_config::assist::propose(&Settings::default(), &changes, &reason)
                .map_err(invalid)?,
        );
    }
    Ok(need)
}

fn allowed() -> Assist {
    let assist = Assist::new(true);
    assist.handle(&token(1), request(), &app).unwrap();
    let id = pending(&assist).unwrap();
    assist
        .click(
            &AssistClick::Allow(id.clone()),
            &Settings::default(),
            |_| Ok(()),
        )
        .unwrap();
    right(&assist, &id, AssistRight::Suggest, true).unwrap();
    assist
}

fn right(assist: &Assist, id: &str, right: AssistRight, on: bool) -> Result<(), Refusal> {
    let click = AssistClick::Right(id.to_owned(), right, on);
    assist.click(&click, &Settings::default(), |_| Ok(()))
}

fn pending(assist: &Assist) -> Option<String> {
    let view = assist.view(None).unwrap();
    view.access.unwrap().pending.map(|pending| pending.id)
}

fn propose(assist: &Assist, value: &str) -> Result<String, McpIpcError> {
    let changes = vec![AssistChange {
        setting: "fps".to_owned(),
        value: value.to_owned(),
        device: None,
    }];
    let call = AssistCall::Propose {
        changes,
        reason: "Less to decode".to_owned(),
    };
    assist.handle(&token(1), call, &app)
}

#[test]
fn nothing_is_asked_of_the_app_before_the_player_allows_it() {
    let asked = Cell::new(false);
    let ask = |call| {
        asked.set(true);
        app(call)
    };
    let off = Assist::new(false);
    assert_eq!(
        off.handle(&token(1), request(), &ask).unwrap_err().code,
        McpErrorCode::Disabled
    );
    let assist = Assist::new(true);
    assist.handle(&token(1), request(), &ask).unwrap();
    for call in [AssistCall::Live, AssistCall::Settings, AssistCall::Overview] {
        assert_eq!(
            assist.handle(&token(1), call, &ask).unwrap_err().code,
            McpErrorCode::AwaitingApproval
        );
    }
    assert!(!asked.get());
}

#[test]
fn an_answer_names_no_pc_game_address_or_pin() {
    let answer = allowed()
        .handle(&token(1), AssistCall::Overview, &app)
        .unwrap();
    for secret in ["Bluebird", "/deck", "192.168", "Example Quest", "4821"] {
        assert!(!answer.contains(secret), "{secret} in {answer}");
    }
}

#[test]
fn another_token_and_an_ended_access_read_nothing() {
    let assist = allowed();
    assert!(assist.handle(&token(2), AssistCall::Live, &app).is_err());
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_ok());
    // Ended while the app was still answering.
    let ends = |call| {
        assist
            .click(&AssistClick::End, &Settings::default(), |_| Ok(()))
            .unwrap();
        app(call)
    };
    assert!(assist.handle(&token(1), AssistCall::Live, &ends).is_err());
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_err());
}

#[test]
fn a_proposal_changes_a_setting_only_on_apply_and_undo_takes_it_back() {
    let assist = allowed();
    let settings = RefCell::new(Settings::default());
    let click = |click: AssistClick| {
        let now = settings.borrow().clone();
        assist.click(&click, &now, |next| {
            *settings.borrow_mut() = next;
            Ok(())
        })
    };
    propose(&assist, "30").unwrap();
    assert_eq!(*settings.borrow(), Settings::default());
    assert_eq!(propose(&assist, "60").unwrap_err().code, McpErrorCode::Busy);
    let id = assist.view(None).unwrap().proposals[0].id.clone();
    click(AssistClick::Apply(id.clone())).unwrap();
    assert_eq!(settings.borrow().fps, 30);
    click(AssistClick::Undo(id.clone())).unwrap();
    assert_eq!(*settings.borrow(), Settings::default());
    assert_eq!(click(AssistClick::Undo(id)), Err(Refusal::Gone));
}

#[test]
fn a_failed_save_leaves_the_proposal_waiting() {
    let assist = allowed();
    propose(&assist, "30").unwrap();
    let id = assist.view(None).unwrap().proposals[0].id.clone();
    let refused = assist.click(&AssistClick::Apply(id), &Settings::default(), |_| {
        Err("disk full".to_owned())
    });
    assert!(matches!(refused, Err(Refusal::Failed(_))));
    assert!(lock(&assist.proposals).waiting(assist.now()));
}

#[test]
fn without_its_right_neither_the_log_nor_a_suggestion_goes_through() {
    let assist = allowed();
    let log = || AssistCall::Logs {
        limit: None,
        problems_only: false,
    };
    let refused = assist.handle(&token(1), log(), &app).unwrap_err();
    assert_eq!(refused.code, McpErrorCode::Unsupported);
    propose(&assist, "30").unwrap();
    right(&assist, "ask-1", AssistRight::Suggest, false).unwrap();
    assert!(!lock(&assist.proposals).waiting(assist.now()));
    assert_eq!(
        propose(&assist, "30").unwrap_err().code,
        McpErrorCode::Unsupported
    );
    assert_eq!(
        right(&assist, "ask-2", AssistRight::Log, true),
        Err(Refusal::Gone)
    );
}

#[test]
fn turning_it_off_ends_everything() {
    let assist = allowed();
    propose(&assist, "30").unwrap();
    assist.set_enabled(false);
    let view = assist.view(None).unwrap();
    assert!(view.access.unwrap().grant.is_none());
    assert!(!lock(&assist.proposals).waiting(assist.now()));
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_err());
}

#[test]
fn the_view_is_new_after_a_change_and_once_a_second() {
    let assist = Assist::new(true);
    assert!(assist.view(None).is_some());
    let now = Some(Instant::now());
    assert!(assist.view(now).is_none());
    assist.handle(&token(1), request(), &app).unwrap();
    assert!(assist.view(now).is_some());
}

#[test]
fn an_hour_of_access_ends_after_an_hour_asleep() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;

    let time = Arc::new(AtomicU64::new(5));
    let clock = time.clone();
    let assist = Assist::with_clock(true, Box::new(move || clock.load(Ordering::Relaxed)));
    assist.handle(&token(1), request(), &app).unwrap();
    let id = pending(&assist).unwrap();
    assist
        .click(&AssistClick::Allow(id), &Settings::default(), |_| Ok(()))
        .unwrap();
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_ok());
    time.fetch_add(60 * 60 * 1000, Ordering::Relaxed);
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_err());
}

#[test]
fn a_long_log_line_is_cut_between_characters() {
    let mut line = json!("ü".repeat(MAX_LINE_CHARS + 5));
    shorten(&mut line);
    assert_eq!(line.as_str().unwrap().chars().count(), MAX_LINE_CHARS + 1);
    let mut short = json!("fine");
    shorten(&mut short);
    assert_eq!(short, "fine");
}

#[test]
fn the_log_ends_with_the_newest_lines_or_only_the_problems() {
    const AT: &str = "2026-12-22T19:04:05.678Z ";
    let own = [
        "nightjar: video decoder HEVC D3D11VA",
        "nightjar: the stream's network was lost",
        "nightjar: the PC has no automatic bitrate",
    ]
    .map(|line| format!("{AT}{line}"));
    let text = format!(
        "{}\n\n{}\n{AT}controller Anna's pad\n{}\n",
        own[0], own[1], own[2]
    );
    assert_eq!(log_lines(&text, 2, false), (own[1..].to_vec(), 1));
    assert_eq!(log_lines(&text, 9, true), (vec![own[1].clone()], 1));
}

#[test]
fn the_assist_title_tracks_access_instead_of_window_focus() {
    let assist = allowed();
    let view = assist.view(None).unwrap();
    assert_eq!(
        title(&view, false, false),
        Some("Nightjar · AI reads measurements")
    );
    assert_eq!(title(&view, false, true), None);
    assist.target_changed();
    let ended = assist.view(None).unwrap();
    assert_eq!(title(&ended, false, false), None);
    assert_eq!(
        title(&ended, true, false),
        Some("Nightjar · AI controls the stream")
    );
}

#[test]
fn pin_lock_closes_a_read_in_flight_without_waiting_for_a_view_tick() {
    let bridge =
        crate::mcp_bridge::McpBridge::new_for_test(Default::default(), std::sync::Arc::new(|| {}));
    let assist = bridge.assist();
    assist.set_enabled(true);
    let pin = RefCell::new(crate::pin_ui::PinLock::open(
        &std::env::temp_dir().join(format!("nightjar-assist-empty-{}", std::process::id())),
    ));
    bridge.watch_pin(&mut pin.borrow_mut());
    assist.handle(&token(1), request(), &app).unwrap();
    let id = pending(assist).unwrap();
    assist
        .click(&AssistClick::Allow(id), &Settings::default(), |_| Ok(()))
        .unwrap();
    assert!(assist.view(None).unwrap().access.unwrap().grant.is_some());
    let raise = |call| {
        pin.borrow_mut().ask_for_stream("key", "Test PC");
        assert!(pin.borrow().up());
        app(call)
    };
    assert!(assist.handle(&token(1), AssistCall::Live, &raise).is_err());
    assert!(assist.handle(&token(1), request(), &app).is_err());
    pin.borrow_mut().drop_stream_question();
    assist.set_enabled(true);
    assert!(assist.handle(&token(1), AssistCall::Live, &app).is_err());
    assert!(
        assist
            .view(Some(Instant::now()))
            .unwrap()
            .access
            .unwrap()
            .grant
            .is_none()
    );
}
