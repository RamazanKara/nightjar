use super::*;
use rubylight_native_api::error::ApiError;
use rubylight_native_api::session::{Action, Owner};
use std::sync::atomic::{AtomicUsize, Ordering};

fn session(state: SessionState, actions: &[(ActionId, bool, Option<ErrorCode>)]) -> Session {
    Session {
        revision: 1,
        state,
        owner: Owner::You,
        app: None,
        game_running: true,
        since_unix_ms: None,
        suspended_until_unix_ms: None,
        launcher: None,
        launch_step: None,
        radeon_profile: None,
        microphone_busy: false,
        playing_on: None,
        moved_to: None,
        owns_game: false,
        press_failed: false,
        actions: actions
            .iter()
            .map(|&(id, allowed, reason)| Action {
                id,
                allowed,
                reason,
            })
            .collect(),
    }
}

fn exits(entries: &[Entry]) -> Vec<HostExit> {
    entries.iter().map(|e| e.exit).collect()
}

fn foreground() -> QuitTarget {
    Ok(GameTarget::parse(
        "7.321cc676-7410-4bdf-bd40-ad077d399d19.1",
    ))
}

#[test]
fn restoring_the_pc_requires_a_foreground_game_even_on_legacy_hosts() {
    let separate = Ok(Some(GameTarget::for_stream(
        7,
        "321cc676-7410-4bdf-bd40-ad077d399d19",
    )));
    assert!(HostExit::End.applies_to(&foreground()));
    for game in [separate, Ok(None)] {
        assert!(!HostExit::End.applies_to(&game));
        assert!(HostExit::CloseGame.applies_to(&game));
        assert!(HostExit::QuitApp.applies_to(&game));
    }
    for exit in [HostExit::End, HostExit::CloseGame, HostExit::QuitApp] {
        assert!(!exit.applies_to(&Err(Error::NotPaired)));
        assert!(!exit.applies_to(&Ok(Some(GameTarget::for_stream(7, "bad")))));
    }
}

#[test]
fn close_game_needs_host_control_and_quit_game_is_the_fallback() {
    let with = actions(true, true, None);
    assert_eq!(exits(&with), [HostExit::End, HostExit::CloseGame]);
    let without = actions(true, false, None);
    assert_eq!(exits(&without), [HostExit::End, HostExit::QuitApp]);
    assert!(
        !exits(&without).contains(&HostExit::CloseGame),
        "never offered without host control"
    );
    // No Launch permission: neither of them is offered.
    assert!(actions(false, true, None).is_empty());
    assert!(actions(false, false, None).is_empty());
    assert!(
        with.iter().chain(&without).all(|e| e.blocked.is_none()),
        "nothing is blocked before the host speaks"
    );
}

#[test]
fn nothing_is_offered_until_the_permissions_are_read() {
    let mut unknown = Hints::default();
    let mut state = State::new();
    assert!(
        state.actions(unknown, &foreground()).is_empty(),
        "no Launch permission known: no exits"
    );
    state.launch = Some(true);
    assert_eq!(
        exits(&state.actions(unknown, &foreground())),
        [HostExit::QuitApp]
    );
    unknown.targeted_end = true;
    state.targeted_end = Some(false);
    assert_eq!(
        exits(&state.actions(unknown, &foreground())),
        [HostExit::QuitApp]
    );
    state.targeted_end = Some(true);
    assert_eq!(
        exits(&state.actions(unknown, &foreground())),
        [HostExit::End, HostExit::QuitApp]
    );
    state.host_control = Some(true);
    assert_eq!(
        exits(&state.actions(unknown, &foreground())),
        [HostExit::End, HostExit::CloseGame]
    );
    state.launch = Some(false);
    assert!(state.actions(unknown, &foreground()).is_empty());
}

#[test]
fn a_separate_game_can_quit_even_when_the_cached_pc_session_is_idle_or_someone_elses() {
    let separate = Ok(Some(GameTarget::for_stream(
        7,
        "321cc676-7410-4bdf-bd40-ad077d399d19",
    )));
    let hints = Hints {
        launch: true,
        host_control: true,
        targeted_end: true,
    };
    for (state, reason) in [
        (SessionState::Idle, ErrorCode::NoSession),
        (SessionState::Streaming, ErrorCode::NotSessionOwner),
    ] {
        let cached = session(state, &[(ActionId::CloseGame, false, Some(reason))]);
        let menu = |hints| stream_actions(hints, Some(&cached), &separate);
        assert_eq!(
            menu(hints),
            [Entry {
                exit: HostExit::CloseGame,
                blocked: None
            }]
        );
        assert_eq!(
            exits(&menu(Hints {
                host_control: false,
                ..hints
            })),
            [HostExit::QuitApp]
        );
        assert!(
            menu(Hints {
                launch: false,
                ..hints
            })
            .is_empty()
        );
        assert!(stream_actions(hints, Some(&cached), &Err(Error::NotPaired)).is_empty());
        let ordinary = stream_actions(hints, Some(&cached), &foreground());
        assert_eq!(ordinary[1].blocked.is_none(), state == SessionState::Idle);
    }
}

