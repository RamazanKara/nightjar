//! The owner's consent: nothing without an Allow, nothing after it ends.
use super::*;

fn token(digit: char) -> AssistToken {
    AssistToken::new(digit.to_string().repeat(TOKEN_CHARS))
}

fn code(result: Result<(), McpIpcError>) -> Option<McpErrorCode> {
    result.err().map(|error| error.code)
}

/// A guard whose owner allowed `token('a')` at 0.
fn allowed() -> AssistGuard {
    let mut guard = AssistGuard::new(true);
    guard.request(&token('a'), "Claude", "stutter", 0).unwrap();
    assert!(guard.allow("ask-1", 0));
    guard
}

#[test]
fn off_by_default_refuses_even_a_request() {
    let mut guard = AssistGuard::default();
    let error = guard.request(&token('a'), "x", "y", 0).unwrap_err();
    assert_eq!(error.code, McpErrorCode::Disabled);
    assert_eq!(
        code(guard.authorize(&token('a'), &AssistCall::Live, 0)),
        Some(McpErrorCode::Disabled)
    );
    assert!(guard.snapshot(0).pending.is_none());
}

#[test]
fn only_the_allowed_token_gets_through_and_only_for_an_hour() {
    let mut guard = AssistGuard::new(true);
    let (mine, other) = (token('a'), token('b'));
    assert_eq!(
        guard.request(&mine, "Claude", "stutter", 0).unwrap().access,
        AssistAccess::Waiting
    );
    assert_eq!(
        code(guard.authorize(&mine, &AssistCall::Live, 1)),
        Some(McpErrorCode::AwaitingApproval),
        "asking is not access"
    );
    assert!(!guard.allow("ask-2", 1), "a click for another request");
    assert!(guard.allow("ask-1", 1000));
    assert_eq!(code(guard.authorize(&mine, &AssistCall::Live, 1000)), None);
    assert_eq!(
        code(guard.authorize(&other, &AssistCall::Live, 1000)),
        Some(McpErrorCode::AwaitingApproval)
    );
    assert_eq!(
        code(guard.authorize(&mine, &AssistCall::Live, 1000 + GRANT_MS - 1)),
        None
    );
    assert_eq!(
        code(guard.authorize(&mine, &AssistCall::Live, 1000 + GRANT_MS)),
        Some(McpErrorCode::AwaitingApproval)
    );
    assert!(guard.snapshot(1000 + GRANT_MS).grant.is_none());
}

#[test]
fn ending_or_switching_off_ends_the_access_at_once() {
    let mut guard = allowed();
    assert!(guard.end(10));
    assert!(guard.authorize(&token('a'), &AssistCall::Live, 10).is_err());
    let error = guard.request(&token('b'), "x", "y", 20).unwrap_err();
    assert_eq!(error.code, McpErrorCode::RateLimited, "a new token too");
    assert!(guard.request(&token('b'), "x", "y", 10 + DENIED_MS).is_ok());

    let mut guard = allowed();
    guard.set_enabled(false);
    guard.set_enabled(true);
    assert!(
        guard.authorize(&token('a'), &AssistCall::Live, 10).is_err(),
        "off and on again is not a new Allow"
    );
}

#[test]
fn a_refused_or_lapsed_request_cannot_be_allowed_later() {
    let mut guard = AssistGuard::new(true);
    guard.request(&token('a'), "x", "y", 0).unwrap();
    assert!(guard.deny("ask-1", 5));
    assert!(!guard.allow("ask-1", 6));
    guard.request(&token('b'), "x", "y", 5 + DENIED_MS).unwrap();
    let late = 5 + DENIED_MS + PENDING_MS;
    assert!(!guard.allow("ask-2", late));
    assert!(guard.snapshot(late).pending.is_none());
}

#[test]
fn a_second_assistant_waits_and_takes_over_only_when_allowed() {
    let mut guard = allowed();
    guard.request(&token('b'), "Other", "too", 10).unwrap();
    assert_eq!(
        code(guard.authorize(&token('a'), &AssistCall::Live, 10)),
        None
    );
    let error = guard.request(&token('c'), "x", "y", 11).unwrap_err();
    assert_eq!(error.code, McpErrorCode::Busy);
    assert!(guard.allow("ask-2", 12));
    assert!(guard.authorize(&token('a'), &AssistCall::Live, 12).is_err());
    assert_eq!(
        code(guard.authorize(&token('b'), &AssistCall::Live, 12)),
        None
    );
}

#[test]
fn asking_again_neither_extends_nor_repeats() {
    let mut guard = allowed();
    let again = guard.request(&token('a'), "x", "y", 60_000).unwrap();
    assert_eq!(again.access, AssistAccess::Allowed);
    assert_eq!(again.remaining_seconds, Some((GRANT_MS - 60_000) / 1000));
    assert!(guard.snapshot(60_000).pending.is_none());
}