#[test]
fn a_new_permission_denial_outweighs_cached_grants_even_after_a_successful_launch() {
    let separate = Ok(Some(GameTarget::for_stream(
        7,
        "321cc676-7410-4bdf-bd40-ad077d399d19",
    )));
    let hints = Hints {
        launch: true,
        host_control: true,
        targeted_end: true,
    };
    for reason in [
        ErrorCode::HostControlRequired,
        ErrorCode::PermissionRequired,
    ] {
        let cached = session(
            SessionState::Idle,
            &[
                (ActionId::End, false, Some(ErrorCode::NoSession)),
                (ActionId::CloseGame, false, Some(reason)),
            ],
        );
        for target in [&foreground(), &separate] {
            let entries = stream_actions(hints, Some(&cached), target);
            let close = entries
                .iter()
                .find(|e| e.exit == HostExit::CloseGame)
                .unwrap();
            assert!(close.blocked.is_some(), "{reason:?}");
            let classic = stream_actions(
                Hints {
                    host_control: false,
                    ..hints
                },
                Some(&cached),
                target,
            );
            assert_eq!(
                classic.last().unwrap().blocked.is_some(),
                reason == ErrorCode::PermissionRequired
            );
        }
    }
}

#[test]
fn the_host_can_block_an_action_with_a_reason() {
    let busy = session(
        SessionState::Launching,
        &[
            (ActionId::End, false, Some(ErrorCode::SessionBusy)),
            (ActionId::CloseGame, false, Some(ErrorCode::SessionBusy)),
        ],
    );
    let entries = actions(true, true, Some(&busy));
    assert!(
        entries
            .iter()
            .all(|e| e.blocked == Some("The PC is busy. Try again in a moment."))
    );
    let other = session(
        SessionState::Streaming,
        &[(ActionId::End, false, Some(ErrorCode::NotSessionOwner))],
    );
    assert_eq!(
        actions(true, false, Some(&other))[0].blocked,
        Some("This session belongs to another device.")
    );
    // The classic quit is not a native action: the session's list never blocks it.
    assert_eq!(actions(true, false, Some(&other))[1].blocked, None);
    let ready = session(
        SessionState::Streaming,
        &[
            (ActionId::End, true, None),
            (ActionId::CloseGame, true, None),
        ],
    );
    assert!(
        actions(true, true, Some(&ready))
            .iter()
            .all(|e| e.blocked.is_none())
    );
}

/// The desktop has no game to quit: Leave, and giving the PC its screen and sound back, are left.
#[test]
fn the_desktop_offers_no_way_to_quit_a_game() {
    let offered = |leaving| {
        [HostExit::End, HostExit::CloseGame, HostExit::QuitApp]
            .into_iter()
            .filter(|exit| exit.offered(leaving))
            .collect::<Vec<_>>()
    };
    assert_eq!(offered(Leaving::Desktop), [HostExit::End]);
    assert_eq!(offered(Leaving::Game).len(), 3);
    assert_eq!(offered(Leaving::QuitsGame).len(), 3);
}

#[test]
fn what_each_exit_keeps_is_said_before_it_runs() {
    let end = HostExit::End.confirm(Leaving::Game);
    assert!(end.contains("The game keeps running"));
    // Unlike Disconnect, which leaves the PC as the stream had it: End gives it back.
    assert!(end.contains("gets its screen and sound back"));
    // The PC's desktop has no game to speak of.
    let desktop = HostExit::End.confirm(Leaving::Desktop);
    assert!(desktop.contains("gets its screen and sound back") && !desktop.contains("game"));
    assert!(!PROGRAMS_KEEP_RUNNING.contains("game"));
    assert!(
        HostExit::CloseGame
            .confirm(Leaving::Game)
            .contains("Unsaved progress will be lost")
    );
    let quit = HostExit::QuitApp.confirm(Leaving::Game);
    assert!(quit.contains("Quit the game"));
    assert_eq!(HostExit::End.label(), "Leave and restore PC");
}

#[test]
fn connection_facts_read_like_android() {
    let lines = connection_lines(
        "GAMING-PC",
        "HEVC",
        (1920, 1080, 60),
        20_000,
        "Home Wi-Fi",
        Some("4.0 ms RTT (±1.0), 0.0% frames lost"),
    );
    assert_eq!(lines[0], ("PC", "GAMING-PC".to_owned()));
    assert_eq!(lines[2].1, "1920 × 1080 at 60 fps");
    assert_eq!(lines[3].1, "20 Mbps");
    assert_eq!(lines[4], ("Link", "Home Wi-Fi".to_owned()));
    assert_eq!(lines[5].0, "Connection");
    let lines = connection_lines("PC", "AV1", (2560, 1440, 120), 12_500, "", None);
    assert_eq!(lines[3].1, "12.5 Mbps");
    assert_eq!(lines.len(), 4);
}

#[test]
fn polling_is_gated_by_the_intervals_and_stops_for_a_host_without_radeon() {
    let start = Instant::now();
    let mut gate = Gate::new(RADEON_INTERVAL, SESSION_INTERVAL);
    assert_eq!(
        gate.due(start),
        Due {
            session: true,
            radeon: true
        },
        "the first reads are due at once"
    );
    gate.session_read(start);
    gate.radeon_read(start);
    let at = |ms| start + Duration::from_millis(ms);
    assert_eq!(
        gate.due(at(500)),
        Due {
            session: false,
            radeon: false
        }
    );
    assert_eq!(gate.wait(at(500)), Duration::from_millis(500));
    // Radeon: once a second at most. Session: every two seconds.
    assert_eq!(
        gate.due(at(999)),
        Due {
            session: false,
            radeon: false
        }
    );
    assert_eq!(
        gate.due(at(1000)),
        Due {
            session: false,
            radeon: true
        }
    );
    gate.radeon_read(at(1000));
    assert_eq!(
        gate.due(at(1999)),
        Due {
            session: false,
            radeon: false
        }
    );
    assert_eq!(
        gate.due(at(2000)),
        Due {
            session: true,
            radeon: true
        }
    );
    // A read that took a while counts from when it finished.
    gate.radeon_read(at(2300));
    assert!(!gate.due(at(3200)).radeon);
    assert!(gate.due(at(3300)).radeon);
    // A failed write brings the next read forward.
    gate.radeon_now();
    assert!(gate.due(at(2301)).radeon);
    // A host without Radeon endpoints is not asked again; the session still is.
    gate.radeon_missing();
    gate.session_read(at(4000));
    assert_eq!(
        gate.due(at(9000)),
        Due {
            session: true,
            radeon: false
        }
    );
    assert_eq!(gate.wait(at(4500)), Duration::from_millis(1500));
}

// A host that counts what it is asked, with the doc's Radeon answer.
struct Fake {
    reported_id: Option<&'static str>,
    https_id: Option<&'static str>,
    launch: bool,
    caps_denied: Option<u16>,
    session_reply: Option<std::sync::mpsc::Receiver<Result<Session, Error>>>,
    reads: Arc<AtomicUsize>,
    read_times: Arc<Mutex<Vec<Instant>>>,
    sessions: Arc<AtomicUsize>,
    writes: Arc<Mutex<Vec<SettingsWrite>>>,
    actions: Arc<Mutex<Vec<ActionId>>>,
    quits: Arc<AtomicUsize>,
    radeon: Arc<Mutex<Option<Radeon>>>,
    write_error: Option<ErrorCode>,
    write_missing: bool,
    quit: Result<bool, u16>,
    /// The capabilities' features.
    features: Vec<String>,
}

struct Counters {
    reads: Arc<AtomicUsize>,
    read_times: Arc<Mutex<Vec<Instant>>>,
    sessions: Arc<AtomicUsize>,
    writes: Arc<Mutex<Vec<SettingsWrite>>>,
    actions: Arc<Mutex<Vec<ActionId>>>,
    quits: Arc<AtomicUsize>,
}

fn radeon_json(writable: bool) -> Radeon {
    serde_json::from_str(&format!(
        r#"{{ "revision": 1, "state": "configurable", "host_control": true, "writable_now": {writable},
              "gpus": [{{ "id": 5, "name": "AMD Radeon", "driver": "1", "settings": [
                {{ "id": "anti_lag.enabled", "group": "anti_lag", "kind": "toggle", "state": "configurable", "value": true }},
                {{ "id": "chill.max_fps", "group": "chill", "kind": "integer", "state": "configurable", "value": 100,
                   "range": {{ "min": 30, "max": 300, "step": 10 }} }}] }}] }}"#
    ))
    .unwrap()
}

fn fake(writable: bool) -> (Fake, Counters) {
    let counters = Counters {
        reads: Arc::default(),
        read_times: Arc::default(),
        sessions: Arc::default(),
        writes: Arc::default(),
        actions: Arc::default(),
        quits: Arc::default(),
    };
    let fake = Fake {
        reported_id: Some("x"),
        https_id: Some("x"),
        launch: true,
        caps_denied: None,
        session_reply: None,
        reads: counters.reads.clone(),
        read_times: counters.read_times.clone(),
        sessions: counters.sessions.clone(),
        writes: counters.writes.clone(),
        actions: counters.actions.clone(),
        quits: counters.quits.clone(),
        radeon: Arc::new(Mutex::new(Some(radeon_json(writable)))),
        write_error: None,
        write_missing: false,
        quit: Ok(true),
        features: vec![feature::TARGETED_END.into()],
    };
    (fake, counters)
}

fn api_error(status: u16, code: ErrorCode, setting: Option<&str>) -> Error {
    Error::Api {
        status,
        error: Box::new(ApiError {
            setting: setting.map(str::to_owned),
            ..ApiError::new(code, "host words")
        }),
    }
}

impl Api for Fake {
    fn server_id(&self) -> &str {
        "x"
    }
    fn server_info_id(&self) -> Result<String, Error> {
        self.https_id.map(String::from).ok_or(Error::NotPaired)
    }
    fn capabilities(&self) -> Result<Capabilities, Error> {
        if let Some(status) = self.caps_denied {
            return Err(api_error(status, ErrorCode::PermissionRequired, None));
        }
        let mut caps: Capabilities = serde_json::from_str(
            r#"{ "api_version": 1, "host": { "name": "PC", "version": "3", "unique_id": "x" }, "features": [],
                     "permissions": { "list": true, "view": true, "launch": true, "host_control": true } }"#,
        )
        .unwrap();
        caps.host.unique_id = self
            .reported_id
            .ok_or_else(|| Error::NotFound("caps".into()))?
            .into();
        caps.permissions.launch = self.launch;
        caps.features = self.features.clone();
        Ok(caps)
    }
    fn session(&self) -> Result<Session, Error> {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        if let Some(reply) = &self.session_reply {
            return reply.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        Ok(session(
            SessionState::Streaming,
            &[
                (ActionId::End, true, None),
                (ActionId::CloseGame, true, None),
            ],
        ))
    }
    fn session_action(&self, action: ActionId) -> Result<Session, Error> {
        self.actions.lock().unwrap().push(action);
        match self.write_error {
            Some(code) => Err(api_error(403, code, None)),
            None => Ok(session(SessionState::Stopping, &[])),
        }
    }
    fn quit_app(&self) -> Result<bool, Error> {
        self.quits.fetch_add(1, Ordering::SeqCst);
        self.quit.map_err(|code| Error::Status {
            code: i32::from(code),
            message: String::new(),
        })
    }
    fn radeon(&self) -> Result<Radeon, Error> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.read_times.lock().unwrap().push(Instant::now());
        self.radeon
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::NotFound("radeon".into()))
    }
    fn write_radeon(&self, write: &SettingsWrite) -> Result<Radeon, Error> {
        self.writes.lock().unwrap().push(write.clone());
        if self.write_missing {
            return Err(Error::NotFound("radeon".into()));
        }
        match self.write_error {
            Some(code) => Err(api_error(409, code, Some("chill.max_fps"))),
            None => Ok(radeon_json(true)),
        }
    }
}