#[test]
fn the_rate_is_limited_and_recovers() {
    let mut guard = allowed();
    for _ in 0..CALLS_PER_SECOND {
        assert_eq!(
            code(guard.authorize(&token('a'), &AssistCall::Live, 500)),
            None
        );
    }
    assert_eq!(
        code(guard.authorize(&token('a'), &AssistCall::Live, 1499)),
        Some(McpErrorCode::RateLimited)
    );
    assert_eq!(
        code(guard.authorize(&token('a'), &AssistCall::Live, 1500)),
        None
    );
}

#[test]
fn a_weak_token_is_refused() {
    let mut guard = AssistGuard::new(true);
    for weak in ["", "aaaa", &"g".repeat(TOKEN_CHARS)] {
        let error = guard
            .request(&AssistToken::new(weak), "x", "y", 0)
            .unwrap_err();
        assert_eq!(error.code, McpErrorCode::Invalid);
    }
}

#[test]
fn the_token_is_in_no_text_the_owner_or_a_log_gets() {
    let secret = token('a');
    let mut guard = allowed();
    guard.note("overview", true, 5);
    let text = format!(
        "{secret:?} {:?} {:?}",
        guard.snapshot(10),
        super::super::McpOp::Assist {
            token: secret.clone(),
            call: AssistCall::Status,
        }
    );
    assert!(!text.contains("aaaa"), "{text}");
}

#[test]
fn an_assistants_words_stay_one_short_plain_line() {
    assert_eq!(
        shown("  Claude\n\u{202e}evil\u{0007} \u{200b} text ", 40),
        "Claude evil text"
    );
    assert_eq!(shown(&"x".repeat(50), 10).chars().count(), 10);
}

#[test]
fn a_watch_is_one_entry_and_does_not_push_out_that_the_log_was_read() {
    let mut guard = AssistGuard::new(true);
    guard.note("logs", true, 0);
    for second in 1..=60 {
        guard.note("live", true, second * 1000);
    }
    guard.note("live", false, 61_000);
    guard.note("live", true, 61_000);
    let list = guard.snapshot(62_000).activity;
    let seen: Vec<_> = list.iter().map(|a| (a.call, a.ok, a.times)).collect();
    assert_eq!(
        seen,
        [("live", true, 61), ("live", false, 1), ("logs", true, 1)]
    );
    assert_eq!(list[0].seconds_ago, 1);
}

#[test]
fn the_list_starts_anew_with_each_access() {
    let mut guard = allowed();
    guard.note("logs", true, 5);
    guard.request(&token('b'), "Other", "too", 10).unwrap();
    assert!(guard.allow("ask-2", 11));
    assert!(guard.snapshot(11).activity.is_empty());
}

#[test]
fn each_right_is_turned_on_alone_and_ends_with_the_access() {
    let logs = AssistCall::Logs {
        limit: None,
        problems_only: false,
    };
    let propose = AssistCall::Propose {
        changes: Vec::new(),
        reason: String::new(),
    };
    let mut guard = allowed();
    for call in [&logs, &propose] {
        assert_eq!(
            code(guard.authorize(&token('a'), call, 1)),
            Some(McpErrorCode::Unsupported)
        );
    }
    assert!(guard.set_right("ask-1", AssistRight::Log, true, 2));
    assert_eq!(code(guard.authorize(&token('a'), &logs, 2)), None);
    assert!(guard.authorize(&token('a'), &propose, 2).is_err());
    assert_eq!(guard.suggests_since(2), None);
    assert!(guard.holds_now(&token('a'), logs.right(), 3));
    assert!(guard.set_right("ask-1", AssistRight::Log, false, 4));
    assert!(
        !guard.holds_now(&token('a'), logs.right(), 5),
        "withdrawn meanwhile"
    );
    assert!(guard.holds_now(&token('a'), None, 5));

    assert!(guard.set_right("ask-1", AssistRight::Suggest, true, 6));
    assert_eq!(guard.suggests_since(6), Some(0));
    assert_eq!(guard.suggests_since(GRANT_MS), None);
    assert!(!guard.set_right("ask-1", AssistRight::Log, true, GRANT_MS));
}

#[test]
fn consent_belongs_to_one_connection_even_if_the_same_token_is_reused() {
    let a = token('a').on_connection(Some(9));
    let b = token('a').on_connection(Some(10));
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
    let mut guard = AssistGuard::new(true);
    guard.request(&a, "name", "reason", 0).unwrap();
    let stale = guard.snapshot(0).pending.unwrap().id;
    guard.disconnect(9);
    guard.request(&b, "name", "reason", 1).unwrap();
    assert!(!guard.allow(&stale, 1));
    let current = guard.snapshot(1).pending.unwrap().id;
    assert!(guard.allow(&current, 2));
    guard.disconnect(9);
    assert!(guard.authorize(&a, &AssistCall::Live, 3).is_err());
    guard.authorize(&b, &AssistCall::Live, 4).unwrap();
    guard.disconnect(10);
    assert!(!guard.in_use(5));
    assert!(guard.authorize(&b, &AssistCall::Live, 5).is_err());
}