fn open(fake: Fake, session_ms: u64, radeon_ms: u64) -> Page {
    Page::open_with(
        move || Ok(fake),
        Arc::new(|| {}),
        Duration::from_millis(session_ms),
        Duration::from_millis(radeon_ms),
    )
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn editable_row(page: &Page, id: &str) -> Row {
    page.state().radeon.panel.unwrap().find(id).unwrap().clone()
}

#[test]
fn the_host_menu_follows_the_capability_and_a_refusal_keeps_the_hosts_words() {
    assert!(
        !State::new().host_menu(),
        "nothing is offered before the capabilities answer"
    );
    let (mut fake, _) = fake(false);
    fake.features = vec!["native_api".into(), feature::COUCH_MENU.into()];
    let page = open(fake, 1000, 1000);
    until("capabilities", || page.state().couch_menu.is_some());
    assert!(page.state().host_menu());

    assert_eq!(host_menu_result(Ok(CouchMenu { open: true })), Ok(()));
    assert!(
        host_menu_result(Ok(CouchMenu { open: false })).is_err(),
        "a menu still closed is no success"
    );
    for code in [
        ErrorCode::NoSession,
        ErrorCode::NotSessionOwner,
        ErrorCode::PermissionRequired,
        ErrorCode::TemporarilyUnavailable,
    ] {
        let error = host_menu_result(Err(api_error(409, code, None))).unwrap_err();
        assert!(error.contains("host words"), "{code:?}: {error}");
    }
}

#[test]
fn it_polls_only_while_the_page_is_open() {
    let (fake, counters) = fake(true);
    let page = open(fake, 20, 20);
    until("a few reads", || {
        counters.reads.load(Ordering::SeqCst) >= 3 && counters.sessions.load(Ordering::SeqCst) >= 2
    });
    let state = page.state();
    assert_eq!(state.launch, Some(true));
    assert_eq!(state.host_control, Some(true));
    assert!(state.session.is_some() && state.radeon.panel.is_some());
    assert!(
        !state.host_menu(),
        "no host menu without session.couch_menu"
    );
    drop(page);
    // The worker ends after the call in flight: give it a moment, then nothing more arrives.
    std::thread::sleep(Duration::from_millis(100));
    let (reads, sessions) = (
        counters.reads.load(Ordering::SeqCst),
        counters.sessions.load(Ordering::SeqCst),
    );
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        counters.reads.load(Ordering::SeqCst),
        reads,
        "no Radeon reads after the page closed"
    );
    assert_eq!(
        counters.sessions.load(Ordering::SeqCst),
        sessions,
        "no session reads after the page closed"
    );
}

#[test]
fn radeon_is_read_at_most_once_per_interval() {
    let (fake, counters) = fake(true);
    let page = open(fake, 10_000, 100);
    // Wait for reads rather than for time: the check is on the gaps the host saw, which
    // can only be longer than the interval on a slow machine, never shorter.
    until("four reads", || counters.reads.load(Ordering::SeqCst) >= 4);
    drop(page);
    let times = counters.read_times.lock().unwrap().clone();
    for pair in times.windows(2) {
        let gap = pair[1].duration_since(pair[0]);
        assert!(
            gap >= Duration::from_millis(100),
            "two Radeon reads {gap:?} apart at a 100 ms interval"
        );
    }
}

#[test]
fn a_write_goes_out_only_when_the_panel_allows_it() {
    // Host control but no owned session: writable_now is false, so nothing is sent.
    let (fake, counters) = fake(false);
    let page = open(fake, 1000, 1000);
    until("the panel", || page.state().radeon.panel.is_some());
    let row = editable_row(&page, "anti_lag.enabled");
    assert_eq!(row.mode, Mode::Value);
    assert!(!page.write(&row, Value::Bool(false)));
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        counters.writes.lock().unwrap().is_empty(),
        "no write without writable_now"
    );
}

#[test]
fn a_write_sends_the_value_and_the_answer_replaces_the_panel() {
    let (fake, counters) = fake(true);
    let page = open(fake, 1000, 1000);
    until("the panel", || page.state().radeon.panel.is_some());
    let row = editable_row(&page, "chill.max_fps");
    assert_eq!(row.mode, Mode::Edit);
    let value = row.step(1).unwrap();
    assert_eq!(
        value,
        Value::Integer(110),
        "100 plus the host's step of 10 (20 presses cross 30..300 is 10)"
    );
    assert!(page.write(&row, value));
    // While it is in flight, a second write is refused.
    until("the write", || !counters.writes.lock().unwrap().is_empty());
    let sent = counters.writes.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].gpu, 5);
    assert_eq!(
        sent[0].changes,
        [Change {
            id: "chill.max_fps".into(),
            value: Value::Integer(110)
        }]
    );
    until("the answer", || page.state().radeon.pending.is_none());
    assert!(page.state().radeon.write_failure.is_none());
}

#[test]
fn a_second_write_is_refused_while_one_is_in_flight() {
    let (fake, _counters) = fake(true);
    let page = open(fake, 1000, 1000);
    until("the panel", || page.state().radeon.panel.is_some());
    let row = editable_row(&page, "chill.max_fps");
    // The state a first write leaves behind until the worker answers.
    Arc::make_mut(&mut lock(&page.shared)).radeon.pending = Some((5, "anti_lag.enabled".into()));
    assert!(!page.write(&row, Value::Integer(110)));
    Arc::make_mut(&mut lock(&page.shared)).radeon.pending = None;
    assert!(page.write(&row, Value::Integer(110)));
}

#[test]
fn a_rejected_write_shows_inline_and_reads_the_value_back() {
    let (mut fake, counters) = fake(true);
    fake.write_error = Some(ErrorCode::DriverRejected);
    let page = open(fake, 1000, 10_000);
    until("the panel", || page.state().radeon.panel.is_some());
    let before = counters.reads.load(Ordering::SeqCst);
    let row = editable_row(&page, "chill.max_fps");
    assert!(page.write(&row, Value::Integer(110)));
    until("the failure", || {
        page.state().radeon.write_failure.is_some()
    });
    let failure = page.state().radeon.write_failure.unwrap();
    assert_eq!(failure.setting.as_deref(), Some("chill.max_fps"));
    assert_eq!(failure.text(), "The graphics driver rejected this change.");
    assert!(page.state().radeon.pending.is_none());
    // The 10 s interval would not read again by itself: the failure asks for it.
    until("a read back", || {
        counters.reads.load(Ordering::SeqCst) > before
    });
}

#[test]
fn a_host_without_radeon_hides_the_panel_and_stops_asking() {
    let (fake, counters) = fake(true);
    *fake.radeon.lock().unwrap() = None;
    let page = open(fake, 20, 20);
    until("hidden", || page.state().radeon.hidden);
    // Waits on the session reads rather than a fixed sleep: a slow CI runner may poll only once in 120 ms. Several
    // intervals pass meanwhile, any of which would have read Radeon again.
    let sessions = counters.sessions.load(Ordering::SeqCst);
    until("the session read again", || {
        counters.sessions.load(Ordering::SeqCst) >= sessions + 3
    });
    assert_eq!(
        counters.reads.load(Ordering::SeqCst),
        1,
        "a 404 is not asked again"
    );
}

#[test]
fn a_quit_queued_before_capabilities_cannot_bypass_a_denial_on_the_classic_route() {
    for denied in [None, Some(401), Some(403)] {
        let (mut fake, counters) = fake(true);
        fake.launch = false;
        fake.caps_denied = denied;
        let (send, wait) = channel();
        let page = Page::open(
            move || wait.recv().map_err(|e| e.to_string()),
            Arc::new(|| {}),
        );
        assert!(page.exit(HostExit::QuitApp));
        send.send(fake).unwrap();
        until("fresh denial", || !page.busy());
        assert!(matches!(
            page.state().exit,
            ExitState::Failed(HostExit::QuitApp, _)
        ));
        assert_eq!(counters.quits.load(Ordering::SeqCst), 0);
        assert!(counters.actions.lock().unwrap().is_empty());
    }
}

fn exit_during_poll(exit: HostExit, reply: Result<Session, Error>, allowed: bool) {
    let (mut fake, counters) = fake(true);
    let (send, wait) = channel();
    fake.session_reply = Some(wait);
    let page = open(fake, 60_000, 60_000);
    until("session read starts", || {
        counters.sessions.load(Ordering::SeqCst) != 0
    });
    assert!(page.exit(exit));
    send.send(reply).unwrap();
    until("queued exit handled", || !page.busy());
    match page.state().exit {
        ExitState::Done(which) if allowed => assert_eq!(which, exit),
        ExitState::Failed(which, _) if !allowed => assert_eq!(which, exit),
        state => panic!("unexpected result for {exit:?}: {state:?}"),
    }
    assert_eq!(counters.quits.load(Ordering::SeqCst), usize::from(allowed));
    assert!(counters.actions.lock().unwrap().is_empty());
}

#[test]
fn a_session_refusal_received_while_an_exit_waits_prevents_dispatch() {
    for exit in [HostExit::QuitApp, HostExit::CloseGame, HostExit::End] {
        let action = if exit == HostExit::End {
            ActionId::End
        } else {
            ActionId::CloseGame
        };
        let reply = session(
            SessionState::Streaming,
            &[(action, false, Some(ErrorCode::PermissionRequired))],
        );
        exit_during_poll(exit, Ok(reply), false);
    }
}

#[test]
fn a_denied_poll_stops_queued_quit_but_a_transient_poll_error_does_not() {
    let status = |code| Error::Status {
        code,
        message: String::new(),
    };
    for error in [
        status(401),
        status(403),
        api_error(403, ErrorCode::NotPaired, None),
    ] {
        exit_during_poll(HostExit::QuitApp, Err(error), false);
    }
    exit_during_poll(HostExit::QuitApp, Err(status(503)), true);
}

#[test]
fn end_and_close_use_the_native_actions_and_quit_uses_cancel() {
    let (fake, counters) = fake(true);
    let page = open(fake, 1000, 1000);
    assert!(page.exit(HostExit::End));
    until("done", || {
        matches!(page.state().exit, ExitState::Done(HostExit::End))
    });
    assert!(page.exit(HostExit::CloseGame));
    until("done", || {
        matches!(page.state().exit, ExitState::Done(HostExit::CloseGame))
    });
    assert_eq!(
        *counters.actions.lock().unwrap(),
        [ActionId::End, ActionId::CloseGame]
    );
    assert_eq!(counters.quits.load(Ordering::SeqCst), 0);
    assert!(page.exit(HostExit::QuitApp));
    until("done", || {
        matches!(page.state().exit, ExitState::Done(HostExit::QuitApp))
    });
    assert_eq!(counters.quits.load(Ordering::SeqCst), 1);
}

/// The stream menu runs a confirmed exit as the page opens: a page whose worker cannot start
/// fails it with the reason instead of showing it running for ever (and keeping the page open).
#[test]
fn an_exit_on_a_page_that_could_not_start_fails_with_the_reason() {
    let page = Page::open_with(
        || Err::<Fake, _>("no client for this PC".to_owned()),
        Arc::new(|| {}),
        Duration::from_secs(1),
        Duration::from_secs(1),
    );
    page.exit(HostExit::CloseGame);
    until("the exit failed", || {
        matches!(page.state().exit, ExitState::Failed(HostExit::CloseGame, _))
    });
    let ExitState::Failed(_, failure) = page.state().exit else {
        unreachable!()
    };
    assert_eq!(exit_failure_text(&failure), "no client for this PC");
    assert!(!page.busy(), "the page can close again");
    assert!(
        !page.exit(HostExit::CloseGame),
        "a second try fails at once, the worker is gone"
    );
    assert!(matches!(
        page.state().exit,
        ExitState::Failed(HostExit::CloseGame, _)
    ));
}

#[test]
fn a_failed_exit_keeps_the_stream_and_says_why() {
    let (mut fake, _counters) = fake(true);
    fake.write_error = Some(ErrorCode::HostControlRequired);
    let page = open(fake, 1000, 1000);
    assert!(page.exit(HostExit::CloseGame));
    until("failed", || {
        matches!(page.state().exit, ExitState::Failed(..))
    });
    let ExitState::Failed(exit, failure) = page.state().exit else {
        unreachable!()
    };
    assert_eq!(exit, HostExit::CloseGame);
    assert_eq!(
        exit_failure_text(&failure),
        "Turn on Host control for this device in the PC’s web UI to close games."
    );

    let (mut fake, _counters) = self::fake(true);
    fake.quit = Err(599);
    let page = open(fake, 1000, 1000);
    assert!(page.exit(HostExit::QuitApp));
    until("failed", || {
        matches!(page.state().exit, ExitState::Failed(..))
    });
    let ExitState::Failed(_, failure) = page.state().exit else {
        unreachable!()
    };
    assert_eq!(
        exit_failure_text(&failure),
        "The running game belongs to another device."
    );
}

#[test]
fn the_page_is_busy_until_an_exit_has_been_answered() {
    let (fake, _counters) = fake(true);
    let page = open(fake, 1000, 1000);
    assert!(!page.busy());
    // The state an exit leaves behind until the host answers.
    Arc::make_mut(&mut lock(&page.shared)).exit = ExitState::Running(HostExit::End);
    assert!(
        page.busy(),
        "closing the page now would hide the host's answer"
    );
    assert!(
        !page.exit(HostExit::CloseGame),
        "a second exit is refused too"
    );
    Arc::make_mut(&mut lock(&page.shared)).exit = ExitState::Failed(
        HostExit::End,
        Failure::of(&Error::NotFound("x".into()), None),
    );
    assert!(!page.busy(), "a failed exit leaves the page free to close");
}

#[test]
fn a_write_that_gets_404_hides_the_panel_and_stops_the_reads() {
    let (mut fake, counters) = fake(true);
    fake.write_missing = true;
    let page = open(fake, 1000, 40);
    until("the panel", || page.state().radeon.panel.is_some());
    let row = editable_row(&page, "chill.max_fps");
    assert!(page.write(&row, Value::Integer(110)));
    until("hidden", || page.state().radeon.hidden);
    std::thread::sleep(Duration::from_millis(30));
    let reads = counters.reads.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        counters.reads.load(Ordering::SeqCst),
        reads,
        "no more reads once a write got 404"
    );
    assert!(
        page.state().radeon.hidden,
        "and the panel does not come back"
    );
}

#[test]
fn identity_mismatch_stops_queued_actions_before_the_first_read() {
    reject_before_actions(Some("different"), Some("x"));
}

#[test]
fn missing_capabilities_requires_a_verified_https_identity_before_quit() {
    reject_before_actions(None, Some("different"));
    reject_before_actions(None, None);
}

fn reject_before_actions(native: Option<&'static str>, https: Option<&'static str>) {
    let (mut fake, counters) = fake(true);
    fake.reported_id = native;
    fake.https_id = https;
    let (ready, wait) = channel();
    let page = Page::open(
        move || {
            wait.recv().unwrap();
            Ok(fake)
        },
        Arc::new(|| {}),
    );
    assert!(page.exit(HostExit::QuitApp));
    ready.send(()).unwrap();
    until("identity refusal", || page.state().setup_error.is_some());
    assert!(matches!(
        page.state().exit,
        ExitState::Failed(HostExit::QuitApp, _)
    ));
    assert!(!page.exit(HostExit::End));
    assert_eq!(counters.quits.load(Ordering::SeqCst), 0);
    assert_eq!(counters.sessions.load(Ordering::SeqCst), 0);
    assert_eq!(counters.reads.load(Ordering::SeqCst), 0);
    assert!(counters.actions.lock().unwrap().is_empty());
}

/// The connection broke while the page opened: Quit game says so as it did before the page asked
/// which PC answers, not in the system's words.
#[test]
fn a_page_that_reaches_nobody_says_it_in_the_players_words() {
    let timed_out = Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut));
    assert_eq!(setup_failure_text(&timed_out), "Cannot reach the PC.");
    assert_eq!(
        setup_failure_text(&Error::CertificateMismatch),
        crate::hosts::ANOTHER_PC_ANSWERS
    );
    assert_eq!(
        setup_failure_text(&Error::NotPaired),
        "This PC is not paired."
    );
    let other = crate::config::verify_server_id("x", "y").unwrap_err();
    assert_eq!(
        setup_failure_text(&other),
        "A different PC answered at this address."
    );
}

#[test]
fn classic_host_can_still_quit_without_native_capabilities() {
    let (mut fake, counters) = fake(false);
    fake.reported_id = None;
    let page = open(fake, 2000, 1000);
    assert!(page.exit(HostExit::QuitApp));
    until("classic quit", || {
        matches!(page.state().exit, ExitState::Done(HostExit::QuitApp))
    });
    assert_eq!(counters.quits.load(Ordering::SeqCst), 1);
}

#[test]
fn a_host_that_cannot_be_reached_is_said_not_hidden() {
    let page = Page::open_with(
        || -> Result<Fake, String> { Err("No client for this PC.".into()) },
        Arc::new(|| {}),
        SESSION_INTERVAL,
        RADEON_INTERVAL,
    );
    until("the error", || page.state().setup_error.is_some());
    assert_eq!(
        page.state().setup_error.as_deref(),
        Some("No client for this PC.")
    );
}

#[test]
fn an_open_quit_confirmation_closes_when_the_latest_read_denies_it() {
    let (fake, counters) = fake(true);
    let mut page = open(fake, 60_000, 60_000);
    until("the page", || page.state().session.is_some());
    page.confirming = Some(HostExit::CloseGame);
    Arc::make_mut(&mut lock(&page.shared)).session = Some(session(
        SessionState::Streaming,
        &[(
            ActionId::CloseGame,
            false,
            Some(ErrorCode::PermissionRequired),
        )],
    ));
    let ctx = egui::Context::default();
    let mut frame = ctx.run_ui(Default::default(), |ui| {
        crate::session_ui::show(ui, &mut page, &[], Hints::default(), &foreground(), Leaving::Game);
    });
    frame.textures_delta.clear();
    assert!(counters.actions.lock().unwrap().is_empty());
    assert_eq!(page.confirming, None);
    assert_eq!(page.state().exit, ExitState::Idle);
    assert_eq!(counters.quits.load(Ordering::SeqCst), 0);
}

/// Escape on the page goes back to the stream controls (`menu_step` in app/session.rs), so its key sits on that row,
/// not on Resume.
#[test]
fn the_escape_key_is_shown_on_the_way_back_to_the_controls() {
    let (fake, _) = fake(true);
    let mut page = open(fake, 60_000, 60_000);
    until("the page", || page.state().session.is_some());
    let lines: Vec<(&'static str, String)> = connection_lines(
        "GAMING-PC",
        "HEVC",
        (2560, 1440, 120),
        40_000,
        "Home Wi-Fi",
        None,
    );
    let hints = Hints {
        launch: true,
        host_control: true,
        targeted_end: true,
    };
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    ctx.enable_accesskit();
    let mut names = Vec::new();
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 4000.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::Window::new("Session and graphics").show(ui.ctx(), |ui| {
                crate::session_ui::show(ui, &mut page, &lines, hints, &foreground(), Leaving::Game);
            });
        });
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .expect("AccessKit is on");
        names.extend(
            tree.nodes
                .iter()
                .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned)),
        );
    }
    let esc = crate::shortcuts::Key::Escape.cap();
    assert!(
        names
            .iter()
            .any(|n| *n == format!("{}, {esc}", tr("Back to Control Center"))),
        "{names:#?}"
    );
    assert!(
        names.iter().any(|n| n == tr("Resume")),
        "Resume without a key: {names:#?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with(tr("Resume")) && n.contains(esc.as_ref())),
        "{names:#?}"
    );
}

/// Benchmark, not a check: `cargo test --release -p nightjar-desktop bench_menu_frame -- --ignored --nocapture`.
/// One headless egui frame of the open "Session and graphics" window, laid out and tessellated.
#[test]
#[ignore = "benchmark"]
fn bench_menu_frame() {
    let (fake, _) = fake(true);
    let mut page = open(fake, 60_000, 60_000);
    until("the page", || {
        page.state().radeon.panel.is_some() && page.state().session.is_some()
    });
    let lines: Vec<(&'static str, String)> = connection_lines(
        "GAMING-PC",
        "HEVC",
        (2560, 1440, 120),
        40_000,
        "Home Wi-Fi",
        Some("4.0 ms RTT (±1.0), 0.0% frames lost"),
    );
    let hints = Hints {
        launch: true,
        host_control: true,
        targeted_end: true,
    };
    for lang in [crate::strings::Lang::En, crate::strings::Lang::De] {
        crate::strings::set(lang);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut micros = Vec::new();
        for frame in 0..1200 {
            time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                time: Some(time),
                focused: true,
                ..Default::default()
            };
            let start = Instant::now();
            let mut output = ctx.run_ui(input, |ui| {
                egui::Window::new("Session and graphics")
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .collapsible(false)
                    .resizable(false)
                    .vscroll(true)
                    .default_width(440.0)
                    .show(ui.ctx(), |ui| {
                        crate::session_ui::show(ui, &mut page, &lines, hints, &foreground(), Leaving::Game);
                    });
            });
            let meshes = ctx.tessellate(std::mem::take(&mut output.shapes), 1.0);
            output.textures_delta.clear();
            std::hint::black_box(&meshes);
            if frame >= 200 {
                micros.push(start.elapsed().as_secs_f64() * 1e6);
            }
        }
        micros.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |q: f64| micros[((micros.len() - 1) as f64 * q) as usize];
        println!(
            "BENCH {lang:?}: {} frames, p50 {:.0} us, p90 {:.0} us, p99 {:.0} us, max {:.0} us, mean {:.0} us",
            micros.len(),
            at(0.5),
            at(0.9),
            at(0.99),
            micros[micros.len() - 1],
            micros.iter().sum::<f64>() / micros.len() as f64
        );
    }
}

#[test]
fn slow_reads_do_not_starve_buttons_between_or_across_cycles() {
    struct SlowApi {
        reads: Arc<AtomicUsize>,
        actions: Arc<Mutex<Vec<ActionId>>>,
        read_active: Arc<AtomicUsize>,
        reads_at_action: Arc<AtomicUsize>,
    }
    impl Api for SlowApi {
        fn server_id(&self) -> &str {
            "x"
        }
        fn server_info_id(&self) -> Result<String, Error> {
            panic!("native capabilities already identify this PC")
        }
        fn capabilities(&self) -> Result<Capabilities, Error> {
            Ok(serde_json::from_str(
                r#"{ "api_version": 1, "host": { "name": "PC", "version": "3", "unique_id": "x" }, "features": ["session.targeted_end"],
                     "permissions": { "list": true, "view": true, "launch": true, "host_control": true } }"#,
            ).unwrap())
        }
        fn session(&self) -> Result<Session, Error> {
            self.read_active.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(120));
            Ok(session(
                SessionState::Streaming,
                &[(ActionId::End, true, None)],
            ))
        }
        fn session_action(&self, action: ActionId) -> Result<Session, Error> {
            let started =
                self.read_active.load(Ordering::SeqCst) + self.reads.load(Ordering::SeqCst);
            self.reads_at_action.store(started, Ordering::SeqCst);
            self.actions.lock().unwrap().push(action);
            Ok(session(SessionState::Stopping, &[]))
        }
        fn quit_app(&self) -> Result<bool, Error> {
            Ok(true)
        }
        fn radeon(&self) -> Result<Radeon, Error> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(120));
            Ok(radeon_json(true))
        }
        fn write_radeon(&self, _: &SettingsWrite) -> Result<Radeon, Error> {
            Ok(radeon_json(true))
        }
    }

    let reads = Arc::new(AtomicUsize::new(0));
    let actions = Arc::new(Mutex::new(Vec::new()));
    let read_active = Arc::new(AtomicUsize::new(0));
    let reads_at_action = Arc::new(AtomicUsize::new(0));
    let api = SlowApi {
        reads: reads.clone(),
        actions: actions.clone(),
        read_active: read_active.clone(),
        reads_at_action: reads_at_action.clone(),
    };
    let page = Page::open_with(
        move || Ok(api),
        Arc::new(|| {}),
        Duration::from_millis(5),
        Duration::from_millis(5),
    );
    until("first session read started", || {
        read_active.load(Ordering::SeqCst) >= 1
    });
    let started_before = read_active.load(Ordering::SeqCst) + reads.load(Ordering::SeqCst);
    assert!(page.exit(HostExit::End));
    until("action handled promptly between slow reads", || {
        !actions.lock().unwrap().is_empty()
    });
    // At most one read may start before it: one that was starting as it was sent.
    let between = reads_at_action.load(Ordering::SeqCst) - started_before;
    assert!(between <= 1, "action waited for {between} reads");
}

/// Pictures of the Session and graphics page and its question:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib session_overlay_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn session_overlay_screenshots() {
    use crate::theme::{self, Look};
    use crate::ui::{control_center as center, demo};
    use nightjar_policy::control_center::{Dock, Surface};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let (size, scale) = (egui::vec2(1280.0, 1000.0), 1.5);
    for (name, look, asked) in [
        ("night", Look::Night, None),
        ("contrast", Look::HighContrast, None),
        ("question", Look::Night, Some(HostExit::CloseGame)),
    ] {
        let mut page = open(fake(true).0, 60_000, 60_000);
        until("the page", || {
            let state = page.state();
            state.session.is_some() && state.radeon.panel.is_some()
        });
        page.confirming = asked;
        theme::own_look(look);
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        let still = demo::video_still(&ctx);
        let mut state = center::State::default();
        let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
        let facts = [
            ("Video", "2560×1440 · 120 FPS · HEVC".to_owned()),
            ("Audio", "Stereo".to_owned()),
        ];
        for _ in 0..5 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(scale);
            let output = ctx.run_ui(input, |ui| {
                demo::paint_still(ui.ctx(), ui.painter(), &still);
                let frame = center::Frame {
                    title: "Session and graphics",
                    line: "Racing Game · Living Room PC",
                    telemetry_dot: None,
                    surface: Surface::Baked,
                    input: crate::input_source::InputSource::Keyboard,
                    sub_page: true,
                    side: None,
                    sides: None,
                };
                let ctx = ui.ctx().clone();
                center::show(
                    &ctx,
                    &mut state,
                    &Dock::default(),
                    &frame,
                    |ui, _| {
                        crate::session_ui::show(
                            ui,
                            &mut page,
                            &facts,
                            Hints::default(),
                            &Ok(None),
                            Leaving::Game,
                        );
                    },
                    |_| {},
                );
            });
            textures.append(output.textures_delta);
            shapes = output.shapes;
        }
        let primitives = ctx.tessellate(shapes, scale);
        let pixels = size * scale;
        let mut canvas = crate::shot::Canvas::new(pixels.x as usize, pixels.y as usize);
        canvas.update_textures(&textures);
        canvas.paint(&primitives, scale);
        textures.clear();
        canvas.save(&dir.join(format!("session-{name}.png")));
        theme::own_palette();
    }
}
