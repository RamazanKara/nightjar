//! Unit tests for the desktop workstation coordinator (`workstation`).

use std::sync::Arc;

use super::*;
use nightjar_core::http::native_api::workstation::{
    CallerStatus, PeripheralClass as WirePeripheral, Status, WORK_ALPN, WorkPhase,
    WorkRole as WireRole, WorkstationCapabilities,
};
use nightjar_core::http::{ClientIdentity, HostCapabilities, NativeCapabilities, ServerInfo};
use nightjar_core::work_picture::NoPicture;
use nightjar_desktop_ui::ui::work::{PresentationMode, WorkHostState, WorkIntent};

use crate::config::HostRecord;
use crate::hosts::Reach;

fn work_status(phase: WorkPhase, ready: bool) -> Status {
    Status {
        revision: 3,
        generation: 7,
        phase,
        ready,
        controller: None,
        viewers: Vec::new(),
        caller: CallerStatus {
            role: WireRole::Control,
            wan: false,
            control: true,
            terminal: false,
            clipboard_read: true,
            clipboard_write: true,
            files_read: false,
            files_write: false,
            notifications: true,
            approval_required: false,
            peripherals: Vec::new(),
        },
        displays: 1,
        apps: 0,
        peripherals_attached: 0,
        telemetry: None,
        capabilities: WorkstationCapabilities::default(),
        disconnected: None,
        ending: false,
    }
}

/// Static RSA-2048 host identity fixture (avoids per-test key generation).
fn test_host_identity() -> Arc<ClientIdentity> {
    static IDENTITY: std::sync::OnceLock<Arc<ClientIdentity>> = std::sync::OnceLock::new();
    Arc::clone(IDENTITY.get_or_init(|| {
        Arc::new(
            ClientIdentity::from_pem(
                "fedcba9876543210",
                include_str!("../../../client/tests/fixtures/tls/host.pem"),
                include_str!("../../../client/tests/fixtures/tls/host.key"),
            )
            .expect("static host TLS fixture"),
        )
    }))
}

fn populate_online_host(
    host: &mut crate::hosts::Host,
    uid: &str,
    name: &str,
    with_work_control: bool,
) {
    let features = if with_work_control {
        r#"["workstation.control.v1"]"#
    } else {
        r#"[]"#
    };
    let native_caps: NativeCapabilities = serde_json::from_str(&format!(
        r#"{{"api_version":1,"host":{{"name":"{name}","version":"8","unique_id":"{uid}"}},"features":{features},"permissions":{{"list":true,"view":true,"launch":true,"host_control":true}}}}"#
    ))
    .unwrap();
    let mut info = ServerInfo::parse(
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"),
        47989,
    )
    .unwrap();
    info.paired = true;
    info.unique_id = uid.into();
    info.hostname = name.into();
    info.capabilities = HostCapabilities::from_server_info_xml(include_str!(
        "../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"
    ))
    .unwrap()
    .with_native(&native_caps);
    host.reach = Reach::Online;
    host.info = Some(info);
    host.native.work_offered = with_work_control;
    host.native.capabilities = Some(native_caps);
}

impl Hosts {
    /// What the interface shows of this PC's workstation; None until the PC offers one.
    fn work(&self, id: u64) -> Option<&WorkHostState> {
        self.get(id)?.native.work.as_ref()
    }

    fn work_mut(&mut self, id: u64) -> Option<&mut WorkHostState> {
        self.get_mut(id)?.native.work.as_mut()
    }
}

fn host_record(uid: &str, name: &str, identity: &ClientIdentity) -> HostRecord {
    HostRecord {
        unique_id: uid.into(),
        name: name.into(),
        address: "127.0.0.1".into(),
        http_port: 47989,
        https_port: 47984,
        server_certificate: Some(identity.certificate_pem().to_owned()),
        ..Default::default()
    }
}

fn setup_host(with_work_control: bool) -> (Hosts, u64, Arc<ClientIdentity>) {
    let identity = test_host_identity();
    let record = host_record("work-pc-1", "WorkPC", &identity);
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    hosts.set_identity(Arc::clone(&identity));
    let id = hosts.list[0].id;
    populate_online_host(&mut hosts.list[0], "work-pc-1", "WorkPC", with_work_control);
    (hosts, id, identity)
}

fn setup_host_pair(specs: [(&str, &str); 2]) -> (Hosts, u64, u64, Arc<ClientIdentity>) {
    let identity = test_host_identity();
    let records = specs
        .iter()
        .map(|(uid, name)| host_record(uid, name, &identity))
        .collect();
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    hosts.set_identity(Arc::clone(&identity));
    let id_a = hosts.list[0].id;
    let id_b = hosts.list[1].id;
    for (idx, (uid, name)) in specs.into_iter().enumerate() {
        populate_online_host(&mut hosts.list[idx], uid, name, true);
    }
    (hosts, id_a, id_b, identity)
}

fn bind_loopback(
    identity: &ClientIdentity,
) -> nightjar_core::work_connection::loopback::LoopbackWorkServer {
    nightjar_core::work_connection::loopback::LoopbackWorkServer::bind(
        identity,
        identity.certificate_der().to_vec(),
        vec![nightjar_core::work_connection::ALPN.to_vec()],
    )
    .unwrap()
}

fn control_ticket(token: &str, generation: u64, scope: &str, work_port: u16) -> AttachmentTicket {
    AttachmentTicket {
        resume_binding: None,
        attachment_token: token.into(),
        generation,
        role: WireRole::Control,
        scope: scope.into(),
        work_alpn: WORK_ALPN.into(),
        work_port,
    }
}

fn push_status(
    coord: &mut WorkCoordinator,
    launcher: &mut Launcher,
    hosts: &mut Hosts,
    id: u64,
    phase: WorkPhase,
    ready: bool,
) {
    coord.handle_event(
        id,
        WorkstationEvent::Status(Ok(work_status(phase, ready))),
        launcher,
        hosts,
    );
}

fn deliver_ticket(
    coord: &mut WorkCoordinator,
    launcher: &mut Launcher,
    hosts: &mut Hosts,
    id: u64,
    request_id: u64,
    action: SessionAction,
    ticket: AttachmentTicket,
) {
    coord.register_pending_session_request_for_test(id, request_id, action.clone());
    coord.handle_event(
        id,
        WorkstationEvent::Session {
            request_id,
            action,
            result: Ok(SessionReply::Ticket { request_id, ticket }),
        },
        launcher,
        hosts,
    );
}

/// This device's screen in these tests.
const SCREEN: ClientDisplay = ClientDisplay {
    width: 1920,
    height: 1080,
    refresh_millihz: 60_000,
    hdr: false,
};

/// Work on one online PC that lets this device control it, as a test drives it.
struct Pc {
    launcher: Launcher,
    coord: WorkCoordinator,
    hosts: Hosts,
    id: u64,
    identity: Arc<ClientIdentity>,
}

impl Pc {
    fn new() -> Self {
        let (hosts, id, identity) = setup_host(true);
        Self {
            launcher: test_launcher(),
            coord: WorkCoordinator::new(),
            hosts,
            id,
            identity,
        }
    }

    /// The PC reports `phase`.
    fn status(&mut self, phase: WorkPhase, ready: bool) {
        self.event(WorkstationEvent::Status(Ok(work_status(phase, ready))));
    }

    /// The PC answers this device's session request with `ticket`.
    fn ticket(&mut self, request_id: u64, action: SessionAction, ticket: AttachmentTicket) {
        deliver_ticket(
            &mut self.coord,
            &mut self.launcher,
            &mut self.hosts,
            self.id,
            request_id,
            action,
            ticket,
        );
    }

    fn event(&mut self, event: WorkstationEvent) {
        self.coord
            .handle_event(self.id, event, &mut self.launcher, &mut self.hosts);
    }

    fn intent(&mut self, intent: WorkIntent) {
        self.coord
            .dispatch_intent(self.id, intent, &mut self.launcher, &mut self.hosts, SCREEN);
    }

    fn drain(&mut self) -> bool {
        self.coord
            .drain_intents(&mut self.launcher, &mut self.hosts, SCREEN)
    }

    fn work(&self) -> Option<&WorkHostState> {
        self.hosts.work(self.id)
    }
}

fn test_launcher() -> Launcher {
    Launcher::new(
        crate::config::Settings::default(),
        crate::config::Profiles::default(),
        crate::shortcuts::Shortcuts::default(),
        crate::stream::Display {
            width: 1920,
            height: 1080,
            refresh_hz: 60.0,
            refresh_reported: true,
        },
    )
}

/// Passive loopback TLS 1.3 work server that signals once `accept_transport`
/// completes so tests never close or replace the client socket before macOS
/// finishes `ServerTransport::new` (`setsockopt(TCP_NODELAY)` returns `EINVAL`
/// on a peer-closed socket on Darwin).
struct PassiveLoopbackServer {
    port: u16,
    ready_rx: std::sync::mpsc::Receiver<()>,
    done_tx: std::sync::mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PassiveLoopbackServer {
    fn spawn(identity: &ClientIdentity, token: &'static str, generation: u64) -> Self {
        let srv = bind_loopback(identity);
        let port = srv.port();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut tr = srv
                .accept_transport(token, generation, std::time::Duration::from_secs(5))
                .expect("loopback TLS 1.3 accept");
            let _ = ready_tx.send(());
            let _ = done_rx.recv();
            tr.close();
        });
        Self {
            port,
            ready_rx,
            done_tx,
            thread: Some(thread),
        }
    }

    fn port(&self) -> u16 {
        self.port
    }

    fn wait_accepted(&mut self) {
        match self
            .ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
        {
            Ok(()) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    thread.join().unwrap();
                }
                panic!("loopback server exited before finishing accept_transport");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("timed out waiting for loopback server accept_transport");
            }
        }
    }

    fn close(mut self) {
        let _ = self.done_tx.send(());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

#[test]
fn offers_workstation_control_and_status_gate_preserve_truthful_placeholder() {
    let (mut hosts_no_cap, id_no_cap, _) = setup_host(false);
    assert!(!hosts_no_cap.offers_workstation_control(id_no_cap));
    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();

    // Even if a status event arrives, without Feature::WorkstationControl host.native.work stays None.
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts_no_cap,
        id_no_cap,
        WorkPhase::Ended,
        true,
    );
    assert!(hosts_no_cap.work(id_no_cap).is_none());

    // With Feature::WorkstationControl + successful status, host.native.work is populated.
    let (mut hosts, id, _) = setup_host(true);
    assert!(hosts.offers_workstation_control(id));
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        WorkPhase::Active,
        true,
    );
    let work = hosts.work(id).expect("projected");
    assert_eq!(work.generation, 7);
    assert_eq!(work.phase, WorkSessionPhase::Active);
}

#[test]
fn idle_overview_start_dispatches_once_and_shows_host_refusal() {
    use crate::app::drain_work_intents;
    use crate::ui::{Screen, View, work::overview::ACTION_START_ID};

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Ended, true);
    status.generation = 0;
    status.displays = 0;
    status.caller.approval_required = true;
    pc.event(WorkstationEvent::Status(Ok(status)));

    // Restore Work without a runtime, then click the actual Overview button.
    let mut view = pc.hosts.ui_view();
    view.list[0].record.last_home_work = true;
    pc.launcher.go(Screen::Apps(pc.id));
    let display = pc.launcher.display;
    let ctx = egui::Context::default();
    crate::theme::own_palette();
    crate::theme::apply(&ctx);
    let mut frame = |events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 1600.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            pc.launcher.ui(
                ui,
                View {
                    hosts: &view,
                    pads: &Default::default(),
                    connecting: None,
                    waking: None,
                },
            );
        });
        output.textures_delta.clear();
        drain_work_intents(&mut pc.coord, &mut pc.launcher, &mut pc.hosts, || display)
    };
    assert!(!frame(vec![]));
    assert!(!frame(vec![]));
    let pos = ctx
        .read_response(egui::Id::unique(ACTION_START_ID))
        .unwrap()
        .rect
        .center();
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    assert!(!frame(vec![egui::Event::PointerMoved(pos), click(true)]));
    assert!(
        frame(vec![click(false)]),
        "Start must dispatch without a live session"
    );
    assert!(!frame(vec![]));

    let requests = &pc.coord.hosts[&pc.id].pending_session_requests;
    assert_eq!(requests.len(), 1);
    let (&request_id, pending) = requests.iter().next().unwrap();
    assert_eq!(pending.action, SessionAction::Start {});
    assert_eq!(
        (pending.expected_generation, pending.expected_revision),
        (0, 3)
    );
    assert!(!pc.coord.has_active_session());

    let message = "Approve this device on the PC first.";
    pc.event(WorkstationEvent::Session {
        request_id,
        action: SessionAction::Start {},
        result: Ok(SessionReply::Refused {
            request_id,
            reason: RefusalReason::ApprovalRequired,
            message: message.into(),
            code: None,
        }),
    });
    let work = pc.hosts.work(pc.id).unwrap();
    assert_eq!(work.status_notice.as_deref(), Some(message));
    assert!(!pc.coord.has_active_session());
}

#[test]
fn coordinator_handles_refusal_error_ticket_and_disconnect_truthfully() {
    let mut pc = Pc::new();

    pc.status(WorkPhase::Ended, true);

    // Structured refusal surfaces truthfully without opening a runtime.
    pc.coord
        .register_pending_session_request_for_test(pc.id, 1, SessionAction::Start {});
    pc.event(WorkstationEvent::Session {
        request_id: 1,
        action: SessionAction::Start {},
        result: Ok(SessionReply::Refused {
            request_id: 1,
            reason: RefusalReason::ApprovalRequired,
            message: "Approve this device on the PC first.".into(),
            code: None,
        }),
    });
    assert!(!pc.coord.has_active_session());
    assert_eq!(
        pc.work().unwrap().status_notice.as_deref(),
        Some("Approve this device on the PC first.")
    );

    // HTTP error surfaces truthfully without fallback.
    pc.coord
        .register_pending_session_request_for_test(pc.id, 10, SessionAction::Start {});
    pc.event(WorkstationEvent::Session {
        request_id: 10,
        action: SessionAction::Start {},
        result: Err("Host returned HTTP 503".into()),
    });
    assert!(!pc.coord.has_active_session());
    assert_eq!(
        pc.work().unwrap().status_notice.as_deref(),
        Some("Host returned HTTP 503")
    );

    // Unreachable Work TLS port surfaces a truthful error in WorkHostState
    // without opening a session or falling back to GameStream.
    let closed_port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let unreachable_ticket = control_ticket("unreachable_work_token", 7, "1", closed_port);
    pc.ticket(2, SessionAction::Start {}, unreachable_ticket);
    assert!(!pc.coord.has_active_session());
    let notice = pc
        .hosts
        .work(pc.id)
        .unwrap()
        .status_notice
        .as_deref()
        .expect("truthful TLS dial error notice");
    assert!(notice.starts_with(
        "Nightjar couldn’t connect securely to the second desktop.\n\nSecond desktop TLS 1.3 connection failed"
    ));
    assert!(!notice.contains("unreachable_work_token"));

    // Valid ticket against a live loopback TLS 1.3 Work server attaches Channels.
    let identity = pc.hosts.identity().unwrap().clone();
    let mut server = PassiveLoopbackServer::spawn(&identity, "live_work_token_1", 7);
    let live_port = server.port();

    let ticket = control_ticket("live_work_token_1", 7, "desktop", live_port);
    pc.ticket(3, SessionAction::Start {}, ticket.clone());
    server.wait_accepted();
    assert!(pc.coord.has_active_session());
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .is_some_and(WorkSessionRuntime::has_live_channels)
    );

    // Switching presentation mode requires host capability and updates WorkHostState without ending the session.
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.capabilities.multi_app = true;
        work.capabilities.desktop_presentation = true;
    }
    pc.intent(WorkIntent::SwitchPresentation(PresentationMode::AppWindows));
    let switch_apps_req = pc
        .coord
        .pending_presentation_switch
        .as_ref()
        .expect("SwitchPresentation(AppWindows) queues host session action")
        .request_id;
    let mut apps_ticket = ticket.clone();
    apps_ticket.scope = "apps".into();
    pc.event(WorkstationEvent::Session {
        request_id: switch_apps_req,
        action: SessionAction::SwitchPresentation {
            target: PresentationTarget::Apps,
            disconnect_viewers: false,
            reauthorize_viewers: Vec::new(),
        },
        result: Ok(SessionReply::Ticket {
            request_id: switch_apps_req,
            ticket: apps_ticket,
        }),
    });
    assert!(pc.coord.has_active_session());
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );

    // Disconnect tears down the runtime cleanly.
    pc.ticket(4, SessionAction::Disconnect {}, ticket);
    assert!(!pc.coord.has_active_session());
    server.close();
}

#[test]
fn coordinator_handoff_tears_down_runtime_without_dialing_released_ticket() {
    let mut pc = Pc::new();

    pc.status(WorkPhase::Active, true);

    let mut server = PassiveLoopbackServer::spawn(&pc.identity, "handoff_live_tok", 7);
    let live_port = server.port();

    let ticket = control_ticket("handoff_live_tok", 7, "1", live_port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    server.wait_accepted();
    assert!(pc.coord.has_active_session());

    // Host answers Handoff with the retired visit as a 'released' ticket ack;
    // coordinator must tear down locally and NEVER attempt to dial it.
    let released_ack = control_ticket("released", 7, "1", 0);
    pc.ticket(2, SessionAction::Handoff {}, released_ack);
    assert!(!pc.coord.has_active_session());
    assert!(
        pc.coord
            .hosts
            .get(&pc.id)
            .is_some_and(|h| h.ticket.is_none())
    );
    assert!(
        pc.work().unwrap().status_notice.is_none(),
        "handoff teardown must not produce a dial error notice"
    );

    server.close();
}

#[test]
fn coordinator_incoming_handoff_ticket_attaches_fresh_controller() {
    let mut pc = Pc::new();

    pc.status(WorkPhase::Active, true);

    let mut server = PassiveLoopbackServer::spawn(&pc.identity, "incoming_handoff_tok", 7);
    let live_port = server.port();

    let ticket = control_ticket("incoming_handoff_tok", 7, "apps", live_port);
    pc.ticket(1, SessionAction::Handoff {}, ticket);
    server.wait_accepted();

    assert!(pc.coord.has_active_session());
    let entry = pc.coord.hosts.get(&pc.id).unwrap();
    assert_eq!(
        entry.ticket.as_ref().map(|t| t.attachment_token.as_str()),
        Some("incoming_handoff_tok")
    );
    assert_eq!(entry.extras.ticket_scope.as_deref(), Some("apps"));
    assert_eq!(pc.work().unwrap().status_notice, None);

    server.close();
}

#[test]
fn work_windows_take_the_key_settings_of_their_pc() {
    use nightjar_desktop_config::config::WorkShortcutMode as ConfigMode;
    use nightjar_desktop_media::workstation::input::WorkShortcutMode as MediaMode;

    const KEYS: [&str; 3] = [
        "swap_macos_modifiers",
        "work_shortcut_mode",
        "right_alt_as_meta",
    ];
    let own = |swap_macos_modifiers, work_shortcut_mode| {
        let mut own = crate::config::Overrides::default();
        own.capture(
            &crate::config::Settings {
                swap_macos_modifiers,
                right_alt_as_meta: true,
                work_shortcut_mode,
                ..Default::default()
            },
            &KEYS,
        );
        Some(own)
    };
    let mut pc = Pc::new();
    assert!(!pc.launcher.settings.swap_macos_modifiers);
    assert!(!work_input_settings(&pc.launcher, &pc.hosts, pc.id).swap_macos_modifiers);
    pc.hosts.get_mut(pc.id).unwrap().record.settings = own(true, ConfigMode::Remote);
    assert!(work_input_settings(&pc.launcher, &pc.hosts, pc.id).swap_macos_modifiers);

    pc.status(WorkPhase::Active, true);
    let mut server = PassiveLoopbackServer::spawn(&pc.identity, "own_keys_tok", 7);
    let ticket = control_ticket("own_keys_tok", 7, "apps", server.port());
    pc.ticket(1, SessionAction::Start {}, ticket);
    server.wait_accepted();
    assert!(pc.coord.has_active_session());
    assert_eq!(pc.coord.shortcut_mode, MediaMode::Remote);

    let input = pc.coord.runtime.as_mut().unwrap().media_input_mut();
    let _ = input.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false);
    assert!(input.held_remote_keys().contains(&0xe7));
    let _ = input.translate_key_stateful(SDL_SCANCODE_RALT, SDL_KMOD_NONE, false, false);

    // The PC's own value counts over the main one, on every turn and not only at the start.
    pc.launcher.settings.swap_macos_modifiers = true;
    pc.hosts.get_mut(pc.id).unwrap().record.settings = own(false, ConfigMode::Local);
    let _ = pc.drain();
    let _ = pc.coord.poll_runtime_with_launcher(&mut pc.launcher);
    assert_eq!(pc.coord.shortcut_mode, MediaMode::Local);
    assert!(!work_input_settings(&pc.launcher, &pc.hosts, pc.id).swap_macos_modifiers);

    server.close();
}

#[test]
fn coordinator_persistent_sinks_decode_drain_audio_sync_clipboard_and_wipe_on_release_and_disconnect()
 {
    use std::sync::Mutex;

    #[derive(Default)]
    struct SpyAudioState {
        active: bool,
        blocks: u64,
        flushes: u64,
    }
    struct SpyAudio(Arc<Mutex<SpyAudioState>>);
    impl WorkAudioSink for SpyAudio {
        fn set_active(&mut self, active: bool) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.active = active;
            if !active {
                g.flushes += 1;
            }
            Ok(())
        }
        fn write_playback_pcm(&mut self, _samples: &[i16]) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.blocks += 1;
            Ok(())
        }
        fn flush_and_stop(&mut self) {
            let mut g = self.0.lock().unwrap();
            g.active = false;
            g.flushes += 1;
        }
    }

    #[derive(Default)]
    struct SpyClipState {
        os_text: Option<String>,
        sets: u64,
        owned: bool,
    }
    struct SpyClip(Arc<Mutex<SpyClipState>>);
    impl WorkClipboardBackend for SpyClip {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().os_text.clone())
        }
        fn set_text(&mut self, text: &str) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.os_text = Some(text.to_owned());
            g.sets += 1;
            g.owned = true;
            Ok(())
        }
        fn note_external_clipboard_update(&mut self) {
            self.0.lock().unwrap().owned = false;
        }
        fn owns_current_os_clipboard(&self) -> bool {
            self.0.lock().unwrap().owned
        }
        fn clear_session_state(&mut self) {
            self.0.lock().unwrap().owned = false;
        }
    }

    let audio_state = Arc::new(Mutex::new(SpyAudioState::default()));
    let clip_state = Arc::new(Mutex::new(SpyClipState::default()));
    let (mut hosts, id, identity) = setup_host(true);
    let mut coord = WorkCoordinator::with_test_io(
        Box::new(SpyAudio(Arc::clone(&audio_state))),
        Box::new(SpyClip(Arc::clone(&clip_state))),
    );
    let mut launcher = test_launcher();

    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        WorkPhase::Active,
        true,
    );

    let server = bind_loopback(&identity);
    let live_port = server.port();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport("persistent_sink_tok", 7, std::time::Duration::from_secs(5))
            .expect("loopback TLS 1.3 accept");
        let _ = done_rx.recv();
        transport.close();
    });

    let ticket = control_ticket("persistent_sink_tok", 7, "1", live_port);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        1,
        SessionAction::Start {},
        ticket,
    );
    assert!(coord.has_active_session());

    // Decode a real H.264 frame into the coordinator's persistent SdlWorkVideoSink,
    // stage a playback PCM block and a remote clipboard item, then pump poll_runtime().
    let surf = nightjar_policy::workstation::windows::SurfaceKey::new(
        nightjar_policy::workstation::windows::WindowId::new(10),
        nightjar_policy::workstation::windows::Incarnation::new(1),
    );
    let track = nightjar_core::work_video::Track {
        window: 10,
        incarnation: 1,
        base: 1,
        x: 0,
        y: 0,
        width: 256,
        height: 256,
        scale_pct: 100,
        video_width: 256,
        video_height: 256,
        format: 0x0001,
        colorspace: 1,
        hdr: false,
        packing: 0,
        full_range: false,
    };
    let h264 = include_bytes!("../../../desktop-media/tests/fixtures/h264-444-8.bin");
    assert!(
        coord
            .video_sink
            .inner_mut()
            .decode_bitstream(surf, track, 1, true, h264)
    );
    assert_eq!(coord.video_sink.decoded_surface_count(), 1);

    // SDL_EVENT_CLIPBOARD_UPDATE before a remote item marks local clipboard dirty without
    // consuming the launcher event, and a subsequent newer remote item publishes cleanly.
    {
        let rt = coord.runtime.as_mut().unwrap();
        let now = Instant::now();
        rt.media_audio_mut().set_playback_enabled(true);
        rt.media_audio_mut()
            .push_playback_block(
                &vec![
                    5i16;
                    nightjar_desktop_media::workstation::audio::WORK_PLAYBACK_BLOCK_SAMPLES
                ],
                now,
                now,
            )
            .unwrap();
        rt.media_clipboard_mut()
            .set_access(nightjar_core::work_clipboard::Access {
                read: true,
                write: true,
                files_read: false,
                files_write: false,
            });
    }
    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `r#type` is sound.
    let mut clip_ev: SDL_Event = unsafe { std::mem::zeroed() };
    clip_ev.r#type = SDL_EVENT_CLIPBOARD_UPDATE.0;
    assert!(!coord.handle_sdl_event(&clip_ev));
    assert!(coord.local_clipboard_dirty);
    {
        let rt = coord.runtime.as_mut().unwrap();
        let rev = rt.media_clipboard().current_revision();
        rt.media_clipboard_mut()
            .accept_remote_item(
                rev,
                nightjar_core::work_clipboard::Item::Text("work-copy".into()),
            )
            .unwrap();
    }
    // Clear dirty flag so the newer inbound remote item publishes to OS cleanly.
    coord.local_clipboard_dirty = false;

    // poll_runtime drains audio block to spy sink and publishes remote clipboard to OS.
    let _ = coord.poll_runtime();
    assert_eq!(audio_state.lock().unwrap().blocks, 1);
    assert!(audio_state.lock().unwrap().active);
    assert_eq!(
        clip_state.lock().unwrap().os_text.as_deref(),
        Some("work-copy")
    );
    assert_eq!(clip_state.lock().unwrap().sets, 1);
    assert!(clip_state.lock().unwrap().owned);

    // Turning the sync off here only ends the exchange.
    let mut read_on = |coord: &mut WorkCoordinator, on: bool| {
        let work = hosts.get_mut(id).unwrap().native.work.as_mut().unwrap();
        work.device_settings.clipboard_write_enabled = true;
        work.device_settings.clipboard_read_enabled = on;
        assert!(work.grants.can_clipboard_read() && work.grants.can_clipboard_write());
        coord.sync_clipboard_access(id, &hosts);
    };
    for on in [true, false, true] {
        read_on(&mut coord, on);
        assert!(clip_state.lock().unwrap().owned);
    }
    // The PC takes the right to read back and leaves the one to write: the text goes at once.
    let mut withdrawn = work_status(WorkPhase::Active, true);
    withdrawn.revision += 1;
    withdrawn.caller.clipboard_read = false;
    let mut withdraw = |coord: &mut WorkCoordinator| {
        withdrawn.revision += 1;
        let status = WorkstationEvent::Status(Ok(withdrawn.clone()));
        coord.handle_event(id, status, &mut launcher, &mut hosts);
        assert!(coord.has_active_session());
    };
    withdraw(&mut coord);
    assert!(!clip_state.lock().unwrap().owned);
    // Only at that moment: a code copied since stays.
    clip_state.lock().unwrap().owned = true;
    withdraw(&mut coord);
    assert!(clip_state.lock().unwrap().owned);

    // Another app in front: sound stops, but the text can still be pasted there.
    coord.focus_left_work();
    assert!(coord.runtime.as_ref().unwrap().is_soft_suspended());
    assert!(!audio_state.lock().unwrap().active);
    assert!(clip_state.lock().unwrap().owned);

    // ReleaseInput wipes the persistent video_sink and flushes audio_sink. Work goes on, so its text stays.
    let client_display = ClientDisplay {
        width: 1920,
        height: 1080,
        refresh_millihz: 60_000,
        hdr: false,
    };
    coord.dispatch_intent(
        id,
        WorkIntent::ReleaseInput,
        &mut launcher,
        &mut hosts,
        client_display,
    );
    assert_eq!(coord.video_sink.decoded_surface_count(), 0);
    assert_eq!(coord.video_sink.active_decoder_count(), 0);
    assert!(!audio_state.lock().unwrap().active);
    assert!(audio_state.lock().unwrap().flushes >= 1);
    assert!(clip_state.lock().unwrap().owned);

    // Server disconnect tears down session cleanly on next poll_runtime.
    let _ = done_tx.send(());
    server_thread.join().unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < deadline && coord.has_active_session() {
        let _ = coord.poll_runtime();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!coord.has_active_session());
    // The connection was lost while another app was in front, and Work offers to resume.
    assert!(coord.detached_sessions.contains_key(&id));
    assert!(clip_state.lock().unwrap().owned);
    coord.shutdown();
    assert!(!clip_state.lock().unwrap().owned);
}

/// What came from Work stays on the clipboard until somebody has really left Work.
#[test]
fn a_lost_connection_keeps_the_copies_until_resuming_is_no_longer_offered() {
    use std::sync::atomic::AtomicU32;
    struct Clip(Arc<AtomicU32>);
    impl WorkClipboardBackend for Clip {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn set_text(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn clear_session_state(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        Ended,
        TakenOver,
        ReadWithdrawn,
        Unpaired,
        EndedFromHere,
        Resumed,
        NightjarCloses,
        // Without a lost connection.
        Disconnected,
        ResetForAFile,
        // Asked before the connection went, and not answered.
        DisconnectAsked,
        HandoffAsked,
        EndAsked,
        DisconnectFailed,
        // The answer got lost, and the PC no longer names this visit.
        DisconnectFailedAndUnnamed,
        // The answer got lost, and the second question comes too late.
        DisconnectRefusedAfterFailed,
        // The PC's next status still names this visit.
        DisconnectRefused,
        DisconnectFailedAndWorkWentOn,
    }
    use Then::*;
    for then in [
        Ended,
        TakenOver,
        ReadWithdrawn,
        Unpaired,
        EndedFromHere,
        Resumed,
        NightjarCloses,
        Disconnected,
        ResetForAFile,
        DisconnectAsked,
        HandoffAsked,
        EndAsked,
        DisconnectFailed,
        DisconnectFailedAndUnnamed,
        DisconnectRefusedAfterFailed,
        DisconnectRefused,
        DisconnectFailedAndWorkWentOn,
    ] {
        let (mut hosts, id, identity) = setup_host(true);
        let clears = Arc::new(AtomicU32::new(0));
        let mut coord = WorkCoordinator::new();
        coord.clipboard_backend = Box::new(Clip(Arc::clone(&clears)));
        let mut launcher = test_launcher();
        let mut status = work_status(WorkPhase::Active, true);
        // Two visits of one device: the name alone doesn't tell them apart.
        let visit = |since_unix_ms| {
            Some(MemberSummary {
                away: false,
                role: WireRole::Control,
                device: "Laptop".into(),
                since_unix_ms,
            })
        };
        let mut say = |coord: &mut WorkCoordinator,
                       launcher: &mut Launcher,
                       hosts: &mut Hosts,
                       phase,
                       controller,
                       clipboard_read| {
            status.revision += 1;
            status.phase = phase;
            status.controller = controller;
            status.caller.clipboard_read = clipboard_read;
            let event = WorkstationEvent::Status(Ok(status.clone()));
            coord.handle_event(id, event, launcher, hosts);
            let _ = coord.poll_runtime();
        };
        say(
            &mut coord,
            &mut launcher,
            &mut hosts,
            WorkPhase::Active,
            None,
            true,
        );
        let mut server = PassiveLoopbackServer::spawn(&identity, "kept_1", 7);
        let ticket = control_ticket("kept_1", 7, "desktop", server.port());
        let start = SessionAction::Start {};
        deliver_ticket(&mut coord, &mut launcher, &mut hosts, id, 1, start, ticket);
        server.wait_accepted();
        // Somebody can take over before this device hears that its connection is gone.
        let last = if then == TakenOver { 6 } else { 5 };
        for named in [visit(5), visit(last)] {
            say(
                &mut coord,
                &mut launcher,
                &mut hosts,
                WorkPhase::Active,
                named,
                true,
            );
        }
        let since = clears.load(Ordering::SeqCst);
        let gone = || clears.load(Ordering::SeqCst) - since;
        if matches!(then, Disconnected | ResetForAFile) {
            if then == ResetForAFile {
                coord.pending_file_transport_reset = Some(PendingFileTransportReset {
                    host_id: id,
                    generation: 7,
                    revision: 4,
                    stage: FileTransportResetStage::Disconnecting {
                        disconnect_request_id: 2,
                    },
                    queued_ops: VecDeque::new(),
                });
            }
            let released = control_ticket("released", 7, "desktop", 0);
            let action = SessionAction::Disconnect {};
            deliver_ticket(
                &mut coord,
                &mut launcher,
                &mut hosts,
                id,
                2,
                action,
                released,
            );
            let _ = coord.poll_runtime();
            assert!(coord.detached_sessions.contains_key(&id), "{then:?}");
            assert_eq!(gone(), u32::from(then == Disconnected), "{then:?}");
            server.close();
            coord.shutdown();
            continue;
        }
        let asked = match then {
            HandoffAsked => Some(WorkIntent::Handoff),
            EndAsked => Some(WorkIntent::EndConfirmed {
                expected_generation: 7,
                expected_revision: 3,
            }),
            DisconnectAsked
            | DisconnectFailed
            | DisconnectFailedAndUnnamed
            | DisconnectRefusedAfterFailed
            | DisconnectRefused
            | DisconnectFailedAndWorkWentOn => Some(WorkIntent::Disconnect),
            _ => None,
        };
        if let Some(intent) = asked {
            let display = ClientDisplay {
                width: 1920,
                height: 1080,
                refresh_millihz: 60_000,
                hdr: false,
            };
            // The PC's answers, one for each time it is asked: true for a refusal.
            let answers: &[bool] = match then {
                DisconnectFailed | DisconnectFailedAndUnnamed | DisconnectFailedAndWorkWentOn => {
                    &[false]
                }
                DisconnectRefused => &[true],
                DisconnectRefusedAfterFailed => &[false, true],
                _ => &[],
            };
            if answers.is_empty() {
                coord.dispatch_intent(id, intent.clone(), &mut launcher, &mut hosts, display);
            }
            for refused in answers {
                coord.dispatch_intent(id, intent.clone(), &mut launcher, &mut hosts, display);
                let request_id = coord.leaving.as_ref().expect("asked to leave").request_id;
                let result = if *refused {
                    Ok(SessionReply::Refused {
                        request_id,
                        reason: RefusalReason::RevisionConflict,
                        message: "Look again.".into(),
                        code: None,
                    })
                } else {
                    Err("timed out".into())
                };
                let action = SessionAction::Disconnect {};
                coord.register_pending_session_request_for_test(id, request_id, action.clone());
                let event = WorkstationEvent::Session {
                    request_id,
                    action,
                    result,
                };
                coord.handle_event(id, event, &mut launcher, &mut hosts);
            }
            let status = match then {
                DisconnectRefused | DisconnectFailedAndWorkWentOn => {
                    Some((WorkPhase::Active, visit(5)))
                }
                DisconnectFailedAndUnnamed => Some((WorkPhase::Detached, None)),
                _ => None,
            };
            if let Some((phase, named)) = status {
                say(&mut coord, &mut launcher, &mut hosts, phase, named, true);
            }
            assert!(coord.has_active_session());
            assert_eq!(gone(), 0, "{then:?}: Work goes on until the PC answers");
        }
        server.close();
        let deadline = Instant::now() + std::time::Duration::from_secs(3);
        while Instant::now() < deadline && coord.has_active_session() {
            let _ = coord.poll_runtime();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!coord.has_active_session());
        if matches!(
            then,
            DisconnectAsked
                | HandoffAsked
                | EndAsked
                | DisconnectFailed
                | DisconnectFailedAndUnnamed
                | DisconnectRefusedAfterFailed
        ) {
            assert_ne!(gone(), 0, "{then:?}: they have left");
            let resumable = coord.detached_sessions.contains_key(&id);
            assert_eq!(resumable, then != HandoffAsked, "{then:?}");
            coord.shutdown();
            continue;
        }
        // The PC notices the loss a moment later, and names this device until then.
        let unnoticed = [
            (WorkPhase::Active, visit(5)),
            (WorkPhase::Active, visit(5)),
            (WorkPhase::Detached, None),
        ];
        for (phase, named) in unnoticed.into_iter().filter(|_| then != TakenOver) {
            say(&mut coord, &mut launcher, &mut hosts, phase, named, true);
            assert!(coord.detached_sessions.contains_key(&id), "{then:?}");
            assert_eq!(gone(), 0, "{then:?}: Work still offers to resume");
        }
        match then {
            Ended => say(
                &mut coord,
                &mut launcher,
                &mut hosts,
                WorkPhase::Ended,
                None,
                true,
            ),
            TakenOver => say(
                &mut coord,
                &mut launcher,
                &mut hosts,
                WorkPhase::Active,
                visit(6),
                true,
            ),
            ReadWithdrawn => say(
                &mut coord,
                &mut launcher,
                &mut hosts,
                WorkPhase::Detached,
                None,
                false,
            ),
            Unpaired => {
                coord.teardown_host_session(id, Some(LossReason::Revoked));
                let _ = coord.poll_runtime();
            }
            EndedFromHere => {
                let released = control_ticket("released", 7, "desktop", 0);
                let action = SessionAction::End { confirm_end: true };
                deliver_ticket(
                    &mut coord,
                    &mut launcher,
                    &mut hosts,
                    id,
                    3,
                    action,
                    released,
                );
            }
            Resumed => {
                let mut server = PassiveLoopbackServer::spawn(&identity, "kept_2", 7);
                let ticket = control_ticket("kept_2", 7, "desktop", server.port());
                let resume = SessionAction::Resume {};
                deliver_ticket(&mut coord, &mut launcher, &mut hosts, id, 3, resume, ticket);
                server.wait_accepted();
                let _ = coord.poll_runtime();
                assert!(coord.has_active_session());
                assert_eq!(gone(), 0, "the same Work goes on");
                coord.shutdown();
                server.close();
            }
            NightjarCloses | DisconnectRefused | DisconnectFailedAndWorkWentOn => coord.shutdown(),
            Disconnected
            | ResetForAFile
            | DisconnectAsked
            | HandoffAsked
            | EndAsked
            | DisconnectFailed
            | DisconnectFailedAndUnnamed
            | DisconnectRefusedAfterFailed => {
                unreachable!()
            }
        }
        assert_ne!(gone(), 0, "{then:?}");
        coord.shutdown();
    }
}

#[test]
fn coordinator_webauthn_banner_sync_and_actions_end_to_end() {
    use crate::workstation::webauthn::{
        AuthenticatorRequest, BackendOutcome, CTAP2_CMD_GET_ASSERTION, CancelHandle, CborValue,
        WorkWebAuthnBackend, encode_cbor, encode_ctap2_get_assertion_response,
    };
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_webauthn::Record;
    use std::time::Duration;

    struct InstantSignBackend(Vec<u8>);
    impl WorkWebAuthnBackend for InstantSignBackend {
        fn api_version(&self) -> u32 {
            7
        }
        fn execute(&self, _req: AuthenticatorRequest, _cancel: CancelHandle) -> BackendOutcome {
            BackendOutcome::Signed(self.0.clone())
        }
    }

    let mut ctap2_req = vec![CTAP2_CMD_GET_ASSERTION];
    encode_cbor(
        &CborValue::Map(vec![
            (CborValue::Unsigned(1), CborValue::Text("github.com".into())),
            (CborValue::Unsigned(2), CborValue::Bytes(vec![0x77; 32])),
        ]),
        &mut ctap2_req,
    );
    let ctap2_resp = encode_ctap2_get_assertion_response(&[4, 5, 6], &[0xCC; 37], &[0xDD; 64], &[]);

    let mut pc = Pc::new();

    let mut status = work_status(WorkPhase::Active, true);
    status.caller.peripherals.push(WirePeripheral::SecurityKey);
    status.capabilities.security_key = true;
    pc.event(WorkstationEvent::Status(Ok(status)));

    let server = bind_loopback(&pc.identity);
    let live_port = server.port();
    let cid = [0xC1; 16];
    let ctap2_req_srv = ctap2_req.clone();
    let ctap2_resp_srv = ctap2_resp.clone();
    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport("coord_webauthn_tok", 7, Duration::from_secs(5))
            .expect("loopback accept");

        // Handle initial video/playback/clipboard/input binds until WebAuthn (RWBN kind 10) arrives.
        let mut ch = None;
        for _ in 0..8 {
            let raw = transport.receive().expect("bind request");
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&10) {
                transport
                    .respond(|srv, req_bytes, send| -> Result<(), WireError> {
                        let verified = srv.receive("coord_webauthn_tok", 7, req_bytes)?;
                        let (wa, reply) = verified.webauthn([0x88; 16])?;
                        ch = Some(wa);
                        if !send(&reply) {
                            return Err(WireError::Unavailable);
                        }
                        Ok(())
                    })
                    .unwrap();
                break;
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_bytes, _send| -> Result<(), WireError> {
                    let _ = srv.receive("coord_webauthn_tok", 7, req_bytes)?;
                    Err(WireError::Denied)
                });
            }
        }
        let mut ch = ch.expect("WebAuthn channel bound");

        let req_wire = ch
            .seal(&Record::request(cid, "github.com", 30_000, &ctap2_req_srv).unwrap())
            .unwrap();
        transport.send(&req_wire).unwrap();

        let resp_bytes = transport.receive().expect("WebAuthn response");
        assert!(resp_bytes.starts_with(b"RWWA"));
        assert_eq!(
            ch.open(&resp_bytes).unwrap(),
            Record::response(cid, 0, &ctap2_resp_srv).unwrap()
        );
        transport.close();
    });

    let ticket = control_ticket("coord_webauthn_tok", 7, "1", live_port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    assert!(pc.coord.has_active_session());

    // Inject mock backend and present one frame so owner consent is live.
    {
        let rt = pc.coord.runtime.as_mut().unwrap();
        rt.set_webauthn_backend(Arc::new(InstantSignBackend(ctap2_resp)));
        let surf = nightjar_policy::workstation::windows::Surface {
            key: nightjar_policy::workstation::windows::SurfaceKey::new(
                nightjar_policy::workstation::windows::WindowId::new(1),
                nightjar_policy::workstation::windows::Incarnation::new(1),
            ),
            kind: nightjar_policy::workstation::windows::SurfaceKind::Monitor,
            parent: None,
            modal: false,
            bounds: nightjar_policy::workstation::windows::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale_pct: 100,
        };
        let mut sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
        rt.reconcile_snapshot(
            nightjar_policy::workstation::windows::SurfaceSnapshot {
                stamp: rt.stamp(),
                revision: 1,
                surfaces: vec![surf],
                focused: Some(surf.key),
            },
            &mut sink,
        )
        .unwrap();
        rt.accept_surface_frame(nightjar_policy::workstation::windows::SurfaceFrame {
            stamp: rt.stamp(),
            snapshot_revision: 1,
            surface: surf.key,
            revision: 1,
        })
        .unwrap();
    }

    // Poll until Request arrives and drain_intents syncs the RP ID banner into launcher.work_ui.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        if matches!(
            pc.launcher.work_ui.webauthn_state(),
            CeremonyState::AwaitingApproval(_)
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(
        pc.launcher.work_ui.webauthn_state(),
        CeremonyState::AwaitingApproval(p)
            if p.ceremony_id == cid
                && p.message() == "WorkPC is asking for a security key for github.com"
    ));

    // User explicitly clicks "Use security key" -> banner transitions and signed CTAP2 response is sent.
    assert!(pc.coord.handle_webauthn_banner_action(
        WebAuthnBannerAction::Approve { ceremony_id: cid },
        &mut pc.launcher,
    ));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pc.launcher.work_ui.webauthn_state() != &CeremonyState::Idle
    {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(pc.launcher.work_ui.webauthn_state(), &CeremonyState::Idle);
    server_thread.join().unwrap();
}

#[test]
fn b2_b3_session_replacement_isolates_delayed_disconnect_stale_drops_and_empty_snapshots() {
    use nightjar_desktop_ui::ui::work::{
        TransferDirection, TransferStatus, WorkFileOffer, WorkFileTransfer,
    };

    let (mut hosts, id_a, id_b, identity) =
        setup_host_pair([("work-pc-a", "HostA"), ("work-pc-b", "HostB")]);

    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_a,
        WorkPhase::Active,
        true,
    );
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_b,
        WorkPhase::Active,
        true,
    );

    let mut srv_a = PassiveLoopbackServer::spawn(&identity, "tok_host_a", 7);
    let mut srv_b = PassiveLoopbackServer::spawn(&identity, "tok_host_b", 9);
    let port_a = srv_a.port();
    let port_b = srv_b.port();

    // Attach Host A and record its immutable identity + a queued toolbar intent & drop.
    let ticket_a = control_ticket("tok_host_a", 7, "1", port_a);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_a,
        1,
        SessionAction::Start {},
        ticket_a.clone(),
    );
    srv_a.wait_accepted();
    let identity_a = coord.active_identity().cloned().expect("host A identity");
    coord
        .pending_toolbar_intents
        .push((identity_a.clone(), WorkIntent::ReleaseInput));
    coord
        .pending_dropped_uploads
        .push((identity_a.clone(), PathBuf::from("/tmp/stale-drop.txt")));

    // Seed stale UI offers & transfers on Host B before Host B attaches.
    if let Some(work_b) = hosts.get_mut(id_b).and_then(|h| h.native.work.as_mut()) {
        work_b.file_offers.push(WorkFileOffer {
            offer_id: 99,
            name: "stale.pdf".into(),
            size_bytes: 10,
            source_label: String::new(),
            accepted: false,
            state: WorkFileOfferState::Pending,
        });
        work_b.transfers.push(WorkFileTransfer {
            transfer_id: 99,
            name: "stale.pdf".into(),
            direction: TransferDirection::Download,
            origin: nightjar_desktop_ui::ui::work::TransferOrigin::Direct,
            bytes_done: 5,
            bytes_total: 10,
            status: TransferStatus::InProgress,
            integrity_verified: false,
            requires_fresh_consent: false,
            detail: None,
        });
    }

    // Replace active session with Host B.
    let ticket_b = control_ticket("tok_host_b", 9, "1", port_b);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_b,
        2,
        SessionAction::Start {},
        ticket_b,
    );
    srv_b.wait_accepted();
    assert!(coord.has_active_session());
    assert_eq!(coord.runtime.as_ref().unwrap().host_id(), id_b);
    assert_ne!(coord.active_identity().unwrap(), &identity_a);
    // B2: Host A's queued toolbar intents and drops were cleared on replacement!
    assert!(coord.pending_toolbar_intents.is_empty());
    assert!(coord.pending_dropped_uploads.is_empty());
    // B3: Empty runtime snapshots overwrote stale offers & transfers on Host B!
    let work_b = hosts.work(id_b).unwrap();
    assert!(work_b.file_offers.is_empty());
    assert!(work_b.transfers.is_empty());

    // B3: Delayed Disconnect reply for Host A MUST NEVER tear down Host B's live runtime!
    coord.handle_event(
        id_a,
        WorkstationEvent::Session {
            request_id: 3,
            action: SessionAction::Disconnect {},
            result: Ok(SessionReply::Ticket {
                request_id: 3,
                ticket: ticket_a,
            }),
        },
        &mut launcher,
        &mut hosts,
    );
    assert!(
        coord.has_active_session() && coord.runtime.as_ref().unwrap().host_id() == id_b,
        "delayed disconnect for Host A must never touch Host B's active runtime"
    );

    coord.shutdown();
    srv_a.close();
    srv_b.close();
}

#[test]
fn b5_desktop_switch_requires_host_confirmed_viewer_removal_and_refuses_drift() {
    use nightjar_desktop_ui::ui::work::WorkMember;

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.capabilities.desktop_presentation = true;
    status.capabilities.multi_app = true;
    pc.event(WorkstationEvent::Status(Ok(status)));

    let mut server = PassiveLoopbackServer::spawn(&pc.identity, "b5_tok", 7);
    let port = server.port();
    // B5: Attach with a real `"apps"` ticket — NO manual `work.presentation = AppWindows` override!
    let ticket = control_ticket("b5_tok", 7, "apps", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    server.wait_accepted();
    // Verify BOTH `work.presentation` AND `runtime.windows().presentation_mode()` initialized
    // automatically to `PresentationMode::AppWindows` from `ticket.scope == "apps"`!
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    assert_eq!(
        pc.coord.runtime.as_ref().unwrap().windows().presentation(),
        PresentationMode::AppWindows
    );

    // Seed one active viewer (visit_id = 42) while keeping AppWindows from the `"apps"` ticket.
    let initial_epoch = pc.coord.active_identity.as_ref().unwrap().attachment_epoch;
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.viewers = vec![WorkMember {
            visit_id: 42,
            device: "Retroid".into(),
            role: WorkRole::Viewer,
            is_self: false,
            since_label: "Connected".into(),
        }];
        work.sharing_active = true;
    }

    // 1. Unconfirmed Desktop switch OR SelectActiveDisplay while viewers exist MUST stay AppWindows!
    pc.intent(WorkIntent::SwitchPresentation(PresentationMode::Desktop));
    assert!(pc.coord.pending_presentation_switch.is_none());
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    pc.intent(WorkIntent::SelectActiveDisplay { display_id: 1 });
    assert!(pc.coord.pending_presentation_switch.is_none());
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );

    // 2. Stale revision refuses cleanly without sending or mutating presentation!
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 999,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    assert!(pc.coord.pending_presentation_switch.is_none());
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );

    // 3. Confirmed Desktop switch with `disconnect_viewers: true`:
    //    - Keeps AppWindows before host answers.
    //    - Host refusal (`RevisionConflict`) keeps AppWindows AND preserves live runtime/ticket!
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    let pending_disconnect = pc
        .coord
        .pending_presentation_switch
        .as_ref()
        .expect("atomic SwitchPresentation queued")
        .clone();
    assert_eq!(
        pending_disconnect.action,
        SessionAction::SwitchPresentation {
            target: PresentationTarget::Desktop,
            disconnect_viewers: true,
            reauthorize_viewers: Vec::new(),
        }
    );
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    pc.event(WorkstationEvent::Session {
        request_id: pending_disconnect.request_id,
        action: pending_disconnect.action.clone(),
        result: Ok(SessionReply::Refused {
            request_id: pending_disconnect.request_id,
            reason: RefusalReason::RevisionConflict,
            message: "Audience changed".into(),
            code: None,
        }),
    });
    assert!(pc.coord.pending_presentation_switch.is_none());
    assert!(pc.coord.has_active_session());
    assert_eq!(
        pc.coord.active_identity.as_ref().unwrap().attachment_epoch,
        initial_epoch
    );
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );

    // 4. Retry `disconnect_viewers: true` -> wrong ticket scope ("apps") is refused, then
    //    authoritative `ticket.scope == "desktop"` commits Desktop WITHOUT tearing down runtime!
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    let wrong_scope_pending = pc.coord.pending_presentation_switch.clone().unwrap();
    let mut wrong_scope_ticket = pc.coord.hosts.get(&pc.id).unwrap().ticket.clone().unwrap();
    wrong_scope_ticket.scope = "apps".into();
    pc.event(WorkstationEvent::Session {
        request_id: wrong_scope_pending.request_id,
        action: wrong_scope_pending.action.clone(),
        result: Ok(SessionReply::Ticket {
            request_id: wrong_scope_pending.request_id,
            ticket: wrong_scope_ticket,
        }),
    });
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    assert!(pc.coord.has_active_session());

    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    let ok_disconnect = pc.coord.pending_presentation_switch.clone().unwrap();
    let mut desktop_ticket = pc.coord.hosts.get(&pc.id).unwrap().ticket.clone().unwrap();
    desktop_ticket.scope = "desktop".into();
    pc.event(WorkstationEvent::Session {
        request_id: ok_disconnect.request_id,
        action: ok_disconnect.action.clone(),
        result: Ok(SessionReply::Ticket {
            request_id: ok_disconnect.request_id,
            ticket: desktop_ticket,
        }),
    });
    assert!(pc.coord.has_active_session());
    assert_eq!(
        pc.coord.active_identity.as_ref().unwrap().attachment_epoch,
        initial_epoch,
        "SwitchPresentation reply must preserve live runtime and attachment epoch"
    );
    assert_eq!(
        pc.coord
            .hosts
            .get(&pc.id)
            .unwrap()
            .ticket
            .as_ref()
            .unwrap()
            .scope,
        "desktop"
    );
    assert_eq!(pc.work().unwrap().presentation, PresentationMode::Desktop);

    // 5. Switch back to AppWindows via `SessionAction::SwitchPresentation { target: Apps }`:
    //    stays Desktop until host confirms `ticket.scope == "apps"`, then commits AppWindows
    //    and preserves live runtime + attachment!
    pc.intent(WorkIntent::SwitchPresentation(PresentationMode::AppWindows));
    let pending_apps = pc.coord.pending_presentation_switch.clone().unwrap();
    assert_eq!(
        pending_apps.action,
        SessionAction::SwitchPresentation {
            target: PresentationTarget::Apps,
            disconnect_viewers: false,
            reauthorize_viewers: Vec::new(),
        }
    );
    assert_eq!(pc.work().unwrap().presentation, PresentationMode::Desktop);
    let mut apps_ticket = pc.coord.hosts.get(&pc.id).unwrap().ticket.clone().unwrap();
    apps_ticket.scope = "apps".into();
    pc.event(WorkstationEvent::Session {
        request_id: pending_apps.request_id,
        action: pending_apps.action.clone(),
        result: Ok(SessionReply::Ticket {
            request_id: pending_apps.request_id,
            ticket: apps_ticket,
        }),
    });
    assert!(pc.coord.has_active_session());
    assert_eq!(
        pc.coord.active_identity.as_ref().unwrap().attachment_epoch,
        initial_epoch
    );
    assert_eq!(
        pc.coord
            .hosts
            .get(&pc.id)
            .unwrap()
            .ticket
            .as_ref()
            .unwrap()
            .scope,
        "apps"
    );
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );

    // 6. Explicit `reauthorize_viewers` path with 2 active viewers ([42, 99]):
    //    sends `disconnect_viewers: false, reauthorize_viewers: [42, 99]` and commits Desktop
    //    only on authoritative `ticket.scope == "desktop"`!
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.revision = 4;
        work.viewers = vec![
            WorkMember {
                visit_id: 99,
                device: "Phone".into(),
                role: WorkRole::Viewer,
                is_self: false,
                since_label: "Connected".into(),
            },
            WorkMember {
                visit_id: 42,
                device: "Retroid".into(),
                role: WorkRole::Viewer,
                is_self: false,
                since_label: "Connected".into(),
            },
        ];
    }
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 4,
        viewer_visit_ids: vec![99, 42],
        reauthorize_viewers: true,
    });
    let pending_reauth = pc.coord.pending_presentation_switch.clone().unwrap();
    assert_eq!(
        pending_reauth.action,
        SessionAction::SwitchPresentation {
            target: PresentationTarget::Desktop,
            disconnect_viewers: false,
            reauthorize_viewers: vec![42, 99],
        }
    );
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    let mut reauth_ticket = pc.coord.hosts.get(&pc.id).unwrap().ticket.clone().unwrap();
    reauth_ticket.scope = "desktop".into();
    pc.event(WorkstationEvent::Session {
        request_id: pending_reauth.request_id,
        action: pending_reauth.action.clone(),
        result: Ok(SessionReply::Ticket {
            request_id: pending_reauth.request_id,
            ticket: reauth_ticket,
        }),
    });
    assert!(pc.coord.has_active_session());
    assert_eq!(
        pc.coord.active_identity.as_ref().unwrap().attachment_epoch,
        initial_epoch
    );
    assert_eq!(
        pc.coord
            .hosts
            .get(&pc.id)
            .unwrap()
            .ticket
            .as_ref()
            .unwrap()
            .scope,
        "desktop"
    );
    assert_eq!(pc.work().unwrap().presentation, PresentationMode::Desktop);

    pc.coord.shutdown();
    server.close();
}

#[test]
fn clipboard_file_upload_refuses_without_both_grants_or_attachment() {
    let mut pc = Pc::new();

    let mut status = work_status(WorkPhase::Active, true);
    status.caller.clipboard_write = false;
    status.caller.files_write = true;
    pc.event(WorkstationEvent::Status(Ok(status)));
    pc.intent(WorkIntent::UploadClipboardFile);
    assert!(
        pc.work()
            .unwrap()
            .status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Write clipboard"))
    );

    let mut status = work_status(WorkPhase::Active, true);
    status.caller.clipboard_write = true;
    status.caller.files_write = false;
    pc.event(WorkstationEvent::Status(Ok(status)));
    pc.intent(WorkIntent::UploadClipboardFile);
    assert!(
        pc.work()
            .unwrap()
            .status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Write files"))
    );

    let mut status = work_status(WorkPhase::Active, true);
    status.caller.clipboard_write = true;
    status.caller.files_write = true;
    pc.event(WorkstationEvent::Status(Ok(status)));
    pc.intent(WorkIntent::UploadClipboardFile);
    assert!(
        pc.work()
            .unwrap()
            .status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Connect to the second desktop"))
    );
}

#[test]
fn h7_read_only_active_share_refuses_drop_without_redirecting() {
    use nightjar_desktop_ui::ui::work::WorkSharedFolder;

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.caller.files_read = true;
    status.caller.files_write = true;
    pc.event(WorkstationEvent::Status(Ok(status)));
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.shared_folders = vec![
            WorkSharedFolder {
                id: "1".into(),
                share_id: 1,
                name: "ReadOnlyDocs".into(),
                read_only: true,
                mounted: false,
            },
            WorkSharedFolder {
                id: "2".into(),
                share_id: 2,
                name: "WritableDrop".into(),
                read_only: false,
                mounted: false,
            },
        ];
        work.file_browser.active_share_id = Some(1);
        work.file_browser.active_share_name = "ReadOnlyDocs".into();
        work.file_browser.active_share_read_only = true;
    }
    let dummy_ticket = control_ticket("h7_tok", 7, "1", 47991);
    let identity = AttachmentIdentity::from_ticket(pc.id, 1, &dummy_ticket);
    pc.coord.enqueue_dropped_upload(
        identity,
        PathBuf::from("/tmp/should-not-redirect.txt"),
        &mut pc.launcher,
        &pc.hosts,
    );
    assert!(
        pc.coord.pending_file_queue.is_empty(),
        "dropping onto a read-only active share must refuse rather than silently redirecting to share #2"
    );
}

#[test]
fn b2_b3_attachment_replacement_resets_confirmations_blocks_stale_dialog_and_discards_uncorrelated_attach()
 {
    use nightjar_desktop_ui::ui::work::WorkDialog;

    let (mut hosts, id_a, id_b, identity) =
        setup_host_pair([("b2-host-a", "HostA"), ("b2-host-b", "HostB")]);

    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_a,
        WorkPhase::Active,
        true,
    );
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_b,
        WorkPhase::Active,
        true,
    );

    let mut srv_a = PassiveLoopbackServer::spawn(&identity, "b2_tok_a", 7);
    let mut srv_b = PassiveLoopbackServer::spawn(&identity, "b2_tok_b", 7);
    let port_a = srv_a.port();
    let port_b = srv_b.port();

    // 1. Attach Host A (generation 7, revision 3).
    let ticket_a = control_ticket("b2_tok_a", 7, "desktop", port_a);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_a,
        1,
        SessionAction::Start {},
        ticket_a.clone(),
    );
    srv_a.wait_accepted();
    let id_old = coord.active_identity().cloned().expect("host A attached");

    // Open BOTH a destructive toolbar confirmation dialog AND a launcher modal dialog!
    coord.open_toolbar_dialog_for_active(WorkDialog::EndWorkstation {
        expected_generation: 7,
        expected_revision: 3,
        running_apps: vec!["Code Studio".into()],
    });
    launcher
        .work_ui
        .dialog
        .open(WorkDialog::RestartWorkstation {
            expected_generation: 7,
            expected_revision: 3,
            affected_apps: vec!["Code Studio".into()],
        });
    assert!(coord.toolbar.has_open_dialog());
    assert_eq!(coord.toolbar_dialog_identity.as_ref(), Some(&id_old));
    assert!(launcher.work_ui.has_open_dialog());

    // 2. B3: Uncorrelated `Start` / `Resume` / `Watch` reply (NO pending request!) MUST be
    //    discarded WITHOUT displacing Host A or resetting its state!
    let ticket_b = AttachmentTicket {
        resume_binding: None,
        attachment_token: "b2_tok_b".into(),
        generation: 7, // Intentionally identical generation & revision as Host A!
        role: WireRole::Control,
        scope: "desktop".into(),
        work_alpn: WORK_ALPN.into(),
        work_port: port_b,
    };
    for action in [
        SessionAction::Start {},
        SessionAction::Resume {},
        SessionAction::Watch {},
    ] {
        coord.handle_event(
            id_b,
            WorkstationEvent::Session {
                request_id: 999,
                action,
                result: Ok(SessionReply::Ticket {
                    request_id: 999,
                    ticket: ticket_b.clone(),
                }),
            },
            &mut launcher,
            &mut hosts,
        );
        assert_eq!(
            coord.active_identity(),
            Some(&id_old),
            "uncorrelated Start/Resume/Watch reply must never displace live Host A"
        );
        assert!(coord.toolbar.has_open_dialog());
    }

    // 3. Register a pending Resume on Host A (`req 50`), then supersede with Host B Start (`req 51`)!
    coord.register_pending_session_request_for_test(id_a, 50, SessionAction::Resume {});
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id_b,
        51,
        SessionAction::Start {},
        ticket_b,
    );
    srv_b.wait_accepted();
    let id_new = coord.active_identity().cloned().expect("host B attached");
    assert_eq!(id_new.host_id, id_b);
    assert_ne!(id_new, id_old);

    // 4. B2: Both open toolbar & launcher confirmation dialogs were IMMEDIATELY closed!
    assert!(
        !coord.toolbar.has_open_dialog(),
        "open toolbar confirmation dialog must close on attachment replacement"
    );
    assert!(coord.toolbar_dialog_identity.is_none());
    assert!(
        !launcher.work_ui.has_open_dialog(),
        "open launcher confirmation dialog must close on attachment replacement"
    );

    // 5. B2: Even if a stale confirmation intent bound to `id_old` (or None) fires against
    //    Host B with identical (generation=7, revision=3), it MUST be dropped!
    coord.submit_toolbar_emitted_intents(
        Some(id_old.clone()),
        vec![
            WorkIntent::EndConfirmed {
                expected_generation: 7,
                expected_revision: 3,
            },
            WorkIntent::RestartConfirmed {
                expected_generation: 7,
                expected_revision: 3,
            },
        ],
    );
    assert!(
        coord.pending_toolbar_intents.is_empty(),
        "stale dialog confirmation bound to old AttachmentIdentity must never fire on replacement attachment"
    );
    coord.submit_toolbar_emitted_intents(
        None,
        vec![WorkIntent::EndConfirmed {
            expected_generation: 7,
            expected_revision: 3,
        }],
    );
    assert!(
        coord.pending_toolbar_intents.is_empty(),
        "unbound confirmation intent must never borrow fresh active_identity"
    );

    // 6. B3: Delayed superseded `Resume` reply (`req 50`) for Host A MUST be discarded
    //    without touching live Host B!
    coord.handle_event(
        id_a,
        WorkstationEvent::Session {
            request_id: 50,
            action: SessionAction::Resume {},
            result: Ok(SessionReply::Ticket {
                request_id: 50,
                ticket: ticket_a,
            }),
        },
        &mut launcher,
        &mut hosts,
    );
    assert_eq!(
        coord.active_identity(),
        Some(&id_new),
        "delayed superseded Resume reply for Host A must never displace live Host B"
    );
    assert_eq!(coord.runtime.as_ref().unwrap().host_id(), id_b);

    coord.shutdown();
    srv_a.close();
    srv_b.close();
}

#[test]
fn b5_overlapping_switches_empty_or_unresolved_drift_and_authoritative_runtime_viewer_sync() {
    use nightjar_core::http::native_api::workstation::{ViewerEntry, Viewers};
    use nightjar_desktop_ui::ui::work::WorkMember;

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.capabilities.desktop_presentation = true;
    status.capabilities.multi_app = true;
    pc.event(WorkstationEvent::Status(Ok(status.clone())));

    let mut server = PassiveLoopbackServer::spawn(&pc.identity, "b5_sync_tok", 7);

    // Initial `"apps"` attachment initializes BOTH WorkHostState and Runtime windows to AppWindows!
    let ticket = control_ticket("b5_sync_tok", 7, "apps", server.port());
    pc.ticket(1, SessionAction::Start {}, ticket);
    server.wait_accepted();
    assert_eq!(
        pc.work().unwrap().presentation,
        PresentationMode::AppWindows
    );
    assert_eq!(
        pc.coord.runtime.as_ref().unwrap().windows().presentation(),
        PresentationMode::AppWindows
    );
    assert_eq!(pc.coord.runtime.as_ref().unwrap().ticket().scope, "apps");

    // 1. Audience drift when current live audience became EMPTY after dialog captured [42]:
    //    MUST refuse instead of skipping comparison!
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    assert!(
        pc.coord.pending_presentation_switch.is_none(),
        "B5: empty current viewer list must refuse confirmation capturing [42] as audience drift"
    );

    // 2. Audience drift when live viewer has unresolved visit_id == 0: MUST refuse!
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.viewers = vec![WorkMember {
            visit_id: 0,
            device: "UnresolvedViewer".into(),
            role: WorkRole::Viewer,
            is_self: false,
            since_label: "Connected".into(),
        }];
        work.sharing_active = true;
    }
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    assert!(
        pc.coord.pending_presentation_switch.is_none(),
        "B5: unresolved visit_id == 0 must refuse confirmation as audience drift"
    );

    // 3. Seed detailed viewers (`extras.viewers` + `work.viewers = [42]`) and initiate switch #1.
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        invitees: None,
        request_id: 99,
        revision: 3,
        generation: 7,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 42,
            device: "Retroid".into(),
            role: WireRole::Viewer,
            since_unix_ms: 1_700_000_000_000,
        }],
    })));
    pc.intent(WorkIntent::ConfirmDesktopSwitch {
        target: PresentationMode::Desktop,
        expected_generation: 7,
        expected_revision: 3,
        viewer_visit_ids: vec![42],
        reauthorize_viewers: false,
    });
    let first_switch = pc
        .coord
        .pending_presentation_switch
        .clone()
        .expect("first presentation switch pending");

    // 4. B5: Overlapping second switch while first is in flight MUST be refused without
    //    overwriting `pending_presentation_switch`!
    pc.intent(WorkIntent::SwitchPresentation(PresentationMode::AppWindows));
    assert_eq!(
        pc.coord
            .pending_presentation_switch
            .as_ref()
            .map(|p| p.request_id),
        Some(first_switch.request_id),
        "B5: overlapping presentation switch must not overwrite in-flight PendingPresentationSwitch"
    );

    // 5. Commit switch #1 with authoritative `ticket.scope == "desktop"` -> verify BOTH
    //    runtime cached ticket AND viewer list (`work.viewers` & `extras.viewers`) sync!
    let mut desktop_ticket = pc.coord.hosts.get(&pc.id).unwrap().ticket.clone().unwrap();
    desktop_ticket.scope = "desktop".into();
    pc.event(WorkstationEvent::Session {
        request_id: first_switch.request_id,
        action: first_switch.action.clone(),
        result: Ok(SessionReply::Ticket {
            request_id: first_switch.request_id,
            ticket: desktop_ticket,
        }),
    });
    assert_eq!(
        pc.coord.runtime.as_ref().unwrap().ticket().scope,
        "desktop",
        "B5: runtime cached ticket scope must update on confirmed SwitchPresentation"
    );
    assert_eq!(
        pc.coord.runtime.as_ref().unwrap().endpoint().scope_label,
        "desktop"
    );
    assert!(
        pc.coord.hosts.get(&pc.id).unwrap().extras.viewers.is_none(),
        "B5: cached detailed viewers must clear immediately when disconnect_viewers succeeds"
    );
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(work.viewers.is_empty());
    assert!(!work.sharing_active);

    // Subsequent Status update with empty viewers must keep viewers empty AND preserve Desktop!
    let mut next_status = status;
    next_status.revision = 4;
    next_status.viewers.clear();
    pc.event(WorkstationEvent::Status(Ok(next_status)));
    let work_after = pc.hosts.work(pc.id).unwrap();
    assert!(work_after.viewers.is_empty());
    assert_eq!(work_after.presentation, PresentationMode::Desktop);

    pc.coord.shutdown();
    server.close();
}

#[test]
fn b1_display_geometry_change_renegotiates_video_and_rejected_video_preserves_desired_state() {
    use nightjar_core::http::native_api::workstation::WorkDisplay;
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_video::{Error as VideoError, Track};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    let server = bind_loopback(&pc.identity);
    let port = server.port();
    let video_attempts = Arc::new(AtomicUsize::new(0));
    let attempts_srv = Arc::clone(&video_attempts);

    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport("b1_geom_tok", 7, Duration::from_secs(5))
            .expect("accept");

        // Handle 4 video RWBN requests:
        // Attempt 1 (initial): Ok (1920x1080)
        // Attempt 2..4 (after Displays geometry change): refused -> client auto-retries
        //   MAX_VIDEO_NEGOTIATION_RETRIES (2) times (3 attempts total!), preserves desired_video,
        //   and surfaces explicit terminal error notice!
        while attempts_srv.load(Ordering::SeqCst) < 4 {
            let raw = transport.receive().expect("rwbn");
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                let n = attempts_srv.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = transport.respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive("b1_geom_tok", 7, req_raw)?;
                    match n {
                        1 => {
                            let track = Track {
                                window: 1,
                                incarnation: 1,
                                base: 1,
                                x: 0,
                                y: 0,
                                width: 1920,
                                height: 1080,
                                scale_pct: 100,
                                video_width: 1920,
                                video_height: 1080,
                                format: 0x0001,
                                colorspace: 1,
                                hdr: false,
                                packing: 0,
                                full_range: false,
                            };
                            let (_v, reply) = verified.video([0xA1; 16], &[track], &[], None)?;
                            if !send(&reply) {
                                return Err(WireError::Unavailable);
                            }
                            Ok(())
                        }
                        _ => Err(WireError::Denied),
                    }
                });
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive("b1_geom_tok", 7, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        // Keep transport alive briefly so client reads terminal error cleanly before close.
        std::thread::sleep(Duration::from_millis(200));
        transport.close();
    });

    // Work follows this device's screen, so connecting asks for its size once.
    let mut follows = work_status(WorkPhase::Active, true);
    follows.capabilities.match_screen = true;
    pc.event(WorkstationEvent::Status(Ok(follows)));
    let ticket = control_ticket("b1_geom_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    assert!(
        pc.coord
            .screen_wanted
            .as_ref()
            .is_some_and(|visit| visit.host_id == pc.id)
    );
    pc.drain();
    assert!(pc.coord.screen_wanted.is_none());
    // A PC that keeps its size is no fault to report. A button's refusal is.
    let notice = pc.work().unwrap().status_notice.clone();
    pc.event(WorkstationEvent::ScreenMatched(Err(())));
    assert_eq!(pc.work().unwrap().status_notice, notice);
    pc.event(WorkstationEvent::Displays(Err("too small".into())));
    assert_eq!(
        pc.work().unwrap().status_notice.as_deref(),
        Some("too small")
    );

    // Wait for initial video tracks (attempt #1) to become live.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(WorkSessionRuntime::has_host_video_tracks)
    {
        let _ = pc.coord.poll_runtime();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pc.coord.runtime.as_ref().unwrap().has_host_video_tracks());

    // Deliver a Displays update changing dimensions, scale_pct, and orientation while video tracks exist!
    pc.event(WorkstationEvent::Displays(Ok(Displays {
        request_id: 100,
        generation: 7,
        revision: 4,
        displays: vec![WorkDisplay {
            id: 1,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 150,
            orientation: WorkOrientation::Portrait,
            primary: true,
        }],
    })));

    // Pump until attempt #2 (Conflict -> auto-retry) and attempt #3 (Denied -> terminal) finish!
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && pc
            .coord
            .runtime
            .as_ref()
            .and_then(WorkSessionRuntime::video_negotiation_error)
            .is_none()
    {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = pc.drain();

    assert_eq!(
        video_attempts.load(Ordering::SeqCst),
        4,
        "B1: display geometry change must renegotiate video AND auto-retry refused negotiations before surfacing terminal error"
    );
    let rt = pc.coord.runtime.as_ref().unwrap();
    assert!(
        rt.desired_video(),
        "B1: rejected video negotiation must preserve desired_video instead of silently dropping it"
    );
    assert_eq!(rt.video_negotiation_error(), Some(VideoError::Denied));
    assert_eq!(
        pc.work().unwrap().status_notice.as_deref(),
        Some(picture_note::words(NoPicture::Refused))
    );
    assert_eq!(
        pc.coord.toolbar_state.picture_note,
        Some(picture_note::words(NoPicture::Refused)),
        "nothing shows"
    );
    pc.coord.runtime.as_mut().unwrap().note_shown_picture();
    let _ = pc.drain();
    assert_eq!(
        pc.coord.toolbar_state.picture_note, None,
        "the picture from before goes on, so nothing may cover it"
    );

    pc.coord.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn h3_synthetic_pen_mouse_ignored_by_toolbar_gui_and_native_pen_routed_as_pointer() {
    let mut gui = crate::gui::Gui::new();
    gui.set_ignore_synthetic_pen_mouse(true);
    let scale = crate::gui::Scale {
        pixels_per_point: 1.0,
        density: 1.0,
        size: egui::vec2(1280.0, 720.0),
    };

    // 1. Synthetic pen-mouse (`SDL_PEN_MOUSEID`) motion, button, and wheel are ignored!
    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting union fields is sound.
    let mut pen_motion: SDL_Event = unsafe { std::mem::zeroed() };
    pen_motion.motion.r#type = SDL_EVENT_MOUSE_MOTION;
    pen_motion.motion.which = SDL_PEN_MOUSEID;
    pen_motion.motion.x = 120.0;
    pen_motion.motion.y = 8.0;
    assert!(!gui.handle(&pen_motion, scale));

    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `button` is sound.
    let mut pen_btn: SDL_Event = unsafe { std::mem::zeroed() };
    pen_btn.button.r#type = SDL_EVENT_MOUSE_BUTTON_DOWN;
    pen_btn.button.which = SDL_PEN_MOUSEID;
    pen_btn.button.button = SDL_BUTTON_LEFT as u8;
    pen_btn.button.down = true;
    pen_btn.button.x = 120.0;
    pen_btn.button.y = 8.0;
    assert!(!gui.handle(&pen_btn, scale));

    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `wheel` is sound.
    let mut pen_wheel: SDL_Event = unsafe { std::mem::zeroed() };
    pen_wheel.wheel.r#type = SDL_EVENT_MOUSE_WHEEL;
    pen_wheel.wheel.which = SDL_PEN_MOUSEID;
    pen_wheel.wheel.y = 1.0;
    assert!(!gui.handle(&pen_wheel, scale));
    assert!(
        gui.take_events().is_empty(),
        "H3: toolbar GUI must ignore SDL_PEN_MOUSEID synthetic mouse events completely"
    );

    // 2. Native pen events explicitly routed when modal/toolbar captures them produce clean egui pointer events.
    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `ptouch` is sound.
    let mut pen_down: SDL_Event = unsafe { std::mem::zeroed() };
    pen_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
    pen_down.ptouch.x = 200.0;
    pen_down.ptouch.y = 150.0;
    pen_down.ptouch.down = true;
    assert!(gui.handle_pen_as_pointer(&pen_down, scale));
    let queued = gui.take_events();
    assert_eq!(queued.len(), 2);

    // 3. B2: `clear_pending_input` drains any queued GUI events immediately.
    assert!(gui.handle_pen_as_pointer(&pen_down, scale));
    gui.clear_pending_input();
    assert!(gui.take_events().is_empty());
}

#[test]
fn h4_h8_pending_cancel_bound_cancel_auto_reset_queue_advance_and_offer_rejection_retry() {
    use nightjar_core::work_clipboard::{Access as ClipboardAccess, FileEntry, Item};
    use nightjar_core::work_connection::Error as WireError;
    use std::time::Duration;

    fn offer_files(
        transport: &mut nightjar_core::work_connection::ServerTransport,
        token: &str,
        generation: u64,
        count: u8,
        after_bind: impl FnOnce(),
    ) {
        let granted = ClipboardAccess {
            read: true,
            write: false,
            files_read: true,
            files_write: false,
        };
        let mut channel = transport
            .respond(|srv, raw, send| -> Result<_, WireError> {
                let verified = srv.receive(token, generation, raw)?;
                let (channel, reply) = verified.clipboard([0xC0 + count; 16], granted)?;
                if !send(&reply) {
                    return Err(WireError::Unavailable);
                }
                Ok(channel)
            })
            .expect("bind the authenticated clipboard");
        after_bind();
        let entries = (1..=count)
            .map(|idx| FileEntry {
                share: 1,
                source: 100 + u64::from(idx),
                version: 1,
                size: 64,
                sha256: [idx; 32],
                name: format!("offer-{idx}.bin"),
            })
            .collect();
        let record = channel
            .seal(&Item::Files(entries))
            .expect("seal file offers");
        let route = transport
            .route(Service::Clipboard)
            .cloned()
            .expect("clipboard route");
        if route.interleaved() {
            let ticket = transport.queue_clipboard(&route, record).unwrap();
            while !transport.flush_clipboard(&route, &ticket).unwrap() {}
        } else {
            transport.send(&record).unwrap();
        }
    }

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.caller.clipboard_read = true;
    status.caller.files_read = true;
    status.caller.files_write = true;
    status.capabilities.files_download = true;
    pc.event(WorkstationEvent::Status(Ok(status)));
    pc.hosts
        .work_mut(pc.id)
        .unwrap()
        .device_settings
        .clipboard_read_enabled = true;

    // Server #1: handles 3 RWBN kind 7 clipboard file negotiations:
    //  #1 (offer 101): Reject (Denied) -> tests H8 offer becomes Failed (Retry & Decline actionable)
    //  #2 (offer 102, cancelled while RWBN in flight): Reject (Denied) -> tests H4 pending cancel
    //     keeps slot reserved until reply, then advances queue immediately without reset!
    //  #3 (offer 103): Accept (Ok) -> client cancels bound transfer while offer 104 is queued ->
    //     triggers automatic Disconnect -> Resume onto Server #2!
    let srv1 = bind_loopback(&pc.identity);
    let port1 = srv1.port();
    let srv2 = bind_loopback(&pc.identity);
    let port2 = srv2.port();

    let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
    let (srv2_clip_bound_tx, srv2_clip_bound_rx) = std::sync::mpsc::channel::<()>();
    let (srv2_send_offer_tx, srv2_send_offer_rx) = std::sync::mpsc::channel::<()>();
    let (srv2_accepted_tx, srv2_accepted_rx) = std::sync::mpsc::channel::<bool>();
    let srv2_premature_kind7 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let srv2_premature_srv = Arc::clone(&srv2_premature_kind7);
    let (srv2_done_tx, srv2_done_rx) = std::sync::mpsc::channel::<()>();

    let th1 = std::thread::spawn(move || {
        let mut transport = srv1
            .accept_transport("h4_tok_1", 7, Duration::from_secs(5))
            .expect("accept srv1");
        let mut file_reqs = 0usize;
        let mut _bound_link = None;
        while file_reqs < 3 {
            let raw = transport.receive().expect("srv1 req");
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                offer_files(&mut transport, "h4_tok_1", 7, 3, || {});
                continue;
            }
            if raw.starts_with(b"RWBN") && raw.get(5) == Some(&7) {
                file_reqs += 1;
                if file_reqs == 2 {
                    // Hold reply #2 until client cancels transfer #2 while RWBN is in flight!
                    let _ = hold_rx.recv();
                }
                let _ = transport.respond(|srv, req_raw, send| -> Result<(), WireError> {
                    let verified = srv.receive("h4_tok_1", 7, req_raw)?;
                    if file_reqs == 3 {
                        let expected_file = nightjar_core::work_files::File {
                            direction: nightjar_core::work_files::Direction::Download,
                            share: 1,
                            source: 103,
                            version: 1,
                            destination: 103,
                            size: 64,
                            sha256: [3u8; 32],
                        };
                        let (_req, ch, reply) = verified.file([0xB3; 16], expected_file, false)?;
                        _bound_link = Some(ch);
                        if !send(&reply) {
                            return Err(WireError::Unavailable);
                        }
                        Ok(())
                    } else {
                        Err(WireError::Denied)
                    }
                });
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive("h4_tok_1", 7, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        // Wait for client disconnect during auto transport reset.
        let _ = transport.receive();
        transport.close();
    });

    // Server #2 mirrors actual production host semantics (`listener.rs:595`):
    //  1. Binds `Service::Clipboard` cleanly over TLS.
    //  2. Rejects any premature `RWBN` kind 7 arriving BEFORE a fresh matching clipboard
    //     offer has been transmitted on the new clipboard route!
    //  3. Transmits a fresh matching `Item::Files` offer (`offer-1.bin`) over the live
    //     TLS clipboard route, then VALIDATES and ACCEPTS the client's `RWBN` kind 7!
    let th2 = std::thread::spawn(move || {
        let mut transport = srv2
            .accept_transport("h4_tok_2", 8, Duration::from_secs(5))
            .expect("accept srv2");
        let mut fresh_offer_sent = false;
        let mut accepted_kind7 = false;
        let mut _bound_link2 = None;
        while let Ok(raw) = transport.receive() {
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(3 | 9)) {
                offer_files(&mut transport, "h4_tok_2", 8, 1, || {
                    srv2_clip_bound_tx.send(()).unwrap();
                    srv2_send_offer_rx
                        .recv_timeout(Duration::from_secs(5))
                        .unwrap();
                });
                fresh_offer_sent = true;
            } else if raw.starts_with(b"RWBN") && raw.get(5) == Some(&7) {
                if !fresh_offer_sent {
                    srv2_premature_srv.store(true, Ordering::SeqCst);
                    let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                        let _ = srv.receive("h4_tok_2", 8, req_raw)?;
                        Err(WireError::Denied)
                    });
                    break;
                }
                let expected_file = nightjar_core::work_files::File {
                    direction: nightjar_core::work_files::Direction::Download,
                    share: 1,
                    source: 101,
                    version: 1,
                    destination: 101,
                    size: 64,
                    sha256: [1u8; 32],
                };
                if let Ok(ch) = transport.respond(|srv, req_raw, send| -> Result<_, WireError> {
                    let verified = srv.receive("h4_tok_2", 8, req_raw)?;
                    let (_req, ch, reply) = verified.file([0xB9; 16], expected_file, false)?;
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(ch)
                }) {
                    _bound_link2 = Some(ch);
                    accepted_kind7 = true;
                    break;
                }
            } else if raw.starts_with(b"RWBN") {
                let _ = transport.respond(|srv, req_raw, _send| -> Result<(), WireError> {
                    let _ = srv.receive("h4_tok_2", 8, req_raw)?;
                    Err(WireError::Denied)
                });
            }
        }
        let _ = srv2_accepted_tx.send(accepted_kind7);
        let _ = srv2_done_rx.recv_timeout(Duration::from_secs(3));
        transport.close();
    });

    let ticket1 = AttachmentTicket {
        resume_binding: Some("fee1471200c4413891d90e8c64980b17".into()),
        attachment_token: "h4_tok_1".into(),
        generation: 7,
        role: WireRole::Control,
        scope: "desktop".into(),
        work_alpn: WORK_ALPN.into(),
        work_port: port1,
    };
    pc.ticket(1, SessionAction::Start {}, ticket1);

    let present_test_frame = |rt: &mut WorkSessionRuntime<SdlWindowBackend>| {
        let surf = nightjar_policy::workstation::windows::Surface {
            key: nightjar_policy::workstation::windows::SurfaceKey::new(
                nightjar_policy::workstation::windows::WindowId::new(1),
                nightjar_policy::workstation::windows::Incarnation::new(1),
            ),
            kind: nightjar_policy::workstation::windows::SurfaceKind::Monitor,
            parent: None,
            modal: false,
            bounds: nightjar_policy::workstation::windows::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale_pct: 100,
        };
        let mut sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
        rt.reconcile_snapshot(
            nightjar_policy::workstation::windows::SurfaceSnapshot {
                stamp: rt.stamp(),
                revision: 1,
                surfaces: vec![surf],
                focused: Some(surf.key),
            },
            &mut sink,
        )
        .unwrap();
        rt.accept_surface_frame(nightjar_policy::workstation::windows::SurfaceFrame {
            stamp: rt.stamp(),
            snapshot_revision: 1,
            surface: surf.key,
            revision: 1,
        })
        .unwrap();
    };

    // Drain initial non-file RWBN rejections (video retries, clipboard, etc.) until transport is idle.
    let idle_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < idle_deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        let settled = pc
            .coord
            .runtime
            .as_mut()
            .is_some_and(|rt| !rt.has_in_flight_rwbn() && rt.no_picture().is_some());
        if settled {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    present_test_frame(pc.coord.runtime.as_mut().unwrap());
    let post_frame_idle = Instant::now() + Duration::from_secs(3);
    while Instant::now() < post_frame_idle {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        if pc
            .coord
            .runtime
            .as_mut()
            .is_some_and(|rt| !rt.has_in_flight_rwbn())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    // A local grant alone is insufficient. Wait for all three authenticated offers.
    let deadline = Instant::now() + Duration::from_secs(3);
    let offer_ids: Vec<u64> = loop {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        let rt = pc.coord.runtime.as_ref().unwrap();
        let offers = rt.media_clipboard().pending_file_offers();
        if !offers.is_empty() {
            assert!(rt.clipboard_file_download_ready());
            break offers.into_iter().map(|o| o.offer_id).collect();
        }
        assert!(
            Instant::now() < deadline,
            "initial clipboard offers did not arrive"
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(offer_ids.len(), 3);
    let (o1, o2, o3) = (offer_ids[0], offer_ids[1], offer_ids[2]);
    let _ = pc.drain();

    // Part A (H8): Accept offer #1 -> IMMEDIATELY enters `Negotiating` (NOT `Accepted`!),
    // then server #1 rejects -> enters `Failed(...)` so Retry & Decline stay actionable!
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: o1 });
    let _ = pc
        .coord
        .sync_runtime_ui_snapshots(&mut pc.launcher, &mut pc.hosts);
    let o1_snap = pc
        .hosts
        .work(pc.id)
        .unwrap()
        .file_offers
        .iter()
        .find(|o| o.offer_id == o1)
        .unwrap()
        .clone();
    assert_eq!(o1_snap.state, WorkFileOfferState::Negotiating);
    assert!(!o1_snap.accepted);

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        let st = pc
            .hosts
            .work(pc.id)
            .unwrap()
            .file_offers
            .iter()
            .find(|o| o.offer_id == o1)
            .unwrap()
            .state
            .clone();
        if matches!(st, WorkFileOfferState::Failed(_)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let o1_after = pc
        .hosts
        .work(pc.id)
        .unwrap()
        .file_offers
        .iter()
        .find(|o| o.offer_id == o1)
        .unwrap()
        .clone();
    assert!(
        matches!(o1_after.state, WorkFileOfferState::Failed(_)),
        "H8: rejected offer must revert to actionable Failed state, got {:?}",
        o1_after.state
    );
    assert!(!o1_after.accepted);

    // Part B (H4 pending cancel): Accept offer #2 AND queue offer #3 behind it!
    // Cancel transfer #2 WHILE its RWBN negotiation is still held on server #1 -> slot MUST
    // stay reserved (offer #3 does NOT overlap!), and once server #1 sends Denied, offer #3
    // immediately starts and binds!
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: o2 });
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: o3 });
    let t2_id = pc
        .coord
        .runtime
        .as_ref()
        .unwrap()
        .file_transfer_snapshots()
        .iter()
        .find(|t| t.name == "offer-2.bin")
        .unwrap()
        .transfer_id;
    pc.intent(WorkIntent::CancelTransfer { transfer_id: t2_id });
    // Slot stays reserved while RWBN #2 is in flight; offer #3 stays queued!
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .has_active_file_transfer()
    );
    assert_eq!(pc.coord.pending_file_queue.len(), 1);

    // Release server #1 reply #2 (Denied) -> slot clears cleanly without reset, and offer #3 binds!
    let _ = hold_tx.send(());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        let o3_accepted = pc
            .hosts
            .work(pc.id)
            .unwrap()
            .file_offers
            .iter()
            .find(|o| o.offer_id == o3)
            .is_some_and(|o| o.state == WorkFileOfferState::Accepted);
        if o3_accepted {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        pc.work()
            .unwrap()
            .file_offers
            .iter()
            .find(|o| o.offer_id == o3)
            .unwrap()
            .state,
        WorkFileOfferState::Accepted,
        "H8 + H4: offer #3 must advance cleanly after pending cancel #2 and reach Accepted on host confirm"
    );

    // Part C (H4 bound cancel + automatic transport reset): Queue retry of offer #1 behind
    // bound transfer #3, then cancel bound transfer #3 -> coordinator initiates Disconnect ->
    // Resume transport reset cleanly and advances queued retry onto Server #2!
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: o1 });
    // H4: Also verify DeclineFileOffer purges an already-queued offer from BOTH
    // `pending_file_queue` AND `work.file_offers`!
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: o2 });
    assert!(
        pc.coord.pending_file_queue.iter().any(|op| matches!(
            op,
            QueuedFileTransferOp::ClipboardDownload { offer_id, .. } if *offer_id == o2
        )),
        "o2 should be queued behind active transfer #3 before decline"
    );
    pc.intent(WorkIntent::DeclineFileOffer { offer_id: o2 });
    assert!(
        !pc.coord.pending_file_queue.iter().any(|op| matches!(
            op,
            QueuedFileTransferOp::ClipboardDownload { offer_id, .. } if *offer_id == o2
        )),
        "H4: DeclineFileOffer must purge the declined offer from pending_file_queue"
    );
    assert!(
        !pc.work()
            .unwrap()
            .file_offers
            .iter()
            .any(|o| o.offer_id == o2),
        "H4: DeclineFileOffer must purge the declined offer from work.file_offers"
    );

    let t3_id = pc
        .coord
        .runtime
        .as_ref()
        .unwrap()
        .file_transfer_snapshots()
        .iter()
        .find(|t| t.name == "offer-3.bin")
        .unwrap()
        .transfer_id;
    pc.intent(WorkIntent::CancelTransfer { transfer_id: t3_id });
    let disconnect_req_id = match pc
        .coord
        .pending_file_transport_reset
        .as_ref()
        .map(|r| &r.stage)
    {
        Some(FileTransportResetStage::Disconnecting {
            disconnect_request_id,
        }) => *disconnect_request_id,
        other => panic!("expected automatic Disconnect transport reset, got {other:?}"),
    };

    // Host confirms Disconnect -> coordinator MUST enter RefreshingStatus first (NOT send
    // Resume with the stale pre-disconnect revision, because the production host increments
    // revision on visit pruning)!
    pc.event(WorkstationEvent::Session {
        request_id: disconnect_req_id,
        action: SessionAction::Disconnect {},
        result: Ok(SessionReply::Ticket {
            request_id: disconnect_req_id,
            ticket: control_ticket("released", 7, "desktop", 0),
        }),
    });
    assert!(
        matches!(
            pc.coord
                .pending_file_transport_reset
                .as_ref()
                .map(|r| &r.stage),
            Some(FileTransportResetStage::RefreshingStatus)
        ),
        "H4: Disconnect must refresh authoritative status before sending Resume"
    );

    // Last-device detach advances both the host generation and revision.
    let mut post_disconnect_status = work_status(WorkPhase::Detached, false);
    post_disconnect_status.generation = 8;
    post_disconnect_status.revision = 11;
    post_disconnect_status.caller.clipboard_read = true;
    post_disconnect_status.caller.files_read = true;
    post_disconnect_status.caller.files_write = true;
    post_disconnect_status.capabilities.files_download = true;
    pc.event(WorkstationEvent::Status(Ok(post_disconnect_status)));
    let resume_req_id = match pc
        .coord
        .pending_file_transport_reset
        .as_ref()
        .map(|r| &r.stage)
    {
        Some(FileTransportResetStage::Resuming { resume_request_id }) => *resume_request_id,
        other => panic!("expected automatic Resume after Status refresh, got {other:?}"),
    };
    let pending_resume = pc
        .coord
        .hosts
        .get(&pc.id)
        .unwrap()
        .pending_session_requests
        .get(&resume_req_id)
        .expect("pending Resume request");
    assert_eq!(pending_resume.expected_generation, 8);
    assert_eq!(
        pending_resume.expected_revision, 11,
        "H4: Resume must send the refreshed post-disconnect host revision (11), not stale pre-disconnect revision"
    );

    // Host answers Resume with fresh ticket pointing to Server #2 -> rebinds queued offer #1
    // WITHOUT fabricating a local offer snapshot on the fresh clipboard adapter!
    let ticket2 = AttachmentTicket {
        resume_binding: Some("fee1471200c4413891d90e8c64980b17".into()),
        attachment_token: "h4_tok_2".into(),
        generation: 8,
        role: WireRole::Control,
        scope: "desktop".into(),
        work_alpn: WORK_ALPN.into(),
        work_port: port2,
    };
    pc.event(WorkstationEvent::Session {
        request_id: resume_req_id,
        action: SessionAction::Resume {},
        result: Ok(SessionReply::Ticket {
            request_id: resume_req_id,
            ticket: ticket2,
        }),
    });
    assert_eq!(
        pc.coord.pending_file_queue.len(),
        1,
        "H4: queued clipboard download must survive automatic Disconnect -> Status -> Resume"
    );
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .media_clipboard()
            .pending_file_offers()
            .is_empty(),
        "H4: coordinator must NEVER fabricate a local pre-disconnect clipboard offer before host re-offers"
    );

    // Establish presentation receipt AND wait for clipboard channel to bind on Server #2.
    // Even with frame presented, coordinator MUST wait for a fresh matching host clipboard
    // offer before sending RWBN kind 7!
    present_test_frame(pc.coord.runtime.as_mut().unwrap());
    let bind_deadline = Instant::now() + Duration::from_secs(3);
    let mut clip_bound = false;
    while Instant::now() < bind_deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        if !clip_bound && srv2_clip_bound_rx.try_recv().is_ok() {
            clip_bound = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        clip_bound,
        "H4: clipboard route must bind on reattached Server #2"
    );
    for _ in 0..10 {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !srv2_premature_kind7.load(Ordering::SeqCst),
        "H4: coordinator must NEVER send RWBN kind 7 before a fresh matching host clipboard offer arrives"
    );
    assert_eq!(
        pc.coord.pending_file_queue.len(),
        1,
        "H4: queued clipboard consent stays armed waiting for the fresh matching host offer"
    );

    // Now Server #2 sends the fresh matching clipboard offer over TLS -> coordinator MUST
    // automatically match it, send RWBN kind 7, and Server #2 MUST accept it!
    let _ = srv2_send_offer_tx.send(());
    let negotiate_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < negotiate_deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        let accepted = pc.coord.runtime.as_ref().is_some_and(|rt| {
            rt.media_clipboard()
                .pending_file_offers()
                .iter()
                .any(|o| o.name == "offer-1.bin" && o.state == FileOfferState::Accepted)
                && rt.has_active_file_transfer()
        });
        if accepted {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        srv2_accepted_rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap(),
        "H4: Server #2 must validate the active fresh clipboard offer and ACCEPT RWBN kind 7"
    );
    assert!(
        !srv2_premature_kind7.load(Ordering::SeqCst),
        "H4: zero premature RWBN kind 7 requests before fresh offer"
    );
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .media_clipboard()
            .pending_file_offers()
            .iter()
            .any(|o| o.name == "offer-1.bin" && o.state == FileOfferState::Accepted),
        "H4: offer-1.bin must reach Accepted after Server #2 confirms RWBN kind 7"
    );
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .has_active_file_transfer(),
        "H4: reattached active RWFT file transfer must be live on Server #2"
    );
    let _ = srv2_done_tx.send(());

    pc.coord.shutdown();
    th1.join().unwrap();
    th2.join().unwrap();
}

#[test]
fn h7_out_of_order_share_a_pagination_discarded_after_switching_to_share_b_same_policy_revision() {
    use nightjar_core::http::native_api::workstation::{FileEntrySummary, FilesReply};
    use nightjar_desktop_ui::ui::work::WorkSharedFolder;

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.caller.files_read = true;
    pc.event(WorkstationEvent::Status(Ok(status)));

    let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "h7_page_tok", 7);
    let port = srv.port();
    let ticket = control_ticket("h7_page_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    srv.wait_accepted();
    let active_id = pc.coord.active_identity().cloned().unwrap();

    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.shared_folders = vec![
            WorkSharedFolder {
                id: "1".into(),
                share_id: 1,
                name: "ShareA".into(),
                read_only: false,
                mounted: false,
            },
            WorkSharedFolder {
                id: "2".into(),
                share_id: 2,
                name: "ShareB".into(),
                read_only: false,
                mounted: false,
            },
        ];
    }

    // User requests page 2 of Share A (op_a = 10, policy_revision = 5), then immediately
    // switches to Share B (op_b = 11, policy_revision = 5) and loads Share B page 1!
    let op_a = 10u64;
    let op_b = 11u64;
    pc.coord.pending_file_ops.insert(
        op_a,
        ExpectedFileOp::ListDirectory {
            identity: active_id.clone(),
            share_id: 1,
            parent_entry: None,
            cursor: Some("page-2".into()),
            expected_policy_revision: Some(5),
        },
    );
    pc.coord.pending_file_ops.insert(
        op_b,
        ExpectedFileOp::ListDirectory {
            identity: active_id.clone(),
            share_id: 2,
            parent_entry: None,
            cursor: None,
            expected_policy_revision: Some(5),
        },
    );
    pc.coord.active_browse_op_id = Some(op_b);
    pc.coord.active_browse_target = Some((2, None, None));

    // Share B reply arrives first with policy_revision = 5.
    pc.coord
        .files_worker
        .inject_event_for_test(WorkFilesWorkerEvent::DirectoryListed {
            identity: active_id.clone(),
            operation_id: op_b,
            share_id: 2,
            parent_entry: None,
            cursor: None,
            expected_policy_revision: Some(5),
            result: Ok(FilesReply {
                request_id: 200,
                generation: 7,
                revision: 3,
                policy_revision: 5,
                shares: Vec::new(),
                entries: vec![FileEntrySummary {
                    entry_id: 201,
                    name: "share-b-doc.txt".into(),
                    is_dir: false,
                    size: 128,
                    modified_unix_ms: 0,
                    version: 1,
                    sha256: None,
                }],
                next_cursor: Some("page-2".into()),
                entry: None,
                upload: None,
            }),
        });

    // Delayed Share A page-2 reply arrives OUT OF ORDER with IDENTICAL policy_revision = 5!
    pc.coord
        .files_worker
        .inject_event_for_test(WorkFilesWorkerEvent::DirectoryListed {
            identity: active_id,
            operation_id: op_a,
            share_id: 1,
            parent_entry: None,
            cursor: Some("page-2".into()),
            expected_policy_revision: Some(5),
            result: Ok(FilesReply {
                request_id: 201,
                generation: 7,
                revision: 3,
                policy_revision: 5,
                shares: Vec::new(),
                entries: vec![FileEntrySummary {
                    entry_id: 102,
                    name: "stale-share-a-file.txt".into(),
                    is_dir: false,
                    size: 256,
                    modified_unix_ms: 0,
                    version: 1,
                    sha256: None,
                }],
                next_cursor: None,
                entry: None,
                upload: None,
            }),
        });

    let _ = pc
        .coord
        .drain_files_worker_events(&mut pc.launcher, &mut pc.hosts);
    let browser = &pc.hosts.work(pc.id).unwrap().file_browser;
    assert_eq!(browser.active_share_id, Some(2));
    let names: Vec<&str> = browser.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["share-b-doc.txt"],
        "H7: delayed Share A pagination reply must NEVER append onto Share B even when policy_revision matches"
    );

    pc.coord.shutdown();
    srv.close();
}

#[test]
fn m3_publish_queue_saturation_cleans_up_staging_file_and_budget_zero_orphans() {
    use nightjar_desktop_ui::ui::work::TransferStatus;
    use std::io::Write;

    let mut pc = Pc::new();
    pc.coord.files_worker = WorkFilesWorker::disconnected_for_test();
    pc.status(WorkPhase::Active, true);

    let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "m3_sat_tok", 7);
    let port = srv.port();
    let ticket = control_ticket("m3_sat_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    srv.wait_accepted();

    // Create a real verified staging file & reservation, then stage it on the runtime.
    let payload = b"orphan-check-verified-payload";
    let mut hasher = files::StreamingSha256::new();
    hasher.update(payload);
    let digest = hasher.finalize();
    let (staging_path, mut handle, reservation) =
        files::create_private_staging_file(777, payload.len() as u64).unwrap();
    handle.write_all(payload).unwrap();
    handle.sync_all().unwrap();
    assert!(staging_path.exists());

    pc.coord
        .runtime
        .as_mut()
        .unwrap()
        .stage_pending_download_publish_for_test(runtime::PendingDownloadPublish {
            transfer_id: 777,
            handle,
            staging_path: staging_path.clone(),
            staging_reservation: Some(reservation),
            expected_sha256: digest,
            expected_size: payload.len() as u64,
            display_name: "report.bin".into(),
            dest_dir: None,
            force_cross_fs: false,
            on_chunk: None,
        });

    // Dispatch into saturated/disconnected publish queue -> MUST clean up staging file immediately!
    assert!(pc.coord.dispatch_pending_download_publishes());
    assert!(
        !staging_path.exists(),
        "M3: failed publish queue send must immediately unlink staging file with zero orphans"
    );
    let snap = pc
        .coord
        .runtime
        .as_ref()
        .unwrap()
        .file_transfer_snapshots()
        .into_iter()
        .find(|t| t.transfer_id == 777)
        .expect("transfer snapshot exists");
    assert_eq!(snap.status, TransferStatus::FailedIntegrity);

    pc.coord.shutdown();
    srv.close();
}

#[test]
fn b1_displays_single_renegotiation_preserves_retries_and_no_app_only_perpetual_diff() {
    use nightjar_core::http::native_api::workstation::WorkDisplay;
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_video::Track;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn track(window: u64, incarnation: u64, width: u32, height: u32) -> Track {
        Track {
            window,
            incarnation,
            base: 1,
            x: 0,
            y: 0,
            width,
            height,
            scale_pct: 100,
            video_width: width,
            video_height: height,
            format: 0x0100,
            colorspace: 1,
            hdr: false,
            packing: 0,
            full_range: false,
        }
    }

    // Part A: Desktop mode -> single renegotiation per Displays geometry change,
    // zero duplicate renegotiation from `reconcile_work_surfaces`, and retry counter
    // preserved across redundant unchanged Displays refreshes!
    let (mut hosts, id, identity) = setup_host(true);
    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        WorkPhase::Active,
        true,
    );

    let srv = bind_loopback(&identity);
    let port = srv.port();
    let video_binds = Arc::new(AtomicUsize::new(0));
    let video_binds_srv = Arc::clone(&video_binds);
    let (release_retry_tx, release_retry_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

    let th = std::thread::spawn(move || {
        let mut tr = srv
            .accept_transport("b1_desk_tok", 7, Duration::from_secs(5))
            .expect("accept");
        while let Ok(raw) = tr.receive() {
            if raw.starts_with(b"RWST") {
                continue;
            }
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                let n = video_binds_srv.fetch_add(1, Ordering::SeqCst) + 1;
                match n {
                    1 => {
                        tr.respond(|s, req, send| -> Result<(), WireError> {
                            let v = s.receive("b1_desk_tok", 7, req)?;
                            let (_vid, reply) =
                                v.video([0xC1; 16], &[track(1, 1, 1920, 1080)], &[], None)?;
                            if !send(&reply) {
                                return Err(WireError::Unavailable);
                            }
                            Ok(())
                        })
                        .expect("accept initial desktop video");
                    }
                    2 => {
                        tr.respond(|s, req, send| -> Result<(), WireError> {
                            let v = s.receive("b1_desk_tok", 7, req)?;
                            let (_vid, reply) =
                                v.video([0xC2; 16], &[track(1, 2, 2560, 1440)], &[], None)?;
                            if !send(&reply) {
                                return Err(WireError::Unavailable);
                            }
                            Ok(())
                        })
                        .expect("accept first display renegotiation");
                    }
                    3 => {
                        // Refuse once so client bumps `video_retry_attempts` to 1!
                        let _ = tr.respond(|s, req, _send| -> Result<(), WireError> {
                            let _ = s.receive("b1_desk_tok", 7, req)?;
                            Err(WireError::Denied)
                        });
                    }
                    _ => {
                        // Hold retry #1 until client has processed redundant unchanged Displays!
                        let _ = release_retry_rx.recv();
                        let _ = tr.respond(|s, req, send| -> Result<(), WireError> {
                            let v = s.receive("b1_desk_tok", 7, req)?;
                            let (_vid, reply) =
                                v.video([0xC3; 16], &[track(1, 3, 3840, 2160)], &[], None)?;
                            if !send(&reply) {
                                return Err(WireError::Unavailable);
                            }
                            Ok(())
                        });
                        break;
                    }
                }
            } else if raw.starts_with(b"RWBN") {
                let _ = tr.respond(|s, req, _send| -> Result<(), WireError> {
                    let _ = s.receive("b1_desk_tok", 7, req)?;
                    Err(WireError::Denied)
                });
            }
        }
        let _ = done_rx.recv();
        tr.close();
    });

    let ticket = control_ticket("b1_desk_tok", 7, "desktop", port);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        1,
        SessionAction::Start {},
        ticket,
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = coord.poll_runtime();
        if coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_host_video_tracks() && !rt.pending_video_negotiation())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(coord.runtime.as_ref().unwrap().video_request_gen(), 1);
    assert!(!coord.runtime.as_ref().unwrap().desired_video());

    let make_displays = |rev: u64, width: u32, height: u32| Displays {
        revision: rev,
        generation: 7,
        request_id: rev,
        displays: vec![WorkDisplay {
            id: 1,
            x: 0,
            y: 0,
            width,
            height,
            scale_pct: 100,
            orientation: WorkOrientation::Landscape,
            primary: true,
        }],
    };

    // Unchanged initial & repeat Displays -> ZERO renegotiation!
    coord.handle_event(
        id,
        WorkstationEvent::Displays(Ok(make_displays(1, 1920, 1080))),
        &mut launcher,
        &mut hosts,
    );
    coord.handle_event(
        id,
        WorkstationEvent::Displays(Ok(make_displays(2, 1920, 1080))),
        &mut launcher,
        &mut hosts,
    );
    assert_eq!(
        coord.runtime.as_ref().unwrap().video_request_gen(),
        1,
        "B1: unchanged Displays refresh must NOT request video renegotiation"
    );
    assert!(!coord.runtime.as_ref().unwrap().desired_video());

    // Single Displays geometry change -> EXACTLY ONE renegotiation (NOT two!), and settles cleanly!
    coord.handle_event(
        id,
        WorkstationEvent::Displays(Ok(make_displays(3, 2560, 1440))),
        &mut launcher,
        &mut hosts,
    );
    assert_eq!(
        coord.runtime.as_ref().unwrap().video_request_gen(),
        2,
        "B1: single Displays change must request video renegotiation exactly once (not duplicated by reconcile_work_surfaces)"
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = coord.poll_runtime();
        if coord
            .runtime
            .as_ref()
            .is_some_and(|rt| !rt.desired_video() && !rt.pending_video_negotiation())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(video_binds.load(Ordering::SeqCst), 2);
    assert!(!coord.runtime.as_ref().unwrap().desired_video());
    assert_eq!(coord.runtime.as_ref().unwrap().video_retry_attempts(), 0);

    // Second Displays geometry change refused once -> retry counter bumps to 1!
    coord.handle_event(
        id,
        WorkstationEvent::Displays(Ok(make_displays(4, 3840, 2160))),
        &mut launcher,
        &mut hosts,
    );
    assert_eq!(coord.runtime.as_ref().unwrap().video_request_gen(), 3);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = coord.poll_runtime();
        if coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.video_retry_attempts() >= 1)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(coord.runtime.as_ref().unwrap().video_retry_attempts(), 1);

    // Redundant unchanged Displays refresh while retrying -> MUST preserve retry counter & gen!
    coord.handle_event(
        id,
        WorkstationEvent::Displays(Ok(make_displays(5, 3840, 2160))),
        &mut launcher,
        &mut hosts,
    );
    assert_eq!(
        coord.runtime.as_ref().unwrap().video_request_gen(),
        3,
        "B1: redundant unchanged Displays refresh must NOT bump video_request_gen"
    );
    assert_eq!(
        coord.runtime.as_ref().unwrap().video_retry_attempts(),
        1,
        "B1: redundant unchanged Displays refresh must NEVER reset video_retry_attempts"
    );

    let _ = release_retry_tx.send(());
    let _ = done_tx.send(());
    coord.shutdown();
    th.join().unwrap();

    // Part B: App-only tracks (`scope: "apps"`) -> non-empty monitor list causes ZERO
    // perpetual diff and ZERO spurious video renegotiations!
    let (mut hosts_b, id_b, id_cert_b) = setup_host(true);
    let mut coord_b = WorkCoordinator::new();
    let mut launcher_b = test_launcher();
    push_status(
        &mut coord_b,
        &mut launcher_b,
        &mut hosts_b,
        id_b,
        WorkPhase::Active,
        true,
    );
    let srv_b = bind_loopback(&id_cert_b);
    let port_b = srv_b.port();
    let app_video_binds = Arc::new(AtomicUsize::new(0));
    let app_video_binds_srv = Arc::clone(&app_video_binds);
    let (done_b_tx, done_b_rx) = std::sync::mpsc::channel::<()>();
    let th_b = std::thread::spawn(move || {
        let mut tr = srv_b
            .accept_transport("b1_apps_tok", 7, Duration::from_secs(5))
            .expect("accept apps");
        while let Ok(raw) = tr.receive() {
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                app_video_binds_srv.fetch_add(1, Ordering::SeqCst);
                tr.respond(|s, req, send| -> Result<(), WireError> {
                    let v = s.receive("b1_apps_tok", 7, req)?;
                    let (_vid, reply) =
                        v.video([0xC4; 16], &[track(500, 1, 1024, 768)], &[], None)?;
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(())
                })
                .expect("accept apps video");
                break;
            }
        }
        let _ = done_b_rx.recv();
        tr.close();
    });

    let ticket_b = control_ticket("b1_apps_tok", 7, "apps", port_b);
    coord_b.register_pending_session_request_for_test(id_b, 1, SessionAction::Start {});
    coord_b.handle_event(
        id_b,
        WorkstationEvent::Session {
            request_id: 1,
            action: SessionAction::Start {},
            result: Ok(SessionReply::Ticket {
                request_id: 1,
                ticket: ticket_b,
            }),
        },
        &mut launcher_b,
        &mut hosts_b,
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = coord_b.poll_runtime();
        if coord_b
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_host_video_tracks() && !rt.pending_video_negotiation())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(coord_b.runtime.as_ref().unwrap().video_request_gen(), 1);
    for rev in 1..=3 {
        coord_b.handle_event(
            id_b,
            WorkstationEvent::Displays(Ok(Displays {
                revision: rev,
                generation: 7,
                request_id: rev,
                displays: vec![
                    WorkDisplay {
                        id: 1,
                        x: 0,
                        y: 0,
                        width: 1920,
                        height: 1080,
                        scale_pct: 100,
                        orientation: WorkOrientation::Landscape,
                        primary: true,
                    },
                    WorkDisplay {
                        id: 2,
                        x: 1920,
                        y: 0,
                        width: 2560,
                        height: 1440,
                        scale_pct: 125,
                        orientation: WorkOrientation::Landscape,
                        primary: false,
                    },
                ],
            })),
            &mut launcher_b,
            &mut hosts_b,
        );
    }
    assert_eq!(
        coord_b.runtime.as_ref().unwrap().video_request_gen(),
        1,
        "B1: app-only tracks must NEVER perpetually diff against non-empty monitor list"
    );
    assert!(!coord_b.runtime.as_ref().unwrap().desired_video());
    assert_eq!(app_video_binds.load(Ordering::SeqCst), 1);

    let _ = done_b_tx.send(());
    coord_b.shutdown();
    th_b.join().unwrap();
}

/// A PC that answers a video request only when the test lets it, with a yes or a refusal. Ends
/// with the numbers of the video requests it got.
fn slow_pc(
    identity: &ClientIdentity,
    token: &'static str,
) -> (
    u16,
    std::sync::mpsc::Sender<bool>,
    std::thread::JoinHandle<Vec<u64>>,
) {
    use nightjar_core::work_connection::Error as WireError;
    use std::time::Duration;

    let server = bind_loopback(identity);
    let port = server.port();
    let (answer, answers) = std::sync::mpsc::channel::<bool>();
    let host = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport(token, 7, Duration::from_secs(5))
            .expect("accept");
        let mut requests = Vec::new();
        while let Ok(raw) = transport.receive() {
            if !raw.starts_with(b"RWBN") {
                continue;
            }
            let video = matches!(raw.get(5), Some(5 | 6));
            if video {
                requests.push(u64::from_le_bytes(raw[56..64].try_into().unwrap()));
            }
            let yes = video && answers.recv().unwrap_or(false);
            let _ = transport.respond(|srv, request, send| -> Result<(), WireError> {
                let verified = srv.receive(token, 7, request)?;
                if !yes {
                    return Err(WireError::Denied);
                }
                let track = nightjar_core::work_video::Track {
                    window: 0xA11,
                    incarnation: 0xB22,
                    base: 1,
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                    scale_pct: 100,
                    video_width: 1280,
                    video_height: 720,
                    format: 0x0001,
                    colorspace: 1,
                    hdr: false,
                    packing: 0,
                    full_range: false,
                };
                let (_, reply) = verified.video([0xE1; 16], &[track], &[], None)?;
                if send(&reply) {
                    Ok(())
                } else {
                    Err(WireError::Unavailable)
                }
            });
        }
        requests
    });
    (port, answer, host)
}

/// The PC lists its screen and a running program, as it does right after connecting.
fn list_screen_and_program(pc: &mut Pc, revision: u64) {
    use nightjar_core::http::native_api::workstation::{AppState, Apps, WorkApp, WorkDisplay};

    pc.event(WorkstationEvent::Displays(Ok(Displays {
        revision,
        generation: 7,
        request_id: revision,
        displays: vec![WorkDisplay {
            id: 1,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale_pct: 100,
            orientation: WorkOrientation::Landscape,
            primary: true,
        }],
    })));
    pc.event(WorkstationEvent::Apps(Ok(Apps {
        revision: revision + 1,
        generation: 7,
        request_id: revision + 1,
        apps: vec![WorkApp {
            app_id: 100,
            state: AppState::Running,
            presentation: Some(1),
        }],
    })));
}

/// Lets Work go on until `done`, at most five seconds.
fn work_until(pc: &mut Pc, done: impl Fn(&Pc) -> bool) {
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while !done(pc) && Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        let _ = pc.drain();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn shows_the_pcs_window(pc: &Pc) -> bool {
    pc.coord
        .runtime
        .as_ref()
        .is_some_and(WorkSessionRuntime::has_host_video_tracks)
}

/// nightjar #443: the lists made placeholder windows, which cancelled the waiting video request.
/// The PC's yes then counted as a refusal and Work stayed black. A PC opens its screen in half a
/// second and answers the lists meanwhile.
#[test]
fn lists_that_arrive_before_the_pcs_video_answer_do_not_cancel_the_request() {
    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "slow_tok");
    let ticket = control_ticket("slow_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);

    list_screen_and_program(&mut pc, 4);
    let runtime = pc.coord.runtime.as_ref().unwrap();
    assert!(runtime.pending_video_negotiation());
    let placeholders = runtime.controller().snapshot().cloned();

    answer.send(true).unwrap();
    work_until(&mut pc, |pc| {
        shows_the_pcs_window(pc) || pc.work().unwrap().status_notice.is_some()
    });
    let runtime = pc.coord.runtime.as_ref().unwrap();
    assert_eq!(
        (
            pc.work().unwrap().status_notice.as_deref(),
            runtime.video_negotiation_error()
        ),
        (None, None)
    );
    assert!(shows_the_pcs_window(&pc));
    let windows = &runtime.controller().snapshot().unwrap().surfaces;
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].key.window.raw(), 0xA11);
    assert_eq!(placeholders, None, "only the PC's answer makes windows");
    assert_eq!(runtime.windows().title(), "Nightjar Work · WorkPC");

    pc.coord.shutdown();
    drop(answer);
    assert_eq!(host.join().unwrap(), [1], "one request is enough");
}

/// A PC always has a desktop, so its no is never "No window open on the second desktop".
#[test]
fn a_pc_that_refuses_its_desktop_is_named_until_it_agrees() {
    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "refusing_tok");
    let ticket = control_ticket("refusing_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);

    for _ in 0..3 {
        answer.send(false).unwrap();
    }
    work_until(&mut pc, |pc| pc.work().unwrap().status_notice.is_some());
    let refused = Some(picture_note::words(NoPicture::Refused));
    assert_eq!(pc.work().unwrap().status_notice.as_deref(), refused);
    assert_eq!(pc.coord.toolbar_state.picture_note, refused);

    // Nightjar asks again by itself.
    answer.send(true).unwrap();
    work_until(&mut pc, |pc| {
        shows_the_pcs_window(pc) && pc.work().unwrap().status_notice.is_none()
    });
    assert!(shows_the_pcs_window(&pc));
    assert_eq!(pc.work().unwrap().status_notice, None);
    assert_eq!(pc.coord.toolbar_state.picture_note, None);

    pc.coord.shutdown();
    drop(answer);
    assert_eq!(host.join().unwrap(), [1, 2, 3, 4]);
}

/// It used to stay on the page until Work ended.
#[test]
fn the_note_about_a_failing_window_goes_once_every_window_goes_on() {
    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "failing_tok");
    let ticket = control_ticket("failing_tok", 7, "apps", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    answer.send(true).unwrap();
    work_until(&mut pc, shows_the_pcs_window);
    assert!(shows_the_pcs_window(&pc));

    let id = pc.id;
    for (notice, stays) in [
        (picture_note::WINDOW_KEEPS_FAILING, false),
        ("Something else", true),
    ] {
        let work = pc.hosts.get_mut(id).unwrap().native.work.as_mut();
        work.unwrap().status_notice = Some(notice.to_owned());
        let _ = pc.drain();
        assert_eq!(pc.work().unwrap().status_notice.is_some(), stays);
    }

    pc.coord.shutdown();
    drop(answer);
    assert_eq!(host.join().unwrap(), [1]);
}

/// A letter waits for the window's input, and then the person takes the keyboard back.
#[test]
fn the_work_window_says_that_a_letter_did_not_reach_the_pc() {
    use nightjar_policy::workstation::windows::LostInput;
    use sdl3_sys::everything::{SDL_KMOD_NONE, SDL_SCANCODE_A};

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "letter_tok");
    let ticket = control_ticket("letter_tok", 7, "apps", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    answer.send(true).unwrap();
    work_until(&mut pc, shows_the_pcs_window);

    let mut sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
    let rt = pc.coord.runtime.as_mut().unwrap();
    let window = rt.controller().focused().unwrap();
    let _ = rt.handle_sdl_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false, &mut sink);
    let _ = rt.handle_release_input(&mut sink);
    let _ = pc.drain();
    assert_eq!(pc.coord.toolbar_state.typing_note, None, "nobody types");
    pc.coord
        .runtime
        .as_mut()
        .unwrap()
        .handle_window_focus(window);
    let _ = pc.drain();
    let lost = picture_note::lost_input(LostInput::Some);
    assert_eq!(pc.coord.toolbar_state.typing_note, Some(lost));

    pc.coord.shutdown();
    let _ = pc.drain();
    assert_eq!(pc.coord.toolbar_state.typing_note, None);
    drop(answer);
    host.join().unwrap();
}

/// Ctrl+W closes a window while the Ctrl is still down. SDL lets it go then and names that window,
/// which is gone here. A letter in the next window must not become a shortcut.
#[test]
fn a_ctrl_comes_up_although_its_window_is_gone() {
    use sdl3_sys::everything::{
        SDL_EVENT_KEY_UP, SDL_KMOD_LCTRL, SDL_KMOD_NONE, SDL_SCANCODE_A, SDL_SCANCODE_LCTRL,
        SDL_WindowID,
    };

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "ctrl_tok");
    let ticket = control_ticket("ctrl_tok", 7, "apps", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    answer.send(true).unwrap();
    work_until(&mut pc, shows_the_pcs_window);

    let mut sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
    let held = |pc: &Pc| {
        let keys = pc.coord.runtime.as_ref().unwrap().media_input();
        keys.held_remote_keys().iter().copied().collect::<Vec<_>>()
    };
    let rt = pc.coord.runtime.as_mut().unwrap();
    let _ = rt.handle_sdl_key(SDL_SCANCODE_LCTRL, SDL_KMOD_LCTRL, true, false, &mut sink);
    let pending = (SDL_SCANCODE_LCTRL, SDL_KMOD_LCTRL);
    pc.coord.pending_panic_modifiers.push(pending);
    assert_eq!(held(&pc), [0xE0]);

    let mut release = SDL_Event::default();
    release.key.r#type = SDL_EVENT_KEY_UP;
    release.key.windowID = SDL_WindowID(4711);
    release.key.scancode = SDL_SCANCODE_LCTRL;
    assert!(!pc.coord.handle_sdl_event(&release), "it isn't Work's own");
    assert!(pc.coord.pending_panic_modifiers.is_empty());
    let rt = pc.coord.runtime.as_mut().unwrap();
    let _ = rt.handle_sdl_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true, false, &mut sink);
    assert_eq!(held(&pc), [0x04]);

    pc.coord.shutdown();
    drop(answer);
    host.join().unwrap();
}

/// Work without a window asks for the next one every second. The lists must not end that.
#[test]
fn lists_that_arrive_while_work_has_no_window_do_not_hide_the_next_one() {
    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);
    let (port, answer, host) = slow_pc(&pc.identity, "empty_tok");
    let ticket = control_ticket("empty_tok", 7, "apps", port);
    pc.ticket(1, SessionAction::Start {}, ticket);

    for _ in 0..3 {
        answer.send(false).unwrap();
    }
    work_until(&mut pc, |pc| {
        pc.coord
            .runtime
            .as_ref()
            .is_some_and(WorkSessionRuntime::no_window_open)
    });
    assert!(pc.coord.runtime.as_ref().unwrap().no_window_open());

    list_screen_and_program(&mut pc, 4);
    answer.send(true).unwrap();
    work_until(&mut pc, shows_the_pcs_window);
    assert!(shows_the_pcs_window(&pc), "the next window shows by itself");

    pc.coord.shutdown();
    drop(answer);
    assert_eq!(host.join().unwrap(), [1, 2, 3, 4]);
}

#[test]
fn b2_transport_loss_closes_launcher_confirmation_dialog_and_blocks_stale_attachment_intents() {
    use nightjar_desktop_ui::ui::work::WorkDialog;
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    // Attachment #1: open EndConfirm dialog on launcher, then kill transport ->
    // `poll_runtime_with_launcher` MUST close the launcher dialog immediately!
    let mut srv1 = PassiveLoopbackServer::spawn(&pc.identity, "b2_tok_1", 7);
    let port1 = srv1.port();
    pc.ticket(
        1,
        SessionAction::Start {},
        control_ticket("b2_tok_1", 7, "desktop", port1),
    );
    srv1.wait_accepted();
    let tag1 = pc
        .coord
        .current_attachment_tag()
        .expect("attachment tag #1");
    assert_eq!(pc.launcher.work_ui.active_attachment(), Some(tag1));

    pc.launcher.work_ui.open_dialog(WorkDialog::EndWorkstation {
        expected_generation: 7,
        expected_revision: 1,
        running_apps: Vec::new(),
    });
    assert!(pc.launcher.work_ui.dialog.is_open());
    assert_eq!(pc.launcher.work_ui.dialog_attachment(), Some(tag1));

    srv1.close();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pc.coord.has_active_session() {
        let _ = pc.coord.poll_runtime_with_launcher(&mut pc.launcher);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!pc.coord.has_active_session());
    assert!(
        !pc.launcher.work_ui.dialog.is_open(),
        "B2: transport loss via poll_runtime_with_launcher must close open launcher confirmation dialog"
    );

    // Attachment #2: SAME (host_id, generation=7), new attachment_epoch ->
    // kill transport via `poll_runtime()` (without launcher) and prove `drain_intents`
    // closes the dialog BEFORE any queued stale confirmation intent can fire!
    let mut srv2 = PassiveLoopbackServer::spawn(&pc.identity, "b2_tok_2", 7);
    let port2 = srv2.port();
    pc.ticket(
        2,
        SessionAction::Resume {},
        control_ticket("b2_tok_2", 7, "desktop", port2),
    );
    srv2.wait_accepted();
    let tag2 = pc
        .coord
        .current_attachment_tag()
        .expect("attachment tag #2");
    assert_ne!(tag1.attachment_epoch, tag2.attachment_epoch);
    pc.launcher
        .work_ui
        .open_dialog(WorkDialog::RestartWorkstation {
            expected_generation: 7,
            expected_revision: 1,
            affected_apps: Vec::new(),
        });
    assert!(pc.launcher.work_ui.dialog.is_open());

    srv2.close();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pc.coord.has_active_session() {
        let _ = pc.coord.poll_runtime();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Queue stale confirmation intents bound to tag2 and None (untagged) right before drain!
    pc.launcher.push_work_intent(HostWorkIntent {
        host: pc.id,
        intent: WorkIntent::RestartConfirmed {
            expected_generation: 7,
            expected_revision: 1,
        },
        attachment: Some(tag2),
    });
    pc.launcher.push_work_intent(HostWorkIntent {
        host: pc.id,
        intent: WorkIntent::EndConfirmed {
            expected_generation: 7,
            expected_revision: 1,
        },
        attachment: None,
    });
    let _ = pc.drain();
    assert!(
        !pc.launcher.work_ui.dialog.is_open(),
        "B2: drain_intents must close launcher confirmation dialog after transport loss"
    );
    assert!(
        pc.coord
            .hosts
            .get(&pc.id)
            .is_none_or(|e| e.pending_session_requests.is_empty()),
        "B2: stale confirmation intents after transport loss must NEVER dispatch"
    );

    // Attachment #3: live session with SAME (host_id, generation=7), newer epoch ->
    // stale confirmation intent carrying old tag1 MUST be rejected while live session stays intact!
    let mut srv3 = PassiveLoopbackServer::spawn(&pc.identity, "b2_tok_3", 7);
    let port3 = srv3.port();
    pc.ticket(
        3,
        SessionAction::Resume {},
        control_ticket("b2_tok_3", 7, "desktop", port3),
    );
    srv3.wait_accepted();
    pc.launcher.push_work_intent(HostWorkIntent {
        host: pc.id,
        intent: WorkIntent::EndConfirmed {
            expected_generation: 7,
            expected_revision: 1,
        },
        attachment: Some(tag1),
    });
    let _ = pc.drain();
    assert!(
        pc.coord.has_active_session(),
        "B2: stale tag1 EndConfirmed must NOT disturb newer live attachment"
    );
    assert!(
        pc.coord
            .hosts
            .get(&pc.id)
            .is_none_or(|e| e.pending_session_requests.is_empty()),
        "B2: stale tag1 confirmation intent must NEVER dispatch on replacement attachment"
    );

    pc.coord.shutdown();
    srv3.close();
}

#[test]
fn b3_invalidation_clears_pending_attach_and_superseded_refusals_cannot_block_live_session() {
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    let srv1 = bind_loopback(&pc.identity);
    let port1 = srv1.port();
    let (drop1_tx, drop1_rx) = std::sync::mpsc::channel::<()>();
    let th1 = std::thread::spawn(move || {
        let mut tr = srv1
            .accept_transport("b3_tok_1", 7, Duration::from_secs(5))
            .expect("accept 1");
        let _ = drop1_rx.recv();
        tr.close();
    });

    // 1. Open active session, queue an in-flight attach request, then lose transport ->
    //    `invalidate_active_attachment()` MUST clear pending & latest attach records so a
    //    delayed ticket can NEVER silently reattach!
    pc.ticket(
        10,
        SessionAction::Start {},
        control_ticket("b3_tok_1", 7, "desktop", port1),
    );
    assert!(pc.coord.has_active_session());

    pc.coord
        .register_pending_session_request_for_test(pc.id, 11, SessionAction::Resume {});
    assert_eq!(pc.coord.latest_attach_request, Some((pc.id, 11)));

    // 3. Delayed `Err` and `SessionReply::Unknown` carrying invalidated request IDs (11, 12)
    //    must NEVER consume a newer same-action pending request (#30) registered after attach!
    pc.coord
        .register_pending_session_request_for_test(pc.id, 30, SessionAction::Disconnect {});
    pc.event(WorkstationEvent::Session {
        request_id: 11,
        action: SessionAction::Disconnect {},
        result: Err("stale network timeout".into()),
    });
    pc.event(WorkstationEvent::Session {
        request_id: 12,
        action: SessionAction::Disconnect {},
        result: Ok(SessionReply::Unknown),
    });
    assert!(
        pc.coord
            .hosts
            .get(&pc.id)
            .unwrap()
            .pending_session_requests
            .contains_key(&30),
        "B3: delayed Err/Unknown for old request IDs must NEVER consume a fresh same-action request"
    );
    assert_ne!(
        pc.work().unwrap().status_notice.as_deref(),
        Some("stale network timeout")
    );

    let _ = drop1_tx.send(());
    th1.join().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && pc.coord.has_active_session() {
        let _ = pc.coord.poll_runtime_with_launcher(&mut pc.launcher);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        pc.coord.latest_attach_request.is_none(),
        "B3: invalidate_active_attachment must clear latest_attach_request"
    );
    assert!(
        pc.coord
            .hosts
            .get(&pc.id)
            .unwrap()
            .pending_session_requests
            .is_empty(),
        "B3: invalidate_active_attachment must clear pending_session_requests"
    );

    // Delayed ticket for invalidated request #11 MUST be ignored cleanly!
    pc.event(WorkstationEvent::Session {
        request_id: 11,
        action: SessionAction::Resume {},
        result: Ok(SessionReply::Ticket {
            request_id: 11,
            ticket: control_ticket("b3_stale_tok", 7, "desktop", port1),
        }),
    });
    assert!(
        !pc.coord.has_active_session(),
        "B3: delayed ticket after invalidation must NOT reattach"
    );

    // 2. Register request #20, supersede it with request #21, attach #21 live, then deliver
    //    delayed `SessionReply::Refused` for superseded #20 AND invalidated #11 ->
    //    NEITHER refusal may disturb or transition the live Active session to Blocked!
    let mut srv2 = PassiveLoopbackServer::spawn(&pc.identity, "b3_tok_2", 7);
    let port2 = srv2.port();

    pc.coord
        .register_pending_session_request_for_test(pc.id, 20, SessionAction::Start {});
    pc.ticket(
        21,
        SessionAction::Start {},
        control_ticket("b3_tok_2", 7, "desktop", port2),
    );
    srv2.wait_accepted();
    assert!(pc.coord.has_active_session());
    assert_eq!(pc.work().unwrap().phase, WorkSessionPhase::Active);

    // Deliver superseded refusal #20 (RefusalReason::NotActive — exact projection.rs:466 Blocked trigger!) + stale #11!
    pc.event(WorkstationEvent::Session {
        request_id: 20,
        action: SessionAction::Start {},
        result: Ok(SessionReply::Refused {
            request_id: 20,
            reason: RefusalReason::NotActive,
            message: "superseded refusal".into(),
            code: None,
        }),
    });
    pc.event(WorkstationEvent::Session {
        request_id: 11,
        action: SessionAction::Resume {},
        result: Ok(SessionReply::Refused {
            request_id: 11,
            reason: RefusalReason::StaleAttachment,
            message: "post-invalidation refusal".into(),
            code: None,
        }),
    });

    assert!(
        pc.coord.has_active_session(),
        "B3: superseded/stale refusals must NEVER tear down the live attachment"
    );
    let work = pc.hosts.work(pc.id).unwrap();
    assert_eq!(
        work.phase,
        WorkSessionPhase::Active,
        "B3: superseded refusal must NEVER transition live Active session to Blocked"
    );
    assert_ne!(work.status_notice.as_deref(), Some("superseded refusal"));
    assert_ne!(
        work.status_notice.as_deref(),
        Some("post-invalidation refusal")
    );

    pc.coord.shutdown();
    srv2.close();
}

#[test]
fn b4_coordinator_cancel_aborts_mid_copy_worker_publish_leaving_zero_files() {
    use nightjar_desktop_ui::ui::work::TransferStatus;
    use std::io::Write;
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "b4_cancel_tok", 7);
    let port = srv.port();
    pc.ticket(
        1,
        SessionAction::Start {},
        control_ticket("b4_cancel_tok", 7, "desktop", port),
    );
    srv.wait_accepted();

    // Create isolated temp destination dir & 256 KiB verified staging payload (> 1 copy chunk).
    let dest_dir = std::env::temp_dir().join(format!(
        "nightjar-b4-cancel-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dest_dir).unwrap();
    let payload = vec![0x5Au8; 256 * 1024];
    let mut hasher = files::StreamingSha256::new();
    hasher.update(&payload);
    let digest = hasher.finalize();
    let (staging_path, mut handle, reservation) =
        files::create_private_staging_file(888, payload.len() as u64).unwrap();
    handle.write_all(&payload).unwrap();
    handle.sync_all().unwrap();

    let (mid_copy_tx, mid_copy_rx) = std::sync::mpsc::channel::<usize>();
    let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
    let dest_for_hook = dest_dir.clone();
    let mut paused_once = false;

    pc.coord
        .runtime
        .as_mut()
        .unwrap()
        .stage_pending_download_publish_for_test(runtime::PendingDownloadPublish {
            transfer_id: 888,
            handle,
            staging_path: staging_path.clone(),
            staging_reservation: Some(reservation),
            expected_sha256: digest,
            expected_size: payload.len() as u64,
            display_name: "cross-fs-large.bin".into(),
            dest_dir: Some(dest_dir.clone()),
            force_cross_fs: true,
            on_chunk: Some(Box::new(move |_written| {
                if !paused_once {
                    paused_once = true;
                    let part_files = std::fs::read_dir(&dest_for_hook)
                        .unwrap()
                        .filter_map(|e| e.ok())
                        .count();
                    let _ = mid_copy_tx.send(part_files);
                    let _ = resume_rx.recv_timeout(Duration::from_secs(5));
                }
            })),
        });

    assert!(pc.coord.dispatch_pending_download_publishes());
    let active_id = pc.coord.active_identity.clone().unwrap();
    assert!(
        pc.coord
            .active_publish_cancels
            .iter()
            .any(|((ident, _), (tid, _))| *ident == active_id && *tid == 888)
    );

    // B4: A CancelTransfer for another host with the SAME transfer_id (888) must NEVER
    // cancel or remove the active host's publication token!
    pc.coord.dispatch_intent(
        pc.id + 99,
        WorkIntent::CancelTransfer { transfer_id: 888 },
        &mut pc.launcher,
        &mut pc.hosts,
        SCREEN,
    );
    assert!(
        pc.coord
            .active_publish_cancels
            .iter()
            .any(|((ident, _), (tid, flag))| *ident == active_id
                && *tid == 888
                && !flag.load(Ordering::SeqCst)),
        "B4: reused transfer_id on another host must NEVER cancel active host's publication"
    );

    // Wait until worker is actively mid-copy with a live `.part` temp file in `dest_dir`!
    let part_count = mid_copy_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("worker entered cross-fs copy chunk loop");
    assert_eq!(
        part_count, 1,
        "B4: temporary .part file must exist mid-copy before coordinator cancel"
    );

    // Cancel through the ACTUAL coordinator while worker is actively copying!
    pc.intent(WorkIntent::CancelTransfer { transfer_id: 888 });
    let _ = resume_tx.send(());

    // Drain worker completion event cleanly.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if pc
            .coord
            .drain_files_worker_events(&mut pc.launcher, &mut pc.hosts)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let remaining_entries: Vec<_> = std::fs::read_dir(&dest_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert!(
        remaining_entries.is_empty(),
        "B4: neither destination file nor temp .part file may survive coordinator cancel, found: {remaining_entries:?}"
    );
    assert!(
        !staging_path.exists(),
        "B4: staging file must be unlinked after cancelled worker publish"
    );
    assert!(
        !pc.coord
            .active_publish_cancels
            .iter()
            .any(|(_, (tid, _))| *tid == 888)
    );
    let snap = pc
        .coord
        .runtime
        .as_ref()
        .unwrap()
        .file_transfer_snapshots()
        .into_iter()
        .find(|t| t.transfer_id == 888)
        .expect("transfer snapshot exists");
    assert_eq!(snap.status, TransferStatus::Cancelled);

    let _ = std::fs::remove_dir_all(&dest_dir);
    pc.coord.shutdown();
    srv.close();
}

#[test]
fn b5_empty_status_clears_cached_viewers_and_rejects_older_viewer_reply() {
    use nightjar_core::http::native_api::workstation::{
        AppState, Apps, MemberSummary, ViewerEntry, Viewers, WorkApp,
    };

    let mut pc = Pc::new();

    // 1. Active status at rev 3 with 1 viewer + matching detailed Viewers reply at rev 3.
    let mut status_rev3 = work_status(WorkPhase::Active, true);
    status_rev3.generation = 7;
    status_rev3.revision = 3;
    status_rev3.viewers = vec![MemberSummary {
        away: false,
        role: WireRole::Viewer,
        device: "Tablet".into(),
        since_unix_ms: 1_700_000_000_000,
    }];
    pc.event(WorkstationEvent::Status(Ok(status_rev3)));
    let viewers_rev3 = Viewers {
        invitees: None,
        revision: 3,
        generation: 7,
        request_id: 1,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 42,
            role: WireRole::Viewer,
            device: "Tablet".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
    };
    pc.event(WorkstationEvent::Viewers(Ok(viewers_rev3.clone())));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert_eq!(work.viewers.len(), 1);
        assert_eq!(work.viewers[0].visit_id, 42);
        assert!(work.sharing_active);
    }

    // 2. Newer authoritative Status at rev 4 with EMPTY viewers -> MUST clear cached detailed viewers!
    let mut status_rev4 = work_status(WorkPhase::Active, true);
    status_rev4.generation = 7;
    status_rev4.revision = 4;
    status_rev4.viewers = Vec::new();
    pc.event(WorkstationEvent::Status(Ok(status_rev4)));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert!(work.viewers.is_empty());
        assert!(!work.sharing_active);
    }

    // 3. Unrelated Apps reply triggers `reproject_from_extras` -> viewers MUST stay empty!
    pc.event(WorkstationEvent::Apps(Ok(Apps {
        revision: 4,
        generation: 7,
        request_id: 2,
        apps: vec![WorkApp {
            app_id: 100,
            state: AppState::Running,
            presentation: Some(1),
        }],
    })));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert!(
            work.viewers.is_empty(),
            "B5: unrelated Apps reply must NEVER resurrect cleared detailed viewers"
        );
        assert!(!work.sharing_active);
    }

    // 4. Older delayed detailed Viewers reply (rev 3 < status rev 4) and wrong-generation
    //    Viewers reply -> BOTH must be discarded; viewers stay empty!
    pc.event(WorkstationEvent::Viewers(Ok(viewers_rev3)));
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        invitees: None,
        revision: 99,
        generation: 6,
        request_id: 3,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 77,
            role: WireRole::Viewer,
            device: "OldGen".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
    })));
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(
        work.viewers.is_empty(),
        "B5: older delayed or stale-generation Viewers reply must NEVER overwrite empty audience status"
    );
    assert!(!work.sharing_active);

    // 5. Authoritative zero-generation ended Status (`generation == 0, revision == 5`) MUST
    //    still be distinguished from an unknown baseline and reject delayed detailed Viewers
    //    from the old active generation (gen 7) AND older zero-gen revisions (rev 4)!
    let mut status_ended = work_status(WorkPhase::Ended, false);
    status_ended.generation = 0;
    status_ended.revision = 5;
    status_ended.viewers = Vec::new();
    pc.event(WorkstationEvent::Status(Ok(status_ended)));
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        invitees: None,
        revision: 99,
        generation: 7,
        request_id: 4,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 88,
            role: WireRole::Viewer,
            device: "GhostViewer".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
    })));
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        invitees: None,
        revision: 4,
        generation: 0,
        request_id: 5,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 89,
            role: WireRole::Viewer,
            device: "OlderZeroGen".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
    })));
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(
        work.viewers.is_empty(),
        "B5: zero-generation authoritative ended status must reject delayed detailed viewers"
    );
    assert!(!work.sharing_active);
}

#[test]
fn h1_fallback_drop_releases_toolbar_gui_before_destroying_runtime_windows() {
    use std::sync::Mutex;

    let mut pc = Pc::new();
    let trace = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    pc.coord.drop_trace = Some(Arc::clone(&trace));
    pc.status(WorkPhase::Active, true);

    let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "h1_drop_tok", 7);
    let port = srv.port();

    pc.ticket(
        1,
        SessionAction::Start {},
        control_ticket("h1_drop_tok", 7, "desktop", port),
    );
    srv.wait_accepted();
    pc.coord.toolbar_gui = Some(crate::gui::Gui::new());
    pc.coord
        .runtime
        .as_mut()
        .unwrap()
        .set_drop_trace_for_test(Arc::clone(&trace));

    // Exercise fallback Drop directly WITHOUT calling `coord.shutdown()`!
    drop(pc.coord);

    let order = trace.lock().unwrap().clone();
    assert_eq!(
        order,
        vec![
            "gui_release_renderer_before_runtime",
            "runtime_destroy_windows",
            "gui_destroy",
        ],
        "H1: fallback Drop must release toolbar GUI textures strictly BEFORE runtime destroys SDL renderers"
    );

    srv.close();
}

#[test]
fn h3_native_pen_contact_locked_to_scaled_expanded_toolbar_and_remote_surface() {
    use nightjar_core::http::native_api::workstation::WorkstationCapabilities;
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_video::Track;
    use nightjar_policy::workstation::windows::{
        Incarnation, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind, SurfaceSnapshot,
        WindowId,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    let srv = bind_loopback(&pc.identity);
    let port = srv.port();
    let remote_pen_packets = Arc::new(AtomicUsize::new(0));
    let remote_pen_srv = Arc::clone(&remote_pen_packets);

    let th = std::thread::spawn(move || {
        let mut tr = srv
            .accept_transport("h3_pen_tok", 7, Duration::from_secs(5))
            .expect("accept");
        let mut input_ch = None;
        while let Ok(raw) = tr.receive() {
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                tr.respond(|s, req, send| -> Result<(), WireError> {
                    let v = s.receive("h3_pen_tok", 7, req)?;
                    let (_vid, reply) = v.video(
                        [0xD1; 16],
                        &[Track {
                            window: 10,
                            incarnation: 1,
                            base: 1,
                            x: 0,
                            y: 0,
                            width: 1280,
                            height: 720,
                            scale_pct: 100,
                            video_width: 1280,
                            video_height: 720,
                            format: 0x0100,
                            colorspace: 1,
                            hdr: false,
                            packing: 0,
                            full_range: false,
                        }],
                        &[],
                        None,
                    )?;
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(())
                })
                .expect("accept video");
            } else if raw.starts_with(b"RWBN") && raw.get(5) == Some(&4) {
                tr.respond(|s, req, send| -> Result<(), WireError> {
                    let v = s.receive("h3_pen_tok", 7, req)?;
                    let (ch, reply) = v.input([0xD2; 16])?;
                    input_ch = Some(ch);
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(())
                })
                .expect("accept input");
            } else if raw.starts_with(b"RWBN") {
                let _ = tr.respond(|s, req, _send| -> Result<(), WireError> {
                    let _ = s.receive("h3_pen_tok", 7, req)?;
                    Err(WireError::Denied)
                });
            } else if let Some(ch) = input_ch.as_mut()
                && ch.open(&raw).is_ok()
            {
                remote_pen_srv.fetch_add(1, Ordering::SeqCst);
            }
        }
        tr.close();
    });

    pc.ticket(
        1,
        SessionAction::Start {},
        control_ticket("h3_pen_tok", 7, "desktop", port),
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        if pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_host_video_tracks() && !rt.pending_video_negotiation())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let surface = Surface {
        key: SurfaceKey::new(WindowId::new(10), Incarnation::new(1)),
        kind: SurfaceKind::Application,
        parent: None,
        modal: false,
        bounds: Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        scale_pct: 100,
    };
    let handle = {
        let rt = pc.coord.runtime.as_mut().unwrap();
        let mut noop_sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
        let _ = rt.reconcile_snapshot(
            SurfaceSnapshot {
                stamp: rt.stamp(),
                revision: 2,
                surfaces: vec![surface],
                focused: Some(surface.key),
            },
            &mut noop_sink,
        );
        let handle = rt
            .windows_mut()
            .register_headless_surface_for_test(&surface, true);
        rt.accept_surface_frame(SurfaceFrame {
            stamp: rt.stamp(),
            surface: surface.key,
            revision: 2,
            snapshot_revision: 2,
        })
        .unwrap();
        rt.set_capabilities(WorkstationCapabilities {
            pen_input: true,
            ..Default::default()
        });
        rt.sync_peripheral_grants(false, false, true);
        rt.handle_window_focus(surface.key);
        handle
    };

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        if pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_input_route())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pc.coord.runtime.as_ref().unwrap().has_input_route());

    // Render one real headless egui frame of the EXPANDED toolbar (ZERO prior hover/pointer!)
    // for a 1280x720 SDL window at HiDPI `pixels_per_point = 2.0` (`640x360` egui logical pts),
    // so `last_area_rect()` holds the authentic expanded button bar rect well below 14pt!
    let gui = crate::gui::Gui::new();
    pc.coord.toolbar.toggle_pin();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 360.0),
        )),
        ..Default::default()
    };
    let mut out = gui.ctx().run_ui(raw_input, |ui| {
        let _ = pc.coord.toolbar.show(ui.ctx(), &pc.coord.toolbar_state);
    });
    out.textures_delta.clear();
    assert!(
        !gui.ctx().egui_wants_pointer_input(),
        "H3: fresh pen contact test must start with zero previous-frame egui pointer state"
    );
    let toolbar_rect = pc
        .coord
        .toolbar
        .last_area_rect()
        .expect("expanded toolbar area rect");
    let button_pt = toolbar_rect.center();
    assert!(
        button_pt.y > WorkToolbar::top_edge_hotzone_pts(),
        "H3: expanded toolbar button center ({}) must be below the {}pt top-edge hotzone",
        button_pt.y,
        WorkToolbar::top_edge_hotzone_pts()
    );

    // HiDPI scale (pixels_per_point = 2.0, density = 1.0): SDL window coords are 2x egui points!
    let scale = crate::gui::Scale {
        pixels_per_point: 2.0,
        density: 1.0,
        size: egui::vec2(1280.0, 720.0),
    };
    let sdl_btn_x = button_pt.x * 2.0;
    let sdl_btn_y = button_pt.y * 2.0;
    // Place remote surface pen contact clearly below the expanded 2-row toolbar.
    let sdl_remote_y = ((toolbar_rect.bottom() + 40.0) * 2.0).max(500.0);
    assert!(
        sdl_remote_y < 720.0,
        "H3: expanded toolbar rect ({toolbar_rect:?}) must leave remote surface room below it"
    );

    pc.coord.toolbar_gui = Some(gui);
    pc.coord.toolbar_window = Some(handle);

    let make_pen_touch = |kind: SDL_EventType, x: f32, y: f32, down: bool| -> SDL_Event {
        // SAFETY: `SDL_Event` is a C union; zero-initializing and setting `ptouch` fields is sound.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.ptouch.r#type = kind;
        ev.ptouch.windowID = SDL_WindowID(1);
        ev.ptouch.which = SDL_PenID(7);
        ev.ptouch.pen_state = if down {
            SDL_PEN_INPUT_DOWN
        } else {
            SDL_PenInputFlags(0)
        };
        ev.ptouch.x = x;
        ev.ptouch.y = y;
        ev.ptouch.down = down;
        ev
    };
    let make_pen_motion = |x: f32, y: f32| -> SDL_Event {
        // SAFETY: `SDL_Event` is a C union; zero-initializing and setting `pmotion` fields is sound.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        ev.pmotion.windowID = SDL_WindowID(1);
        ev.pmotion.which = SDL_PenID(7);
        ev.pmotion.pen_state = SDL_PEN_INPUT_DOWN;
        ev.pmotion.x = x;
        ev.pmotion.y = y;
        ev
    };

    // Contact 1: PEN_DOWN directly on expanded toolbar button -> drag far onto remote surface -> PEN_UP.
    // Ownership MUST latch to LocalUi for the entire contact with ZERO remote pen events!
    let down_ui = make_pen_touch(SDL_EVENT_PEN_DOWN, sdl_btn_x, sdl_btn_y, true);
    let drag_off = make_pen_motion(sdl_btn_x, 600.0);
    let up_off = make_pen_touch(SDL_EVENT_PEN_UP, sdl_btn_x, 600.0, false);

    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &down_ui)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::LocalUi { window: handle })
    );
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &drag_off)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::LocalUi { window: handle }),
        "H3: LocalUi pen contact must stay locked even when dragged outside toolbar"
    );
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &up_off)
    );
    assert!(pc.coord.pen_contact.is_none());
    assert!(
        pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len() >= 3,
        "H3: LocalUi pen contact must deliver pointer events to local egui"
    );
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(
        remote_pen_packets.load(Ordering::SeqCst),
        0,
        "H3: pen contact starting directly on expanded toolbar button must leak ZERO remote pen events"
    );

    // Contact 2: PEN_DOWN on remote surface -> drag directly over expanded toolbar -> PEN_UP.
    // Ownership MUST stay locked to RemoteSurface for the entire contact (never flipping mid-contact!).
    let gui_events_before = pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len();
    let down_remote = make_pen_touch(SDL_EVENT_PEN_DOWN, 400.0, sdl_remote_y, true);
    let drag_over_tb = make_pen_motion(sdl_btn_x, sdl_btn_y);
    let up_over_tb = make_pen_touch(SDL_EVENT_PEN_UP, sdl_btn_x, sdl_btn_y, false);

    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &down_remote)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::RemoteSurface { window: handle })
    );
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &drag_over_tb)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::RemoteSurface { window: handle }),
        "H3: RemoteSurface pen contact must NOT flip to LocalUi mid-contact when crossing toolbar"
    );
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &up_over_tb)
    );
    assert!(pc.coord.pen_contact.is_none());
    assert_eq!(
        pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len(),
        gui_events_before,
        "H3: RemoteSurface pen contact crossing toolbar must NOT inject events into local egui"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && remote_pen_packets.load(Ordering::SeqCst) < 3 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        remote_pen_packets.load(Ordering::SeqCst) >= 3,
        "H3: RemoteSurface pen contact (down -> motion -> up) must deliver all remote pen events"
    );

    // Contact 3: Opening a modal mid-remote-stroke MUST immediately release the remote pen and
    // suppress the remainder of the stroke until lift (NEVER transferring ownership into LocalUi!).
    let gui_events_before_modal = pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len();
    let packets_before_c3 = remote_pen_packets.load(Ordering::SeqCst);
    let down_remote_2 = make_pen_touch(SDL_EVENT_PEN_DOWN, 400.0, sdl_remote_y, true);
    let motion_mid_modal = make_pen_motion(sdl_btn_x, sdl_btn_y);
    let up_mid_modal = make_pen_touch(SDL_EVENT_PEN_UP, sdl_btn_x, sdl_btn_y, false);
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &down_remote_2)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::RemoteSurface { window: handle })
    );
    let wait_down = Instant::now() + Duration::from_secs(3);
    while Instant::now() < wait_down
        && remote_pen_packets.load(Ordering::SeqCst) < packets_before_c3 + 1
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        remote_pen_packets.load(Ordering::SeqCst),
        packets_before_c3 + 1,
        "H3: remote PEN_DOWN must reach host before modal opens"
    );
    pc.coord.open_toolbar_dialog_for_active(
        nightjar_desktop_ui::ui::work::WorkDialog::EndWorkstation {
            expected_generation: 7,
            expected_revision: 1,
            running_apps: Vec::new(),
        },
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::Suppressed { window: handle }),
        "H3: opening a modal mid-remote-stroke must IMMEDIATELY latch Suppressed without waiting for motion"
    );
    let wait_release = Instant::now() + Duration::from_secs(3);
    while Instant::now() < wait_release
        && remote_pen_packets.load(Ordering::SeqCst) < packets_before_c3 + 2
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        remote_pen_packets.load(Ordering::SeqCst),
        packets_before_c3 + 2,
        "H3: modal opening must immediately deliver the remote pen release packet"
    );
    let packets_after_modal_release = remote_pen_packets.load(Ordering::SeqCst);
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &motion_mid_modal)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::Suppressed { window: handle }),
        "H3: opening a modal mid-remote-stroke must suppress the stroke, never switch it to LocalUi"
    );
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &up_mid_modal)
    );
    assert!(pc.coord.pen_contact.is_none());
    assert_eq!(
        pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len(),
        gui_events_before_modal,
        "H3: suppressed remote stroke after modal opens must inject ZERO events into local egui"
    );

    // Contact 3b: Early windowless proximity-out while Suppressed must consume without leaking!
    pc.coord.pen_contact = Some(PenContactTarget::Suppressed { window: handle });
    // SAFETY: `SDL_Event` is a C union; zero-initializing and setting `pproximity` fields is sound.
    let mut prox_out: SDL_Event = unsafe { std::mem::zeroed() };
    prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
    prox_out.pproximity.windowID = SDL_WindowID(0);
    prox_out.pproximity.which = SDL_PenID(7);
    assert!(pc.coord.handle_sdl_event(&prox_out));
    assert!(pc.coord.pen_contact.is_none());
    assert_eq!(
        pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len(),
        gui_events_before_modal,
        "H3: suppressed proximity-out must not leak into local egui"
    );

    // Contact 3c: Even if toolbar dialog opened directly without going through open_toolbar_dialog_for_active,
    // an immediate PEN_UP while RemoteSurface is latched releases remote pen and suppresses raw PEN_UP & LocalUi!
    pc.coord.pen_contact = Some(PenContactTarget::RemoteSurface { window: handle });
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &up_mid_modal)
    );
    assert!(pc.coord.pen_contact.is_none());
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(
        pc.coord.toolbar_gui.as_ref().unwrap().pending_events_len(),
        gui_events_before_modal
    );
    assert_eq!(
        remote_pen_packets.load(Ordering::SeqCst),
        packets_after_modal_release,
        "H3: suppressed motion, proximity-out, and immediate modal PEN_UP must produce ZERO extra remote packets"
    );

    // Fresh contact AFTER lift interacts with the open modal cleanly as LocalUi with ZERO remote packets!
    let fresh_modal_down = make_pen_touch(SDL_EVENT_PEN_DOWN, sdl_btn_x, sdl_btn_y, true);
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &fresh_modal_down)
    );
    assert_eq!(
        pc.coord.pen_contact,
        Some(PenContactTarget::LocalUi { window: handle })
    );
    let fresh_modal_up = make_pen_touch(SDL_EVENT_PEN_UP, sdl_btn_x, sdl_btn_y, false);
    assert!(
        pc.coord
            .route_sdl_pen_event_with_scale(handle, Some(scale), &fresh_modal_up)
    );
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        remote_pen_packets.load(Ordering::SeqCst),
        packets_after_modal_release,
        "H3: post-lift LocalUi modal contact must emit ZERO remote packets"
    );

    pc.coord.shutdown();
    th.join().unwrap();
}

#[test]
fn h4_reset_aborts_on_generation_mismatch_and_fresh_offer_ids_match_by_wire_tuple() {
    use nightjar_core::work_clipboard::{Access as ClipboardAccess, FileEntry, Item};

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.generation = 7;
    status.revision = 10;
    status.caller.clipboard_read = true;
    status.caller.files_read = true;
    status.capabilities.files_download = true;
    pc.event(WorkstationEvent::Status(Ok(status)));

    let old_identity = AttachmentIdentity {
        host_id: pc.id,
        attachment_epoch: 1,
        generation: 7,
        role: WorkRole::Control,
        token_digest: [0x11; 32],
    };
    let old_offer = nightjar_desktop_media::workstation::clipboard::PendingFileOffer {
        offer_id: 1,
        share: 1,
        source: 101,
        version: 1,
        size: 64,
        sha256: [0x11; 32],
        name: "old-offer.bin".into(),
        accepted: false,
        state: FileOfferState::Pending,
    };
    let mut queued_ops = VecDeque::new();
    queued_ops.push_back(QueuedFileTransferOp::ClipboardDownload {
        identity: old_identity.clone(),
        offer_id: 1,
        offer: old_offer.clone(),
        requires_fresh_host_offer: false,
    });
    // A reset revision, a generation gap, or withdrawn control each retire
    // saved state even when the pending operation still has a file grant. A lock of the PC
    // keeps it for the person who opens Work again, but nothing comes back by itself.
    let locked = Some(nightjar_core::http::native_api::workstation::Disconnected::PcLocked);
    for (generation, revision, control, disconnected) in [
        (8, 1, true, None),
        (9, 11, true, None),
        (8, 11, false, None),
        (8, 11, true, locked),
    ] {
        pc.coord.hosts.get_mut(&pc.id).unwrap().latest_status = Some((7, 10));
        let mut rt = WorkSessionRuntime::open_from_ticket(
            pc.id,
            control_ticket("before_reset", 7, "desktop", 47991),
            &pc.hosts.get(pc.id).unwrap().connect_record(),
            &pc.identity,
            SdlWindowBackend::new(),
        )
        .unwrap();
        rt.handle_disconnect(&mut pc.coord.video_sink);
        pc.coord
            .detached_sessions
            .insert(pc.id, rt.into_detached_session().unwrap());
        pc.coord.pending_file_transport_reset = Some(PendingFileTransportReset {
            host_id: pc.id,
            generation: 7,
            revision: 10,
            stage: FileTransportResetStage::RefreshingStatus,
            queued_ops: queued_ops.clone(),
        });
        let mut status = work_status(WorkPhase::Detached, false);
        status.generation = generation;
        status.revision = revision;
        status.caller.control = control;
        status.caller.files_read = true;
        status.disconnected = disconnected;
        pc.event(WorkstationEvent::Status(Ok(status)));
        assert!(pc.coord.pending_file_transport_reset.is_none());
        assert_eq!(
            pc.coord.detached_sessions.remove(&pc.id).is_some(),
            disconnected.is_some()
        );
        assert!(pc.coord.hosts[&pc.id].pending_session_requests.is_empty());
    }

    // 2. Reused numeric offer_id == 1 on a reattached adapter must NEVER collide with a
    //    rebound queued ClipboardDownload (`requires_fresh_host_offer: true`) of another file!
    let mut status = work_status(WorkPhase::Detached, false);
    status.caller.files_read = true;
    status.capabilities.files_download = true;
    pc.event(WorkstationEvent::Status(Ok(status)));
    let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "h4_reuse_tok", 7);
    let port = srv.port();
    let ticket = control_ticket("h4_reuse_tok", 7, "desktop", port);
    pc.ticket(90, SessionAction::Resume {}, ticket);
    srv.wait_accepted();
    let new_identity = pc.coord.active_identity.clone().unwrap();
    // Queue rebound old offer (`offer_id: 1`, `source: 101`, `requires_fresh_host_offer: true`).
    pc.coord.pending_file_queue.push_back(
        QueuedFileTransferOp::ClipboardDownload {
            identity: old_identity,
            offer_id: 1,
            offer: old_offer,
            requires_fresh_host_offer: false,
        }
        .rebind_identity(new_identity.clone()),
    );
    // Fresh clipboard adapter assigns reused `offer_id == 1` to an UNRELATED file (`source: 999`)!
    let fresh_id = {
        let rt = pc.coord.runtime.as_mut().unwrap();
        rt.media_clipboard_mut().set_access(ClipboardAccess {
            read: true,
            write: false,
            files_read: true,
            files_write: false,
        });
        let rev = rt.media_clipboard().current_revision();
        let _ = rt.media_clipboard_mut().accept_remote_item(
            rev,
            Item::Files(vec![FileEntry {
                share: 1,
                source: 999,
                version: 1,
                size: 128,
                sha256: [0x99; 32],
                name: "fresh-unrelated.bin".into(),
            }]),
        );
        rt.media_clipboard().pending_file_offers()[0].offer_id
    };
    assert_eq!(fresh_id, 1);

    // Accepting fresh offer `id == 1` (`source: 999`) must NOT be blocked by rebound `source: 101`!
    pc.intent(WorkIntent::AcceptFileOffer { offer_id: fresh_id });
    assert_eq!(
        pc.coord.pending_file_queue.len(),
        2,
        "H4: unrelated fresh offer with reused numeric offer_id 1 must NOT be deduplicated against pre-reconnect offer 1"
    );
    // Declining fresh offer `id == 1` (`source: 999`) must purge ONLY `source: 999`, preserving `source: 101`!
    pc.intent(WorkIntent::DeclineFileOffer { offer_id: fresh_id });
    assert_eq!(pc.coord.pending_file_queue.len(), 1);
    assert!(matches!(
        pc.coord.pending_file_queue.front(),
        Some(QueuedFileTransferOp::ClipboardDownload { offer, requires_fresh_host_offer: true, .. })
            if offer.source == 101
    ));

    pc.coord.shutdown();
    srv.close();
}

#[test]
fn non_session_reply_revisions_advance_monotonically_and_authorize_next_session_action() {
    use nightjar_core::http::native_api::workstation::{
        Apps, Displays, Manage, MemberSummary, ViewerEntry, Viewers, WorkDisplay,
    };

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.generation = 7;
    status.revision = 3;
    status.viewers = vec![MemberSummary {
        away: false,
        role: WireRole::Viewer,
        device: "Tablet".into(),
        since_unix_ms: 1_700_000_000_000,
    }];
    pc.event(WorkstationEvent::Status(Ok(status)));
    assert_eq!(pc.work().unwrap().revision, 3);
    assert_eq!(pc.coord.hosts[&pc.id].latest_status, Some((7, 3)));

    // Invite/Remove answer with the host's updated Book revision.
    let viewers_rev5 = Viewers {
        revision: 5,
        generation: 7,
        request_id: 1,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 42,
            role: WireRole::Viewer,
            device: "Tablet".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
        invitees: None,
    };
    pc.event(WorkstationEvent::Viewers(Ok(viewers_rev5.clone())));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert_eq!(work.revision, 5);
        assert_eq!(work.viewers.len(), 1);
        assert_eq!(work.viewers[0].visit_id, 42);
    }
    assert_eq!(pc.coord.hosts[&pc.id].latest_status, Some((7, 5)));

    pc.event(WorkstationEvent::Displays(Ok(Displays {
        revision: 6,
        generation: 7,
        request_id: 2,
        displays: vec![WorkDisplay {
            id: 1,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 100,
            orientation: WorkOrientation::Landscape,
            primary: true,
        }],
    })));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert_eq!(work.revision, 6);
        assert_eq!(work.displays.len(), 1);
        assert_eq!(work.displays[0].width, 2560);
    }
    pc.event(WorkstationEvent::Apps(Ok(Apps {
        revision: 7,
        generation: 7,
        request_id: 3,
        apps: vec![],
    })));
    assert_eq!(pc.work().unwrap().revision, 7);
    pc.event(WorkstationEvent::Manage(Ok(Manage {
        revision: 8,
        generation: 7,
        request_id: 4,
        processes: vec![],
        peripherals: vec![],
        terminal: None,
    })));
    assert_eq!(pc.work().unwrap().revision, 8);
    assert_eq!(pc.coord.hosts[&pc.id].latest_status, Some((7, 8)));

    // Delayed stale same-generation route replies/status and wrong-generation replies are
    // ignored without lowering the monotonic revision or overwriting newer snapshots.
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        revision: 4,
        generation: 7,
        request_id: 5,
        viewers: vec![ViewerEntry {
            away: false,
            visit: 99,
            role: WireRole::Viewer,
            device: "StaleViewer".into(),
            since_unix_ms: 1_700_000_000_000,
        }],
        invitees: None,
    })));
    pc.event(WorkstationEvent::Displays(Ok(Displays {
        revision: 7,
        generation: 7,
        request_id: 6,
        displays: vec![],
    })));
    pc.event(WorkstationEvent::Apps(Ok(Apps {
        revision: 99,
        generation: 8,
        request_id: 7,
        apps: vec![],
    })));
    let mut stale_status = work_status(WorkPhase::Active, true);
    stale_status.generation = 7;
    stale_status.revision = 7;
    stale_status.ready = false;
    pc.event(WorkstationEvent::Status(Ok(stale_status)));
    {
        let work = pc.hosts.work(pc.id).unwrap();
        assert_eq!(work.revision, 8);
        assert_eq!(work.viewers.len(), 1);
        assert_eq!(work.viewers[0].visit_id, 42);
        assert_eq!(work.displays.len(), 1);
        assert_eq!(work.displays[0].width, 2560);
    }
    assert_eq!(pc.coord.hosts[&pc.id].latest_status, Some((7, 8)));

    // The very next session action uses the adopted revision with no manual status refresh.
    pc.intent(WorkIntent::Start);
    let pending = pc.coord.hosts[&pc.id]
        .pending_session_requests
        .values()
        .find(|pending| matches!(pending.action, SessionAction::Start {}))
        .expect("Start session request queued");
    assert_eq!(pending.expected_generation, 7);
    assert_eq!(pending.expected_revision, 8);
    pc.coord.shutdown();
}

#[test]
fn clipboard_files_picked_queue_until_route_ready_and_honor_revocation_and_refusal() {
    use nightjar_core::work_clipboard::Access as ClipboardAccess;
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_video::Track;
    use std::time::Duration;

    let mut pc = Pc::new();
    let status = |revision: u64, clipboard_write: bool, files_write: bool| {
        let mut status = work_status(WorkPhase::Active, true);
        status.generation = 7;
        status.revision = revision;
        status.caller.clipboard_write = clipboard_write;
        status.caller.files_write = files_write;
        status.caller.clipboard_read = true;
        status.caller.files_read = true;
        status
    };
    pc.event(WorkstationEvent::Status(Ok(status(3, true, true))));
    let server = bind_loopback(&pc.identity);
    let port = server.port();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport("clip_queue_tok", 7, Duration::from_secs(5))
            .expect("accept");
        let raw = transport.receive().expect("initial video request");
        assert!(raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)));
        transport
            .respond(|srv, req_raw, send| -> Result<(), WireError> {
                let verified = srv.receive("clip_queue_tok", 7, req_raw)?;
                let track = Track {
                    window: 1,
                    incarnation: 1,
                    base: 1,
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 720,
                    scale_pct: 100,
                    video_width: 1280,
                    video_height: 720,
                    format: 0x0100,
                    colorspace: 1,
                    hdr: false,
                    packing: 0,
                    full_range: false,
                };
                let (_streams, reply) = verified.video([0xC4; 16], &[track], &[], None)?;
                if !send(&reply) {
                    return Err(WireError::Unavailable);
                }
                Ok(())
            })
            .expect("initial video bind");
        let _ = done_rx.recv_timeout(Duration::from_secs(3));
        transport.close();
    });
    let ticket = control_ticket("clip_queue_tok", 7, "desktop", port);
    pc.ticket(1, SessionAction::Start {}, ticket);
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && !pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_host_video_tracks() && !rt.pending_video_negotiation())
    {
        let _ = pc.coord.poll_runtime();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Keep the runtime soft-suspended so the clipboard bind stays pending without an in-flight
    // RWBN packet, letting the queue pump exercise revocation/refusal deterministically.
    {
        let rt = pc.coord.runtime.as_mut().unwrap();
        rt.handle_focus_loss(&mut pc.coord.video_sink);
    }
    let active = pc.coord.active_identity.clone().expect("attached");

    // Stale attachment epoch cannot queue a picker result onto the live attachment.
    let mut stale = active.clone();
    stale.attachment_epoch = stale.attachment_epoch.saturating_add(1);
    pc.coord
        .files_worker
        .inject_event_for_test(WorkFilesWorkerEvent::ClipboardFilesPicked {
            identity: stale,
            operation_id: 699,
            paths: vec![PathBuf::from("/tmp/stale-clipboard-upload.bin")],
        });
    let _ = pc.drain();
    assert!(pc.coord.pending_file_queue.is_empty());

    // An explicit selection queues while the upload route is still negotiating; the file is
    // never hashed or exported before `clipboard_file_upload_ready()`.
    let op_id = pc.coord.alloc_file_op_id();
    pc.coord.pending_file_ops.insert(
        op_id,
        ExpectedFileOp::ClipboardFilePicker {
            identity: active.clone(),
        },
    );
    pc.coord.sync_clipboard_access(pc.id, &pc.hosts);
    pc.coord
        .files_worker
        .inject_event_for_test(WorkFilesWorkerEvent::ClipboardFilesPicked {
            identity: active.clone(),
            operation_id: op_id,
            paths: vec![PathBuf::from("/definitely/not/a/real/clipboard-upload.bin")],
        });
    let _ = pc.drain();
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .clipboard_file_upload_negotiating()
    );
    assert!(
        !pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .clipboard_file_upload_ready()
    );
    assert_eq!(pc.coord.pending_file_queue.len(), 1);
    assert!(matches!(
        pc.coord.pending_file_queue.front(),
        Some(QueuedFileTransferOp::ClipboardUpload { identity, .. }) if identity == &active
    ));
    assert!(!pc.coord.pending_file_ops.values().any(|op| matches!(
        op,
        ExpectedFileOp::ClipboardFilePicker { .. } | ExpectedFileOp::PrepareClipboardUpload { .. }
    )));
    assert!(pc.coord.in_flight_file_prep_op.is_none());

    // Revoking either live grant cancels the queued selection loudly without reading it.
    pc.event(WorkstationEvent::Status(Ok(status(4, false, true))));
    let _ = pc
        .coord
        .pump_file_transfer_queue(&mut pc.launcher, &mut pc.hosts);
    assert!(pc.coord.pending_file_queue.is_empty());
    assert!(!pc.coord.pending_file_ops.values().any(|op| matches!(
        op,
        ExpectedFileOp::ClipboardFilePicker { .. } | ExpectedFileOp::PrepareClipboardUpload { .. }
    )));
    assert!(pc.coord.in_flight_file_prep_op.is_none());
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(
        work.status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("revoked"))
    );

    // Restore grants, queue again, then emulate a host clipboard-route refusal clearing
    // `desired.clipboard`: the queued selection is dropped loudly, never silently exported.
    pc.event(WorkstationEvent::Status(Ok(status(5, true, true))));
    let op_id = pc.coord.alloc_file_op_id();
    pc.coord.pending_file_ops.insert(
        op_id,
        ExpectedFileOp::ClipboardFilePicker {
            identity: active.clone(),
        },
    );
    pc.coord.sync_clipboard_access(pc.id, &pc.hosts);
    pc.coord
        .files_worker
        .inject_event_for_test(WorkFilesWorkerEvent::ClipboardFilesPicked {
            identity: active.clone(),
            operation_id: op_id,
            paths: vec![PathBuf::from("/definitely/not/a/real/refused-upload.bin")],
        });
    let _ = pc.drain();
    assert_eq!(pc.coord.pending_file_queue.len(), 1);
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .clipboard_file_upload_negotiating()
    );
    pc.coord
        .runtime
        .as_mut()
        .unwrap()
        .sync_clipboard_grant(ClipboardAccess::default());
    assert!(
        !pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .clipboard_file_upload_negotiating()
    );
    let _ = pc.drain();
    assert!(pc.coord.pending_file_queue.is_empty());
    assert!(!pc.coord.pending_file_ops.values().any(|op| matches!(
        op,
        ExpectedFileOp::ClipboardFilePicker { .. } | ExpectedFileOp::PrepareClipboardUpload { .. }
    )));
    assert!(pc.coord.in_flight_file_prep_op.is_none());
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(
        work.status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains("unavailable"))
    );

    let _ = done_tx.send(());
    pc.coord.shutdown();
    server_thread.join().unwrap();
}

#[test]
fn viewer_list_updates_use_local_ticket_role_not_device_labels() {
    use nightjar_core::http::native_api::workstation::{ViewerEntry, Viewers};

    let mut pc = Pc::new();
    let mut status = work_status(WorkPhase::Active, true);
    status.generation = 7;
    status.revision = 3;
    pc.event(WorkstationEvent::Status(Ok(status)));
    if let Some(entry) = pc.coord.hosts.get_mut(&pc.id) {
        entry.extras.local_role = Some(WorkRole::Viewer);
    }
    if let Some(work) = pc.hosts.work_mut(pc.id) {
        work.local_role = WorkRole::Viewer;
    }
    pc.event(WorkstationEvent::Viewers(Ok(Viewers {
        revision: 3,
        generation: 7,
        request_id: 1,
        invitees: None,
        viewers: vec![
            ViewerEntry {
                away: false,
                visit: 41,
                role: WireRole::Viewer,
                device: "Shared label".into(),
                since_unix_ms: 1_700_000_000_000,
            },
            ViewerEntry {
                away: false,
                visit: 42,
                role: WireRole::Viewer,
                device: "Shared label".into(),
                since_unix_ms: 1_700_000_005_000,
            },
        ],
    })));
    let work = pc.hosts.work(pc.id).unwrap();
    assert_eq!(work.local_role, WorkRole::Viewer);
    assert!(work.self_is_viewer());
    assert_eq!(work.viewers.len(), 2);
    assert!(work.viewers.iter().all(|viewer| !viewer.is_self));

    // Clearing the ticket role removes viewer identity even before the next status reply.
    pc.coord.hosts.get_mut(&pc.id).unwrap().extras.local_role = None;
    pc.coord.reproject_from_extras(pc.id, &mut pc.hosts);
    let work = pc.hosts.work(pc.id).unwrap();
    assert!(!work.self_is_viewer());
    assert!(work.viewers.iter().all(|viewer| !viewer.is_self));
}

#[test]
fn work_toolbar_syncs_local_agent_hud_and_drains_takeover_actions() {
    use nightjar_core::http::native_api::mcp_ipc::{
        AgentControlAction, AgentGuardConfig, AgentState, IPC_PROTOCOL_VERSION, McpIpcRequest,
        McpOp, McpProfile,
    };
    use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;

    let wake: crate::hosts::Waker = Arc::new(|| {});
    let bridge = crate::mcp_bridge::McpBridge::new_for_test(
        AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            human_takeover_cooldown_ms: 5_000,
            ..AgentGuardConfig::default()
        },
        wake,
    );
    let req = bridge.dispatch_ipc_for_test(McpIpcRequest {
        id: 1,
        version: IPC_PROTOCOL_VERSION,
        profile: McpProfile::ComputerUse,
        op: McpOp::AgentControl {
            action: AgentControlAction::RequestControl,
            reason: Some("workstation test".to_owned()),
            limit: None,
        },
    });
    assert!(req.ok);
    assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);

    let mut coord = WorkCoordinator::new();
    coord.overlay_dirty = false;
    coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
    assert!(coord.overlay_dirty);
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .map(|h| (h.origin, h.snapshot.state)),
        Some((WorkAgentOrigin::Local, AgentState::Active))
    );

    // Run three warmup frames so egui settles both the collapsed toolbar height and the
    // CENTER_TOP anchored agent banner below it before reading button coordinates.
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
    let ctx = egui::Context::default();
    for time in [1.0, 1.05, 1.1] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let _ = coord.toolbar.show(ui.ctx(), &coord.toolbar_state);
            },
        );
        out.textures_delta.clear();
    }
    let takeover_rect = ctx
        .read_response(egui::Id::unique("agent-banner-takeover"))
        .expect("Take over button must render in WorkToolbar")
        .rect;
    let center = takeover_rect.center();
    for events in [
        vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    ] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(1.1),
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let _ = coord.toolbar.show(ui.ctx(), &coord.toolbar_state);
            },
        );
        out.textures_delta.clear();
    }

    assert_eq!(
        coord.take_agent_action(),
        Some(WorkAgentAction {
            action: AgentBannerAction::TakeOver,
            target: WorkAgentActionTarget::All,
        })
    );
    let _ = bridge.trigger_panic_kill_switch();
    coord.release_local_input_for_agent_takeover();
    coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .map(|h| (h.origin, h.snapshot.state)),
        Some((WorkAgentOrigin::Local, AgentState::Killed))
    );
}

#[test]
fn work_panic_chord_ctrl_alt_esc_triggers_local_kill_switch_and_is_not_forwarded_remotely() {
    use nightjar_core::http::native_api::mcp_ipc::{
        AgentControlAction, AgentGuardConfig, AgentState, IPC_PROTOCOL_VERSION, McpIpcRequest,
        McpOp, McpProfile,
    };
    use nightjar_core::work_connection::Error as WireError;
    use nightjar_core::work_video::Track;
    use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;
    use nightjar_policy::workstation::windows::{
        Incarnation, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind, SurfaceSnapshot,
        WindowId,
    };
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    let mut pc = Pc::new();
    pc.status(WorkPhase::Active, true);

    let srv = bind_loopback(&pc.identity);
    let port = srv.port();
    let remote_input_packets = Arc::new(AtomicUsize::new(0));
    let remote_input_srv = Arc::clone(&remote_input_packets);

    let th = std::thread::spawn(move || {
        let mut tr = srv
            .accept_transport("work_panic_tok", 9, Duration::from_secs(5))
            .expect("accept");
        let mut input_ch = None;
        while let Ok(raw) = tr.receive() {
            if raw.starts_with(b"RWBN") && matches!(raw.get(5), Some(5 | 6)) {
                tr.respond(|s, req, send| -> Result<(), WireError> {
                    let v = s.receive("work_panic_tok", 9, req)?;
                    let (_vid, reply) = v.video(
                        [0xE1; 16],
                        &[Track {
                            window: 11,
                            incarnation: 1,
                            base: 1,
                            x: 0,
                            y: 0,
                            width: 1280,
                            height: 720,
                            scale_pct: 100,
                            video_width: 1280,
                            video_height: 720,
                            format: 0x0100,
                            colorspace: 1,
                            hdr: false,
                            packing: 0,
                            full_range: false,
                        }],
                        &[],
                        None,
                    )?;
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(())
                })
                .expect("accept video");
            } else if raw.starts_with(b"RWBN") && raw.get(5) == Some(&4) {
                tr.respond(|s, req, send| -> Result<(), WireError> {
                    let v = s.receive("work_panic_tok", 9, req)?;
                    let (ch, reply) = v.input([0xE2; 16])?;
                    input_ch = Some(ch);
                    if !send(&reply) {
                        return Err(WireError::Unavailable);
                    }
                    Ok(())
                })
                .expect("accept input");
            } else if raw.starts_with(b"RWBN") {
                let _ = tr.respond(|s, req, _send| -> Result<(), WireError> {
                    let _ = s.receive("work_panic_tok", 9, req)?;
                    Err(WireError::Denied)
                });
            } else if let Some(ch) = input_ch.as_mut()
                && ch.open(&raw).is_ok()
            {
                remote_input_srv.fetch_add(1, Ordering::SeqCst);
            }
        }
        tr.close();
    });

    pc.ticket(
        1,
        SessionAction::Start {},
        control_ticket("work_panic_tok", 9, "desktop", port),
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        if pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_host_video_tracks() && !rt.pending_video_negotiation())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let surface = Surface {
        key: SurfaceKey::new(WindowId::new(11), Incarnation::new(1)),
        kind: SurfaceKind::Application,
        parent: None,
        modal: false,
        bounds: Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        scale_pct: 100,
    };
    let sdl_window_id = 42u32;
    {
        let rt = pc.coord.runtime.as_mut().unwrap();
        let mut noop_sink = nightjar_desktop_media::workstation::video::NoopVideoSink::default();
        let _ = rt.reconcile_snapshot(
            SurfaceSnapshot {
                stamp: rt.stamp(),
                revision: 2,
                surfaces: vec![surface],
                focused: Some(surface.key),
            },
            &mut noop_sink,
        );
        let handle = rt
            .windows_mut()
            .register_headless_surface_for_test(&surface, true);
        rt.windows_mut()
            .backend_mut()
            .register_headless_sdl_window_id_for_test(sdl_window_id, handle);
        rt.accept_surface_frame(SurfaceFrame {
            stamp: rt.stamp(),
            surface: surface.key,
            revision: 2,
            snapshot_revision: 2,
        })
        .unwrap();
        rt.handle_window_focus(surface.key);
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let _ = pc.coord.poll_runtime();
        if pc
            .coord
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.has_input_route())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pc.coord.runtime.as_ref().unwrap().has_input_route());

    // Activate local MCP bridge agent session and sync its HUD into WorkCoordinator.
    let wake: crate::hosts::Waker = Arc::new(|| {});
    let bridge = crate::mcp_bridge::McpBridge::new_for_test(
        AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            panic_hotkey: "Ctrl+Alt+Esc".to_owned(),
            ..AgentGuardConfig::default()
        },
        wake,
    );
    let req = bridge.dispatch_ipc_for_test(McpIpcRequest {
        id: 1,
        version: IPC_PROTOCOL_VERSION,
        profile: McpProfile::ComputerUse,
        op: McpOp::AgentControl {
            action: AgentControlAction::RequestControl,
            reason: Some("work panic hotkey test".to_owned()),
            limit: None,
        },
    });
    assert!(req.ok);
    assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);
    pc.coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));

    let make_key = |scancode: SDL_Scancode, mods: SDL_Keymod, down: bool| -> SDL_Event {
        // SAFETY: `SDL_Event` is a plain C union; zero-initializing and filling `key` is sound.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.key.r#type = if down {
            SDL_EVENT_KEY_DOWN
        } else {
            SDL_EVENT_KEY_UP
        };
        ev.key.windowID = SDL_WindowID(sdl_window_id);
        ev.key.scancode = scancode;
        ev.key.r#mod = mods;
        ev.key.down = down;
        ev.key.repeat = false;
        ev
    };

    // Baseline 1: a normal keystroke (`A` down+up) reaches the remote workstation over TLS.
    let a_down = make_key(SDL_SCANCODE_A, SDL_KMOD_NONE, true);
    let a_up = make_key(SDL_SCANCODE_A, SDL_KMOD_NONE, false);
    assert!(pc.coord.handle_sdl_event(&a_down));
    assert!(pc.coord.handle_sdl_event(&a_up));
    let wait_a = Instant::now() + Duration::from_secs(3);
    while Instant::now() < wait_a && remote_input_packets.load(Ordering::SeqCst) < 2 {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        remote_input_packets.load(Ordering::SeqCst),
        2,
        "normal key press+release must forward to the remote workstation"
    );

    // Baseline 2: ordinary `Ctrl+C` (`LCTRL` down -> `C` down -> `C` up -> `LCTRL` up) flushes
    // the buffered panic-prefix modifier and forwards all 4 key packets in order!
    let ctrl_down = make_key(SDL_SCANCODE_LCTRL, SDL_KMOD_LCTRL, true);
    let c_down = make_key(SDL_SCANCODE_C, SDL_KMOD_LCTRL, true);
    let c_up = make_key(SDL_SCANCODE_C, SDL_KMOD_LCTRL, false);
    let ctrl_up = make_key(SDL_SCANCODE_LCTRL, SDL_KMOD_NONE, false);
    assert!(pc.coord.handle_sdl_event(&ctrl_down));
    assert!(pc.coord.handle_sdl_event(&c_down));
    assert!(pc.coord.handle_sdl_event(&c_up));
    assert!(pc.coord.handle_sdl_event(&ctrl_up));
    let wait_c = Instant::now() + Duration::from_secs(3);
    while Instant::now() < wait_c && remote_input_packets.load(Ordering::SeqCst) < 6 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let baseline_packets = remote_input_packets.load(Ordering::SeqCst);
    assert_eq!(
        baseline_packets, 6,
        "ordinary Ctrl+C must flush deferred Ctrl and forward all 4 key packets"
    );

    // Complete physical `Ctrl+Alt+Esc` key sequence on the Work surface window:
    // `LCTRL` down -> `LALT` down -> `ESCAPE` down -> `ESCAPE` up -> `LALT` up -> `LCTRL` up.
    // MUST be consumed locally with ZERO remote packets (not even Ctrl or Alt), trigger
    // `AgentBannerAction::TakeOver`, and release local Work input!
    let ctrl_alt = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0);
    let panic_ctrl_down = make_key(SDL_SCANCODE_LCTRL, SDL_KMOD_LCTRL, true);
    let panic_alt_down = make_key(SDL_SCANCODE_LALT, ctrl_alt, true);
    let panic_down = make_key(SDL_SCANCODE_ESCAPE, ctrl_alt, true);
    let panic_up = make_key(SDL_SCANCODE_ESCAPE, ctrl_alt, false);
    let panic_alt_up = make_key(SDL_SCANCODE_LALT, SDL_KMOD_LCTRL, false);
    let panic_ctrl_up = make_key(SDL_SCANCODE_LCTRL, SDL_KMOD_NONE, false);
    assert!(pc.coord.handle_sdl_event(&panic_ctrl_down));
    assert!(pc.coord.handle_sdl_event(&panic_alt_down));
    assert!(
        pc.coord.handle_sdl_event(&panic_down),
        "Ctrl+Alt+Esc must be consumed locally in Work"
    );
    assert_eq!(
        pc.coord.take_agent_action(),
        Some(WorkAgentAction {
            action: AgentBannerAction::TakeOver,
            target: WorkAgentActionTarget::All,
        }),
        "Ctrl+Alt+Esc must emit global AgentBannerAction::TakeOver for local + remote kill switches"
    );
    let _ = bridge.trigger_panic_kill_switch();
    pc.coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
    assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);
    assert!(
        pc.coord
            .runtime
            .as_ref()
            .unwrap()
            .media_input()
            .is_released_locally(),
        "Ctrl+Alt+Esc must immediately release local Work input"
    );
    // Trailing Escape/Alt/Ctrl key-ups must also be suppressed locally without forwarding!
    let _ = pc.coord.handle_sdl_event(&panic_up);
    let _ = pc.coord.handle_sdl_event(&panic_alt_up);
    let _ = pc.coord.handle_sdl_event(&panic_ctrl_up);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        remote_input_packets.load(Ordering::SeqCst),
        baseline_packets,
        "complete physical Ctrl+Alt+Esc down/up sequence must emit ZERO remote workstation input packets"
    );

    // Custom configured `takeover_hotkey` matcher works alongside the hardwired default chord.
    let custom_hud = nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot {
        enabled: true,
        active: true,
        paused: false,
        state: AgentState::Active,
        takeover_hotkey: "Ctrl+Shift+F12".to_owned(),
        cooldown_remaining_ms: 0,
        recent_actions: Vec::new(),
    };
    let ctrl_shift = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LSHIFT.0);
    assert!(is_work_agent_panic_chord(
        SDL_SCANCODE_F12,
        ctrl_shift,
        Some(&custom_hud)
    ));
    assert!(!is_work_agent_panic_chord(
        SDL_SCANCODE_F12,
        SDL_KMOD_NONE,
        Some(&custom_hud)
    ));
    assert!(is_work_agent_panic_chord(
        SDL_SCANCODE_ESCAPE,
        ctrl_alt,
        Some(&custom_hud)
    ));

    pc.coord.shutdown();
    th.join().unwrap();
}

#[test]
fn remote_agent_hud_merges_priorities_rejects_stale_replies_and_surfaces_errors() {
    use nightjar_core::http::native_api::mcp_ipc::{AgentHudSnapshot, AgentState};
    use nightjar_core::http::native_api::workstation_agent::{
        WorkstationAgentAction, WorkstationAgentAuditRow, WorkstationAgentState,
        WorkstationAgentStatus,
    };
    use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;

    let hud_of = |state: AgentState, ts: u64| AgentHudSnapshot {
        enabled: state != AgentState::Disabled,
        active: state == AgentState::Active,
        paused: state == AgentState::HumanPaused,
        state,
        takeover_hotkey: "Ctrl+Alt+Esc".to_owned(),
        cooldown_remaining_ms: 0,
        recent_actions: vec![nightjar_core::http::native_api::mcp_ipc::AgentActionEntry {
            timestamp_ms: ts,
            tool: "mouse_action".to_owned(),
            summary: "click".to_owned(),
            outcome: nightjar_core::http::native_api::mcp_ipc::AgentActionOutcome::Allowed,
        }],
    };

    // Priority ordering: Killed > AwaitingApproval > Active > HumanPaused > Idle > Disabled,
    // preserving exact origin provenance on the winning projection.
    let local_idle = hud_of(AgentState::Idle, 100);
    let remote_active = hud_of(AgentState::Active, 200);
    let merged = merge_agent_hud(Some(&local_idle), Some(&remote_active)).unwrap();
    assert_eq!(merged.origin, WorkAgentOrigin::Remote);
    assert_eq!(merged.snapshot.state, AgentState::Active);

    let local_killed = hud_of(AgentState::Killed, 50);
    let merged = merge_agent_hud(Some(&local_killed), Some(&remote_active)).unwrap();
    assert_eq!(merged.origin, WorkAgentOrigin::Local);
    assert_eq!(merged.snapshot.state, AgentState::Killed);

    let remote_awaiting = hud_of(AgentState::AwaitingApproval, 300);
    let merged = merge_agent_hud(Some(&remote_active), Some(&remote_awaiting)).unwrap();
    assert_eq!(merged.origin, WorkAgentOrigin::Remote);
    assert_eq!(merged.snapshot.state, AgentState::AwaitingApproval);

    // Coordinator capability gating + reply projection + stale sequence filtering + error feedback.
    let (mut hosts, host_id, _identity) = setup_host(true);
    assert!(
        !hosts.offers_workstation_agent(host_id),
        "workstation_agent must be off until advertised in capabilities"
    );

    // Enable workstation_agent capability on the host.
    let caps_with_agent: NativeCapabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"WorkPC","version":"8","unique_id":"work-pc-1"},"features":["workstation.control.v1","workstation_agent"],"permissions":{"list":true,"view":true,"launch":true,"host_control":true}}"#,
    )
    .unwrap();
    let updated_caps = hosts.list[0]
        .info
        .as_ref()
        .unwrap()
        .capabilities
        .with_native(&caps_with_agent);
    hosts.list[0].info.as_mut().unwrap().capabilities = updated_caps;
    hosts.list[0].native.capabilities = Some(caps_with_agent);
    assert!(hosts.offers_workstation_agent(host_id));

    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();
    coord.active_identity = Some(AttachmentIdentity::from_ticket(
        host_id,
        1,
        &AttachmentTicket {
            attachment_token: "tok".into(),
            generation: 7,
            role: WireRole::Control,
            scope: "desktop".into(),
            work_alpn: WORK_ALPN.into(),
            work_port: 47991,
            resume_binding: None,
        },
    ));

    // Apply authoritative remote awaiting-approval status.
    let awaiting_status = WorkstationAgentStatus {
        available: true,
        state: WorkstationAgentState::AwaitingApproval,
        active: false,
        paused: false,
        awaiting_approval: true,
        killed: false,
        control_session_id: Some("spectator-1".into()),
        pending_request_id: Some("req-1".into()),
        agent_name: Some("MCP Computer Use".into()),
        reason: Some("Inspect IDE".into()),
        actions_per_sec: 0,
        max_actions_per_sec: 10,
        panic_hotkey: "Ctrl+Shift+F12".into(),
        panic_hotkey_registered: true,
        spectator_isolated: true,
        cooldown_remaining_ms: 0,
        audit_tail: vec![WorkstationAgentAuditRow {
            timestamp_ms: 1000,
            tool: "agent_control".into(),
            outcome: "allowed".into(),
            summary: "awaiting approval: Inspect IDE".into(),
        }],
    };
    assert!(coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 2,
            action: None,
            request_id: None,
            result: Ok(awaiting_status.clone()),
        },
        &mut launcher,
    ));
    assert!(coord.has_active_remote_agent());
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .unwrap()
            .snapshot
            .state,
        AgentState::AwaitingApproval
    );
    assert_eq!(
        coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
        WorkAgentOrigin::Remote
    );
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .unwrap()
            .snapshot
            .takeover_hotkey,
        "Ctrl+Shift+F12"
    );

    // Wrong host ID is rejected cleanly.
    assert!(!coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id: host_id + 99,
            seq: 3,
            action: None,
            request_id: None,
            result: Ok(WorkstationAgentStatus::unavailable()),
        },
        &mut launcher,
    ));
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .unwrap()
            .snapshot
            .state,
        AgentState::AwaitingApproval
    );

    // Action error surfaces visible toolbar feedback and preserves existing HUD state.
    coord.remote_agent_min_seq = 5;
    assert!(coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 5,
            action: Some(WorkstationAgentAction::Approve),
            request_id: Some("req-1".into()),
            result: Err("Turn on Host control for this device.".into()),
        },
        &mut launcher,
    ));
    assert_eq!(
        coord.toolbar_state.agent_feedback,
        Some(("Turn on Host control for this device.".into(), true))
    );

    // Stale poll reply below remote_agent_min_seq is ignored.
    assert!(!coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 4,
            action: None,
            request_id: None,
            result: Ok(WorkstationAgentStatus::unavailable()),
        },
        &mut launcher,
    ));

    // Successful remote Takeover updates toolbar HUD to Killed and clears prior error feedback.
    let killed_status = WorkstationAgentStatus {
        state: WorkstationAgentState::Killed,
        awaiting_approval: false,
        killed: true,
        pending_request_id: None,
        ..awaiting_status
    };
    assert!(coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 6,
            action: Some(WorkstationAgentAction::Takeover),
            request_id: None,
            result: Ok(killed_status),
        },
        &mut launcher,
    ));
    assert_eq!(
        coord
            .toolbar_state
            .agent_hud
            .as_ref()
            .unwrap()
            .snapshot
            .state,
        AgentState::Killed
    );
    assert!(coord.toolbar_state.agent_feedback.is_none());

    // ToggleFeed never dispatches a remote POST.
    assert!(!coord.dispatch_remote_agent_action(AgentBannerAction::ToggleFeed, &hosts));

    // Attachment invalidation clears remote agent state cleanly.
    coord.invalidate_active_attachment();
    assert!(!coord.has_active_remote_agent());
    assert!(coord.toolbar_state.agent_hud.is_none());
    assert!(coord.toolbar_state.agent_feedback.is_none());
}

#[test]
fn remote_agent_seq_tracking_feedback_expiry_and_dual_custom_hotkeys() {
    use nightjar_core::http::native_api::mcp_ipc::{AgentHudSnapshot, AgentState};
    use nightjar_core::http::native_api::workstation_agent::{
        WorkstationAgentAction, WorkstationAgentStatus,
    };

    let (hosts, host_id, _identity) = setup_host(true);
    let mut coord = WorkCoordinator::new();
    let mut launcher = test_launcher();
    coord.active_identity = Some(AttachmentIdentity::from_ticket(
        host_id,
        1,
        &AttachmentTicket {
            attachment_token: "tok".into(),
            generation: 7,
            role: WireRole::Control,
            scope: "desktop".into(),
            work_alpn: WORK_ALPN.into(),
            work_port: 47991,
            resume_binding: None,
        },
    ));

    // Action #6 (Takeover) supersedes Action #5 (Pause): late reply #5 must NOT clear
    // `remote_agent_action_seq = Some(6)` so no GET poll can race ahead of Action #6.
    coord.remote_agent_seq = 6;
    coord.remote_agent_min_seq = 6;
    coord.remote_agent_action_seq = Some(6);
    assert!(!coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 5,
            action: Some(WorkstationAgentAction::Pause),
            request_id: None,
            result: Ok(WorkstationAgentStatus::unavailable()),
        },
        &mut launcher,
    ));
    assert_eq!(
        coord.remote_agent_action_seq,
        Some(6),
        "stale earlier action reply must never clear a newer in-flight action sequence"
    );

    // Matching reply #6 clears `remote_agent_action_seq`.
    assert!(coord.apply_remote_agent_reply(
        WorkstationAgentReply {
            host_id,
            seq: 6,
            action: Some(WorkstationAgentAction::Takeover),
            request_id: None,
            result: Err("Host control disabled".into()),
        },
        &mut launcher,
    ));
    assert_eq!(coord.remote_agent_action_seq, None);
    assert_eq!(
        coord.toolbar_state.agent_feedback,
        Some(("Host control disabled".into(), true))
    );

    // Error feedback expires once REMOTE_AGENT_ERROR_FEEDBACK_TTL elapses (never stuck forever).
    coord.remote_agent_feedback = Some((
        "Host control disabled".into(),
        true,
        Instant::now() - REMOTE_AGENT_ERROR_FEEDBACK_TTL - Duration::from_secs(1),
    ));
    assert!(coord.poll_remote_agent(&mut launcher, &hosts));
    assert!(coord.remote_agent_feedback.is_none());
    assert!(coord.toolbar_state.agent_feedback.is_none());

    // Losing Feature::WorkstationAgent clears any live error feedback too.
    coord.remote_agent_feedback = Some(("Stale error".into(), true, Instant::now()));
    coord.refresh_toolbar_agent_projection();
    assert!(coord.toolbar_state.agent_feedback.is_some());
    assert!(coord.poll_remote_agent(&mut launcher, &hosts));
    assert!(coord.remote_agent_feedback.is_none());
    assert!(coord.toolbar_state.agent_feedback.is_none());

    // Dual local + remote custom takeover_hotkey specs: neither may mask the other.
    let local_hud = AgentHudSnapshot {
        enabled: true,
        active: true,
        paused: false,
        state: AgentState::Active,
        takeover_hotkey: "Ctrl+Shift+F12".into(),
        cooldown_remaining_ms: 0,
        recent_actions: Vec::new(),
    };
    let remote_hud = AgentHudSnapshot {
        enabled: true,
        active: false,
        paused: false,
        state: AgentState::AwaitingApproval,
        takeover_hotkey: "Super+Backspace".into(),
        cooldown_remaining_ms: 0,
        recent_actions: Vec::new(),
    };
    let both = [Some(&local_hud), Some(&remote_hud)];
    assert!(is_work_agent_panic_chord_any(
        SDL_SCANCODE_F12,
        SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LSHIFT.0),
        &both,
    ));
    assert!(is_work_agent_panic_chord_any(
        SDL_SCANCODE_BACKSPACE,
        SDL_KMOD_LGUI,
        &both,
    ));
    assert!(is_work_agent_panic_modifier_any(SDL_SCANCODE_LSHIFT, &both));
    assert!(is_work_agent_panic_modifier_any(SDL_SCANCODE_LGUI, &both));
}

#[test]
fn agent_approve_deny_reset_route_exclusively_to_displayed_origin_while_takeover_is_global() {
    use nightjar_core::http::native_api::mcp_ipc::{
        AgentControlAction, AgentGuardConfig, AgentState, IPC_PROTOCOL_VERSION, McpIpcRequest,
        McpOp, McpProfile,
    };
    use nightjar_core::http::native_api::workstation_agent::{
        WorkstationAgentAction, WorkstationAgentAuditRow, WorkstationAgentState,
        WorkstationAgentStatus,
    };
    use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;

    // Helper: construct a host advertising `workstation_agent` pointed at a closed loopback port
    // so any dispatched remote action records `remote_agent_action_seq` and fails fast locally.
    let make_agent_host = || {
        let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind ephemeral loopback port")
            .local_addr()
            .unwrap()
            .port();
        let (mut hosts, host_id, _id) = setup_host(true);
        hosts.list[0].record.https_port = closed_port;
        let caps_with_agent: NativeCapabilities = serde_json::from_str(
            r#"{"api_version":1,"host":{"name":"WorkPC","version":"8","unique_id":"work-pc-1"},"features":["workstation.control.v1","workstation_agent"],"permissions":{"list":true,"view":true,"launch":true,"host_control":true}}"#,
        )
        .unwrap();
        let updated_caps = hosts.list[0]
            .info
            .as_ref()
            .unwrap()
            .capabilities
            .with_native(&caps_with_agent);
        hosts.list[0].info.as_mut().unwrap().capabilities = updated_caps;
        hosts.list[0].native.capabilities = Some(caps_with_agent);
        (hosts, host_id)
    };

    let make_coord = |host_id: u64| {
        let mut coord = WorkCoordinator::new();
        coord.active_identity = Some(AttachmentIdentity::from_ticket(
            host_id,
            1,
            &AttachmentTicket {
                attachment_token: "tok".into(),
                generation: 7,
                role: WireRole::Control,
                scope: "desktop".into(),
                work_alpn: WORK_ALPN.into(),
                work_port: 47991,
                resume_binding: None,
            },
        ));
        coord
    };

    let make_awaiting_local_bridge = || {
        let wake: crate::hosts::Waker = Arc::new(|| {});
        let bridge = crate::mcp_bridge::McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: true,
                human_takeover_cooldown_ms: 5_000,
                ..AgentGuardConfig::default()
            },
            wake,
        );
        let req = bridge.dispatch_ipc_for_test(McpIpcRequest {
            id: 1,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::ComputerUse,
            op: McpOp::AgentControl {
                action: AgentControlAction::RequestControl,
                reason: Some("local agent request".to_owned()),
                limit: None,
            },
        });
        assert!(req.ok);
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);
        bridge
    };

    let remote_status = |state: WorkstationAgentState, ts: u64| WorkstationAgentStatus {
        available: true,
        state,
        active: state == WorkstationAgentState::Active,
        paused: state == WorkstationAgentState::Paused,
        awaiting_approval: state == WorkstationAgentState::AwaitingApproval,
        killed: state == WorkstationAgentState::Killed,
        control_session_id: Some("remote-1".into()),
        pending_request_id: (state == WorkstationAgentState::AwaitingApproval)
            .then(|| "req-42".into()),
        agent_name: Some("Host Agent".into()),
        reason: Some("remote agent request".into()),
        actions_per_sec: 0,
        max_actions_per_sec: 10,
        panic_hotkey: "Ctrl+Alt+Esc".into(),
        panic_hotkey_registered: true,
        spectator_isolated: true,
        cooldown_remaining_ms: 0,
        audit_tail: vec![WorkstationAgentAuditRow {
            timestamp_ms: ts,
            tool: "agent_control".into(),
            outcome: "allowed".into(),
            summary: "remote event".into(),
        }],
    };

    let click_toolbar_button = |coord: &mut WorkCoordinator, button_id: &'static str| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let ctx = egui::Context::default();
        for time in [1.0, 1.05, 1.1] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = coord.toolbar.show(ui.ctx(), &coord.toolbar_state);
                },
            );
            out.textures_delta.clear();
        }
        let resolved_id = match button_id {
            "agent-banner-approve"
            | "agent-banner-deny"
            | "agent-banner-reset"
            | "agent-banner-feed-toggle" => coord
                .toolbar_state
                .agent_hud
                .as_ref()
                .expect("expected agent_hud for origin-scoped button")
                .origin
                .banner_button_id(button_id),
            _ => egui::Id::unique(button_id),
        };
        let center = ctx
            .read_response(resolved_id)
            .unwrap_or_else(|| panic!("expected {button_id} button in WorkToolbar"))
            .rect
            .center();
        for events in [
            vec![
                egui::Event::PointerMoved(center),
                egui::Event::PointerButton {
                    pos: center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(1.15),
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let _ = coord.toolbar.show(ui.ctx(), &coord.toolbar_state);
                },
            );
            out.textures_delta.clear();
        }
        coord
            .take_agent_action()
            .unwrap_or_else(|| panic!("clicking {button_id} must emit a WorkAgentAction"))
    };

    // 1a. Both local AND remote await approval; remote has newer timestamp -> HUD shows Remote.
    //     Clicking Approve MUST dispatch ONLY to Remote and leave local AwaitingApproval!
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let bridge = make_awaiting_local_bridge();
        coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(remote_status(
                    WorkstationAgentState::AwaitingApproval,
                    u64::MAX - 1,
                )),
            },
            &mut launcher,
        ));
        assert_eq!(
            coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
            WorkAgentOrigin::Remote
        );

        let clicked = click_toolbar_button(&mut coord, "agent-banner-approve");
        assert_eq!(
            clicked,
            WorkAgentAction {
                action: AgentBannerAction::Approve,
                target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(clicked, Some(&bridge), &hosts);
        assert!(
            !applied_local,
            "approving visible Remote agent must NOT touch local bridge"
        );
        assert!(dispatched_remote, "visible Remote agent must be approved");
        assert_eq!(
            bridge.hud_snapshot().state,
            AgentState::AwaitingApproval,
            "local agent must stay AwaitingApproval when Remote was approved"
        );
        let reply = coord
            .remote_agent_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("remote Approve reply");
        assert_eq!(reply.action, Some(WorkstationAgentAction::Approve));
        assert_eq!(reply.request_id.as_deref(), Some("req-42"));
    }

    // 1c. Desktop refuses blind Approve when pending_request_id is absent or blank without
    //     sending any remote request, surfacing a clear stale-approval error pill.
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let mut missing_id_status =
            remote_status(WorkstationAgentState::AwaitingApproval, u64::MAX - 1);
        missing_id_status.pending_request_id = None;
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(missing_id_status),
            },
            &mut launcher,
        ));
        assert!(
            !coord.dispatch_remote_agent_action(AgentBannerAction::Approve, &hosts),
            "Desktop must refuse blind Approve when pending_request_id is absent"
        );
        assert_eq!(coord.remote_agent_action_seq, None);
        assert!(
            coord
                .toolbar_state
                .agent_feedback
                .as_ref()
                .is_some_and(|(msg, is_err)| *is_err && msg.contains("no longer pending"))
        );
        assert!(coord.remote_agent_rx.try_recv().is_err());
    }

    // 1b. Both local AND remote await approval; local has newer timestamp -> HUD shows Local.
    //     Clicking Approve MUST approve ONLY Local and dispatch ZERO remote actions!
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let bridge = make_awaiting_local_bridge();
        coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(remote_status(WorkstationAgentState::AwaitingApproval, 1)),
            },
            &mut launcher,
        ));
        assert_eq!(
            coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
            WorkAgentOrigin::Local
        );

        let clicked = click_toolbar_button(&mut coord, "agent-banner-approve");
        assert_eq!(
            clicked,
            WorkAgentAction {
                action: AgentBannerAction::Approve,
                target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Local),
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(clicked, Some(&bridge), &hosts);
        assert!(applied_local, "visible Local agent must be approved");
        assert!(
            !dispatched_remote,
            "approving visible Local agent must NOT authorize Remote agent"
        );
        assert_eq!(bridge.hud_snapshot().state, AgentState::Active);
        assert_eq!(coord.remote_agent_action_seq, None);
    }

    // 2a. Deny routes exclusively to Remote (local stays AwaitingApproval) and vice versa.
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let bridge = make_awaiting_local_bridge();
        coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(remote_status(
                    WorkstationAgentState::AwaitingApproval,
                    u64::MAX - 1,
                )),
            },
            &mut launcher,
        ));

        let clicked = click_toolbar_button(&mut coord, "agent-banner-deny");
        assert_eq!(
            clicked,
            WorkAgentAction {
                action: AgentBannerAction::Deny,
                target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(clicked, Some(&bridge), &hosts);
        assert!(!applied_local);
        assert!(dispatched_remote);
        assert_eq!(
            bridge.hud_snapshot().state,
            AgentState::AwaitingApproval,
            "denying Remote must leave local agent untouched"
        );
        let reply = coord
            .remote_agent_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("remote Deny reply");
        assert_eq!(reply.action, Some(WorkstationAgentAction::Deny));
    }

    // 2b. Reset routes exclusively to the displayed origin (both Local & Remote Killed):
    //     clicking Reset on Remote leaves Local Killed; clicking Reset on Local leaves Remote untouched.
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let bridge = make_awaiting_local_bridge();
        let _ = bridge.trigger_panic_kill_switch();
        assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);
        coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(remote_status(WorkstationAgentState::Killed, u64::MAX - 1)),
            },
            &mut launcher,
        ));
        assert_eq!(
            coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
            WorkAgentOrigin::Remote
        );

        let clicked = click_toolbar_button(&mut coord, "agent-banner-reset");
        assert_eq!(
            clicked,
            WorkAgentAction {
                action: AgentBannerAction::Reset,
                target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(clicked, Some(&bridge), &hosts);
        assert!(!applied_local);
        assert!(dispatched_remote);
        assert_eq!(
            bridge.hud_snapshot().state,
            AgentState::Killed,
            "resetting visible Remote agent must NOT reset local killed agent"
        );
        let reply = coord
            .remote_agent_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("remote Reset reply");
        assert_eq!(reply.action, Some(WorkstationAgentAction::Reset));

        // Now flip HUD to show Local Killed (remote timestamp older): Reset touches ONLY Local.
        coord.remote_agent_action_seq = None;
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 10,
                action: None,
                request_id: None,
                result: Ok(remote_status(WorkstationAgentState::Killed, 1)),
            },
            &mut launcher,
        ));
        assert_eq!(
            coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
            WorkAgentOrigin::Local
        );
        let clicked_local = click_toolbar_button(&mut coord, "agent-banner-reset");
        assert_eq!(
            clicked_local,
            WorkAgentAction {
                action: AgentBannerAction::Reset,
                target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Local),
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(clicked_local, Some(&bridge), &hosts);
        assert!(applied_local);
        assert!(!dispatched_remote);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);
        assert_eq!(coord.remote_agent_action_seq, None);
    }

    // 2c. Fail-closed defense: EVERY non-emergency action (Approve/Deny/Reset/ToggleFeed) with
    //     Target::All must be rejected BEFORE any side effects (no local input teardown, no HUD
    //     sync mutation, no remote dispatch).
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let bridge = make_awaiting_local_bridge();
        for forbidden in [
            AgentBannerAction::Approve,
            AgentBannerAction::Deny,
            AgentBannerAction::Reset,
            AgentBannerAction::ToggleFeed,
        ] {
            coord.overlay_dirty = false;
            coord.toolbar_state.agent_hud = None;
            let res = coord.apply_agent_action(
                WorkAgentAction {
                    action: forbidden,
                    target: WorkAgentActionTarget::All,
                },
                Some(&bridge),
                &hosts,
            );
            assert_eq!(
                res,
                (false, false),
                "{forbidden:?} with Target::All must fail closed"
            );
            assert!(
                !coord.overlay_dirty,
                "{forbidden:?} with Target::All must not trigger input-release side effects"
            );
            assert!(
                coord.toolbar_state.agent_hud.is_none(),
                "{forbidden:?} with Target::All must not mutate local HUD state"
            );
            assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);
            assert_eq!(coord.remote_agent_action_seq, None);
        }
    }

    // 3. Emergency Pause & TakeOver remain GLOBAL across BOTH local and remote agents!
    {
        let (hosts, host_id) = make_agent_host();
        let mut coord = make_coord(host_id);
        let mut launcher = test_launcher();
        let bridge = make_awaiting_local_bridge();
        assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);
        coord.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        assert!(coord.apply_remote_agent_reply(
            WorkstationAgentReply {
                host_id,
                seq: 1,
                action: None,
                request_id: None,
                result: Ok(remote_status(WorkstationAgentState::Active, u64::MAX - 1)),
            },
            &mut launcher,
        ));
        assert_eq!(
            coord.toolbar_state.agent_hud.as_ref().unwrap().origin,
            WorkAgentOrigin::Remote
        );

        // Clicking Pause pauses BOTH local and remote even though HUD displays Remote.
        let pause = click_toolbar_button(&mut coord, "agent-banner-pause");
        assert_eq!(
            pause,
            WorkAgentAction {
                action: AgentBannerAction::PauseAgent,
                target: WorkAgentActionTarget::All,
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(pause, Some(&bridge), &hosts);
        assert!(applied_local);
        assert!(dispatched_remote);
        assert_eq!(bridge.hud_snapshot().state, AgentState::HumanPaused);
        let reply = coord
            .remote_agent_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("remote Pause reply");
        assert_eq!(reply.action, Some(WorkstationAgentAction::Pause));

        // Clicking Take over kills BOTH local and remote even though HUD displays Remote.
        let takeover = click_toolbar_button(&mut coord, "agent-banner-takeover");
        assert_eq!(
            takeover,
            WorkAgentAction {
                action: AgentBannerAction::TakeOver,
                target: WorkAgentActionTarget::All,
            }
        );
        let (applied_local, dispatched_remote) =
            coord.apply_agent_action(takeover, Some(&bridge), &hosts);
        assert!(applied_local);
        assert!(dispatched_remote);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);
        let reply = coord
            .remote_agent_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("remote Takeover reply");
        assert_eq!(reply.action, Some(WorkstationAgentAction::Takeover));
    }
}

#[test]
fn zero_generation_idle_status_tears_down_live_runtime_and_clears_cached_displays() {
    use nightjar_core::http::native_api::workstation::WorkDisplay;
    for ready in [true, false] {
        let mut pc = Pc::new();

        pc.status(WorkPhase::Active, true);

        let mut srv = PassiveLoopbackServer::spawn(&pc.identity, "idle_teardown_tok", 7);
        let port = srv.port();
        pc.ticket(
            1,
            SessionAction::Start {},
            control_ticket("idle_teardown_tok", 7, "desktop", port),
        );
        assert!(
            pc.coord.runtime.is_some(),
            "runtime must start before reset"
        );
        srv.wait_accepted();

        // Cache a live Displays snapshot for generation 7.
        pc.event(WorkstationEvent::Displays(Ok(Displays {
            revision: 3,
            generation: 7,
            request_id: 2,
            displays: vec![WorkDisplay {
                id: 1,
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
                scale_pct: 100,
                orientation: WorkOrientation::Landscape,
                primary: true,
            }],
        })));
        assert_eq!(pc.work().unwrap().displays.len(), 1);

        // Host restarts/resets its provider and reports zero-generation Ended (-> Idle).
        let mut reset_status = work_status(WorkPhase::Ended, ready);
        reset_status.generation = 0;
        reset_status.revision = 0;
        reset_status.controller = None;
        reset_status.viewers.clear();
        reset_status.displays = 0;
        reset_status.telemetry = None;
        pc.event(WorkstationEvent::Status(Ok(reset_status)));

        assert!(
            pc.coord.runtime.is_none(),
            "zero-generation Idle status (ready={ready}) must tear down live runtime"
        );
        let entry = &pc.coord.hosts[&pc.id];
        assert!(entry.ticket.is_none());
        assert!(entry.extras.local_role.is_none());
        assert!(entry.extras.ticket_scope.is_none());
        assert!(entry.extras.displays.is_none());
        let work = pc.hosts.work(pc.id).unwrap();
        assert_eq!(work.phase, WorkSessionPhase::Idle);
        assert!(work.displays.is_empty());
        assert_eq!(work.readiness.ready, ready);
        pc.coord.shutdown();
    }
}

/// The clipboard calls that a coordinator without a session still makes.
#[test]
fn clearing_the_clipboard_goes_on_after_work_was_left() {
    use std::sync::Mutex;
    #[derive(Default)]
    struct Calls {
        retries: u32,
        updates: u32,
    }
    struct Left(Arc<Mutex<Calls>>);
    impl WorkClipboardBackend for Left {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn set_text(&mut self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn retry_clear(&mut self, _: Instant) {
            self.0.lock().unwrap().retries += 1;
        }
        fn note_external_clipboard_update(&mut self) {
            self.0.lock().unwrap().updates += 1;
        }
    }
    let calls = Arc::new(Mutex::new(Calls::default()));
    let mut coord = WorkCoordinator::new();
    coord.clipboard_backend = Box::new(Left(Arc::clone(&calls)));
    let _ = coord.poll_runtime_media_step();
    assert_eq!(
        calls.lock().unwrap().retries,
        0,
        "sound and picture don't wait"
    );
    let _ = coord.poll_runtime();
    assert_eq!(calls.lock().unwrap().retries, 1);

    // SAFETY: `SDL_Event` is a plain C union; zero-initializing and setting `r#type` is sound.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = SDL_EVENT_CLIPBOARD_UPDATE.0;
    assert!(!coord.handle_sdl_event(&event));
    assert_eq!(calls.lock().unwrap().updates, 1);
}

/// A form of 624x441 points in a window of its own, on a screen that needs no display.
#[cfg(not(target_vendor = "apple"))] // There SDL starts its video on the process's main thread only.
struct Form {
    coord: WorkCoordinator,
    window: SDL_WindowID,
}

#[cfg(not(target_vendor = "apple"))]
impl Form {
    const FIRST_FIELD: egui::Pos2 = egui::pos2(300.0, 46.0);

    fn new(presentation: PresentationMode) -> Self {
        use nightjar_policy::workstation::windows::{
            Incarnation, Rect, Surface, SurfaceFrame, SurfaceKind, SurfaceSnapshot, WindowId,
        };
        let pc = HostRecord {
            unique_id: "pc-form".into(),
            address: "127.0.0.1".into(),
            http_port: 47989,
            https_port: 47984,
            server_certificate: Some(test_host_identity().certificate_pem().to_owned()),
            ..Default::default()
        };
        let mut rt = WorkSessionRuntime::open_from_ticket(
            1,
            control_ticket("form", 7, "desktop", 47991),
            &pc,
            &test_host_identity(),
            SdlWindowBackend::new(),
        )
        .unwrap();
        let form = Surface {
            key: SurfaceKey::new(WindowId::new(10), Incarnation::new(1)),
            kind: SurfaceKind::Application,
            parent: None,
            modal: false,
            bounds: Rect {
                x: 100,
                y: 100,
                width: 624,
                height: 441,
            },
            scale_pct: 100,
        };
        let mut coord = WorkCoordinator::new();
        rt.reconcile_snapshot(
            SurfaceSnapshot {
                stamp: rt.stamp(),
                revision: 1,
                surfaces: vec![form],
                focused: Some(form.key),
            },
            &mut coord.video_sink,
        )
        .unwrap();
        rt.accept_surface_frame(SurfaceFrame {
            stamp: rt.stamp(),
            surface: form.key,
            revision: 1,
            snapshot_revision: 1,
        })
        .unwrap();
        rt.handle_window_focus(form.key);
        let handle = rt.windows().handle_for(form.key).unwrap();
        let window = rt.windows().backend().raw_window(handle).unwrap();
        // SAFETY: a live window of this test, on its thread.
        let window = unsafe { SDL_GetWindowID(window) };
        coord.active_identity = Some(AttachmentIdentity {
            host_id: 1,
            attachment_epoch: 1,
            generation: 7,
            role: WorkRole::Control,
            token_digest: [0x11; 32],
        });
        coord.runtime = Some(rt);
        coord.toolbar_state.presentation = presentation;
        let mut form = Self { coord, window };
        form.draw();
        form
    }

    fn draw(&mut self) {
        for _ in 0..3 {
            assert_eq!(self.coord.render_surfaces(), 1);
        }
    }

    fn mouse(&mut self, kind: SDL_EventType, at: egui::Pos2) {
        self.mouse_again(kind, at, 1);
    }

    /// `clicks`: how many presses came at this place in quick succession, as SDL counts them.
    fn mouse_again(&mut self, kind: SDL_EventType, at: egui::Pos2, clicks: u8) {
        // SAFETY: `SDL_Event` is a plain C union; zeroed, with the member of `kind` filled in.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        if kind == SDL_EVENT_MOUSE_MOTION {
            event.motion.r#type = kind;
            event.motion.windowID = self.window;
            (event.motion.x, event.motion.y) = (at.x, at.y);
        } else {
            event.button.r#type = kind;
            event.button.windowID = self.window;
            event.button.button = SDL_BUTTON_LEFT as u8;
            event.button.down = kind == SDL_EVENT_MOUSE_BUTTON_DOWN;
            event.button.clicks = clicks;
            (event.button.x, event.button.y) = (at.x, at.y);
        }
        assert!(self.coord.handle_sdl_event(&event));
    }

    /// Releases the input when the toolbar was asked to, as the next round of the app does.
    fn released(&mut self) -> bool {
        let asked = std::mem::take(&mut self.coord.pending_toolbar_intents);
        let rt = self.coord.runtime.as_mut().unwrap();
        for (_, intent) in asked {
            assert_eq!(intent, WorkIntent::ReleaseInput);
            let _ = rt.handle_release_input(&mut self.coord.video_sink);
        }
        rt.media_input().is_released_locally()
    }

    fn key(&mut self, scancode: SDL_Scancode, mods: SDL_Keymod, down: bool) {
        // SAFETY: as in `mouse`.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.key.r#type = if down {
            SDL_EVENT_KEY_DOWN
        } else {
            SDL_EVENT_KEY_UP
        };
        event.key.windowID = self.window;
        event.key.scancode = scancode;
        // SAFETY: only names the key in the layout of this device.
        event.key.key = unsafe { SDL_GetKeyFromScancode(scancode, mods, false) };
        event.key.r#mod = mods;
        event.key.down = down;
        assert!(self.coord.handle_sdl_event(&event));
    }

    fn focus_gained(&mut self) {
        // SAFETY: as in `mouse`.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.window.r#type = SDL_EVENT_WINDOW_FOCUS_GAINED;
        event.window.windowID = self.window;
        assert!(self.coord.handle_sdl_event(&event));
    }

    fn pen_down(&mut self, at: egui::Pos2) {
        // SAFETY: as in `mouse`.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        event.ptouch.windowID = self.window;
        event.ptouch.which = SDL_PenID(7);
        event.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        (event.ptouch.x, event.ptouch.y) = (at.x, at.y);
        event.ptouch.down = true;
        assert!(self.coord.handle_sdl_event(&event));
        event.ptouch.r#type = SDL_EVENT_PEN_UP;
        event.ptouch.down = false;
        assert!(self.coord.handle_sdl_event(&event));
        self.draw();
    }

    /// Whether the program has a key or button down.
    fn program_holds(&self) -> bool {
        let rt = self.coord.runtime.as_ref().unwrap();
        !rt.controller().held_inputs().is_empty()
    }

    /// Presses and lifts at `at`. Answers whether the program got both.
    fn click(&mut self, at: egui::Pos2) -> bool {
        self.mouse(SDL_EVENT_MOUSE_MOTION, at);
        self.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, at);
        let pressed = self.program_holds();
        self.mouse(SDL_EVENT_MOUSE_BUTTON_UP, at);
        assert!(!self.program_holds(), "the button comes up again");
        self.draw();
        pressed
    }

    fn type_a(&mut self) -> bool {
        self.key(SDL_SCANCODE_A, SDL_KMOD_NONE, true);
        let pressed = self.program_holds();
        self.key(SDL_SCANCODE_A, SDL_KMOD_NONE, false);
        self.draw();
        pressed
    }

    fn place(&self, id: &str) -> egui::Pos2 {
        let gui = self.coord.toolbar_gui.as_ref().unwrap();
        let drawn = gui.ctx.read_response(egui::Id::unique(id));
        drawn.unwrap_or_else(|| panic!("no {id}")).rect.center()
    }
}

#[cfg(not(target_vendor = "apple"))]
fn on_a_dummy_screen(test: impl FnOnce()) {
    use nightjar_desktop_media::sdl;
    let _guard = sdl::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: SDL's video starts and ends here, on one thread.
    unsafe {
        assert!(SDL_SetHintWithPriority(
            SDL_HINT_VIDEO_DRIVER,
            c"dummy".as_ptr(),
            SDL_HINT_OVERRIDE
        ));
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO), "{}", sdl::error());
        test();
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
    }
}

/// The toolbar lay over the first field of a small window and its title bar, and took their clicks.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn a_click_at_the_first_field_of_a_small_window_goes_to_the_program() {
    use nightjar_desktop_ui::ui::work::toolbar::{TOOLBAR_RELEASE_INPUT_ID, TOOLBAR_REVEAL_ID};
    on_a_dummy_screen(|| {
        let mut form = Form::new(PresentationMode::AppWindows);
        assert!(form.click(Form::FIRST_FIELD));
        assert!(form.click(egui::pos2(60.0, 6.0)), "the title bar");
        assert!(form.click(egui::pos2(612.0, 6.0)), "its close button");
        assert!(form.coord.pending_toolbar_intents.is_empty());

        // The arrow opens the toolbar. The keys stay with the program.
        let arrow = form.place(TOOLBAR_REVEAL_ID);
        assert!(!form.click(arrow));
        let release = form.place(TOOLBAR_RELEASE_INPUT_ID);
        assert!(form.type_a());
        assert!(!form.click(release));
        assert!(matches!(
            form.coord.pending_toolbar_intents.as_slice(),
            [(_, WorkIntent::ReleaseInput)]
        ));

        // A press in the program puts it away at once, also where it lay.
        assert!(!form.click(arrow));
        assert!(form.click(egui::pos2(300.0, 300.0)));
        assert!(form.click(Form::FIRST_FIELD));
        assert!(form.click(release));

        // What went down in the program comes up there, also on the arrow.
        form.mouse(SDL_EVENT_MOUSE_MOTION, Form::FIRST_FIELD);
        form.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, Form::FIRST_FIELD);
        form.mouse(SDL_EVENT_MOUSE_MOTION, arrow);
        form.draw();
        form.mouse(SDL_EVENT_MOUSE_BUTTON_UP, arrow);
        assert!(!form.program_holds());
        form.draw();
        assert!(form.click(Form::FIRST_FIELD));

        // A finger is on the arrow and then at once on the field, with no picture in between.
        form.mouse(SDL_EVENT_MOUSE_MOTION, arrow);
        form.draw();
        assert!(form.click(Form::FIRST_FIELD));

        // So does a pen in the program.
        assert!(!form.click(arrow));
        assert!(form.coord.toolbar.hit_test_point(release));
        form.pen_down(egui::pos2(300.0, 300.0));
        assert!(!form.coord.toolbar.hit_test_point(release));
        form.coord.shutdown();
    });
}

/// The arrow reaches higher than the toolbar it opens. The second press there closed it again.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn a_double_click_on_the_arrow_of_a_single_window_leaves_the_toolbar_open() {
    use nightjar_desktop_ui::ui::work::toolbar::{TOOLBAR_RELEASE_INPUT_ID, TOOLBAR_REVEAL_ID};
    on_a_dummy_screen(|| {
        let mut form = Form::new(PresentationMode::AppWindows);

        // At the very top of the arrow, above the open toolbar.
        let arrow = egui::pos2(form.place(TOOLBAR_REVEAL_ID).x, 2.0);
        assert!(!form.click(arrow));
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_DOWN, arrow, 2);
        assert!(!form.program_holds());
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_UP, arrow, 2);
        form.draw();
        let release = form.place(TOOLBAR_RELEASE_INPUT_ID);
        assert!(form.coord.toolbar.hit_test_point(release), "it stays open");
        form.coord.shutdown();
    });
}

/// The first click closes the toolbar. The second went to the program and took the input up again.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn a_double_click_on_release_input_over_a_single_window_leaves_it_released() {
    use nightjar_desktop_ui::ui::work::toolbar::{TOOLBAR_RELEASE_INPUT_ID, TOOLBAR_REVEAL_ID};
    on_a_dummy_screen(|| {
        let mut form = Form::new(PresentationMode::AppWindows);
        let arrow = form.place(TOOLBAR_REVEAL_ID);
        assert!(!form.click(arrow));
        let release = form.place(TOOLBAR_RELEASE_INPUT_ID);
        assert!(!form.click(release));
        assert!(form.released());
        form.draw();
        assert!(!form.coord.toolbar.hit_test_point(release), "it was used");
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_DOWN, release, 2);
        assert!(!form.program_holds());
        // Off the toolbar's place, with no picture in between.
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_UP, Form::FIRST_FIELD, 2);
        assert!(form.released(), "the second press doesn't take it up again");
        form.draw();

        // A click of its own does, also at the same place, and so does a double-click there.
        form.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, release);
        assert!(!form.released());
        form.mouse(SDL_EVENT_MOUSE_BUTTON_UP, release);
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_DOWN, release, 2);
        assert!(form.program_holds(), "the program gets its double-clicks");
        form.mouse_again(SDL_EVENT_MOUSE_BUTTON_UP, release, 2);
        assert!(!form.program_holds());

        // What went down on the toolbar comes up there, also beside it with no picture in between.
        assert!(!form.click(arrow));
        form.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, release);
        form.mouse(SDL_EVENT_MOUSE_BUTTON_UP, egui::pos2(300.0, 300.0));
        form.draw();
        let gui = form.coord.toolbar_gui.as_ref().unwrap();
        assert!(!gui.ctx.input(|i| i.pointer.any_down()));
        form.coord.shutdown();
    });
}

/// After the shortcut the keys are the toolbar's until the person goes on in the program.
#[cfg(not(target_vendor = "apple"))]
#[test]
fn the_release_shortcut_gives_the_keys_to_the_toolbar_of_a_single_window() {
    use nightjar_desktop_ui::ui::work::toolbar::TOOLBAR_RELEASE_INPUT_ID;
    on_a_dummy_screen(|| {
        for (presentation, opens) in [
            (PresentationMode::AppWindows, true),
            (PresentationMode::Desktop, false),
        ] {
            let mut form = Form::new(presentation);
            assert!(form.type_a());
            let all = SDL_KMOD_LCTRL | SDL_KMOD_LALT | SDL_KMOD_LSHIFT;
            form.key(SDL_SCANCODE_R, all, true);
            form.key(SDL_SCANCODE_R, all, false);
            form.draw();
            let focused = |form: &Form| {
                let gui = form.coord.toolbar_gui.as_ref().unwrap();
                gui.ctx.memory(|m| m.focused())
            };
            let release = egui::Id::unique(TOOLBAR_RELEASE_INPUT_ID);
            assert_eq!(focused(&form), opens.then_some(release));
            assert!(!form.type_a(), "the PC gets nothing");
            form.key(SDL_SCANCODE_TAB, SDL_KMOD_NONE, true);
            form.key(SDL_SCANCODE_TAB, SDL_KMOD_NONE, false);
            form.draw();
            assert_eq!(focused(&form).is_some_and(|at| at != release), opens);
            // Another program was in front for a while, and the PC has the keys again.
            form.focus_gained();
            form.draw();
            assert_eq!(focused(&form), None);
            assert!(form.type_a());
            form.key(SDL_SCANCODE_R, all, true);
            form.key(SDL_SCANCODE_R, all, false);
            form.draw();
            assert_eq!(focused(&form), opens.then_some(release));
            // The click that takes the input up again.
            form.mouse(SDL_EVENT_MOUSE_BUTTON_DOWN, egui::pos2(300.0, 300.0));
            form.mouse(SDL_EVENT_MOUSE_BUTTON_UP, egui::pos2(300.0, 300.0));
            form.draw();
            assert_eq!(focused(&form), None);
            assert!(!form.coord.toolbar.is_expanded(f64::MAX));
            form.coord.shutdown();
        }
    });
}

#[test]
fn poll_runtime_suspends_before_opening_work_playback_sink() {
    use std::sync::Mutex;

    let trace = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    struct OrderingSink {
        trace: Arc<Mutex<Vec<&'static str>>>,
        open: bool,
    }
    impl WorkAudioSink for OrderingSink {
        fn set_active(&mut self, active: bool) -> Result<(), String> {
            self.open = active;
            if active {
                self.trace.lock().unwrap().push("work_sink_open");
            }
            Ok(())
        }
        fn write_playback_pcm(&mut self, _samples: &[i16]) -> Result<(), String> {
            self.trace.lock().unwrap().push("work_sink_write");
            Ok(())
        }
        fn flush_and_stop(&mut self) {
            self.open = false;
        }
        fn is_open(&self) -> bool {
            self.open
        }
    }

    struct NoopClip;
    impl WorkClipboardBackend for NoopClip {
        fn get_text(&self) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn set_text(&mut self, _text: &str) -> Result<(), String> {
            Ok(())
        }
        fn note_external_clipboard_update(&mut self) {}
        fn owns_current_os_clipboard(&self) -> bool {
            false
        }
        fn clear_session_state(&mut self) {}
    }

    let (mut hosts, id, identity) = setup_host(true);
    let mut coord = WorkCoordinator::with_test_io(
        Box::new(OrderingSink {
            trace: Arc::clone(&trace),
            open: false,
        }),
        Box::new(NoopClip),
    );
    let mut launcher = test_launcher();
    push_status(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        WorkPhase::Active,
        true,
    );

    let server = bind_loopback(&identity);
    let live_port = server.port();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let (accepted_tx, accepted_rx) = std::sync::mpsc::channel::<()>();
    let server_thread = std::thread::spawn(move || {
        let mut transport = server
            .accept_transport(
                "work_suspend_order_tok",
                7,
                std::time::Duration::from_secs(5),
            )
            .expect("loopback TLS 1.3 accept");
        let _ = accepted_tx.send(());
        let _ = done_rx.recv();
        transport.close();
    });

    let ticket = control_ticket("work_suspend_order_tok", 7, "1", live_port);
    deliver_ticket(
        &mut coord,
        &mut launcher,
        &mut hosts,
        id,
        1,
        SessionAction::Start {},
        ticket,
    );
    assert!(!coord.playback_audio_active());

    {
        let rt = coord.runtime.as_mut().unwrap();
        let now = Instant::now();
        rt.media_audio_mut().set_playback_enabled(true);
        rt.media_audio_mut()
            .push_playback_block(
                &vec![
                    3i16;
                    nightjar_desktop_media::workstation::audio::WORK_PLAYBACK_BLOCK_SAMPLES
                ],
                now,
                now,
            )
            .unwrap();
    }
    assert!(coord.playback_audio_active());

    let trace_hook = Arc::clone(&trace);
    let _ = coord.poll_runtime_media_step_suspending(&mut || {
        trace_hook.lock().unwrap().push("suspend_ui_feedback");
    });

    assert_eq!(
        *trace.lock().unwrap(),
        vec!["suspend_ui_feedback", "work_sink_open", "work_sink_write"]
    );
    assert!(coord.playback_audio_active());

    coord.set_stream_audio_suppressed(true);
    assert!(!coord.playback_audio_active());

    // macOS refuses to set up a socket whose other end has already gone.
    accepted_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the PC took the connection");
    coord.shutdown();
    let _ = done_tx.send(());
    server_thread.join().unwrap();
}

/// The PC sends a picture only when something changes in the window.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn after_a_graphics_reset_work_asks_the_pc_for_the_pictures_it_lost() {
    use nightjar_desktop_media::workstation::video::{DecodedWorkFrame, DecodedWorkPixels};
    on_a_dummy_screen(|| {
        let mut form = Form::new(PresentationMode::AppWindows);
        let rt = form.coord.runtime.as_mut().unwrap();
        let surface = rt.windows().surface_keys()[0];
        let window = nightjar_policy::workstation::windows::ViewSize {
            width: 624,
            height: 441,
        };
        let frame = DecodedWorkFrame {
            surface,
            window,
            width: 2,
            height: 2,
            format: 0,
            hdr: false,
            full_range: true,
            colorspace: 0,
            frame_number: 1,
            is_idr: true,
            pixels: DecodedWorkPixels::Rgba32 {
                bytes: vec![255; 16],
                pitch: 8,
            },
        };
        assert!(rt.windows_mut().present_decoded_frame(surface, &frame));
        assert!(rt.windows().picture_window(surface).is_some());
        assert!(rt.windows_go_on(Instant::now()));
        form.coord.recover_renderers();
        let rt = form.coord.runtime.as_ref().unwrap();
        assert!(rt.windows().picture_window(surface).is_none());
        assert!(rt.media_video().needs_idr(surface));
        assert!(!rt.windows_go_on(Instant::now()), "it waits for a new one");
        form.draw();
        form.coord.shutdown();
    });
}

#[test]
fn workstation_describe_translates_timeouts_and_legacy_grant_errors() {
    use crate::hosts::workstation_describe;
    use nightjar_core::http::Error;
    use nightjar_core::http::native_api::error::{ApiError, ErrorCode};
    use nightjar_desktop_config::strings::{Lang, translate};

    for kind in [std::io::ErrorKind::WouldBlock, std::io::ErrorKind::TimedOut] {
        let described = workstation_describe(&Error::Io(std::io::Error::new(
            kind,
            "Try again (os error 11)",
        )));
        assert_eq!(described, "The PC did not answer in time.");
        assert_ne!(translate(Lang::De, &described), described);
        assert!(!described.contains("os error"));
    }
    for msg in [
        "An active Work Grant is required.",
        "An active Work grant is required.",
        "An active second desktop grant is required.",
    ] {
        let described = workstation_describe(&Error::Api {
            status: 403,
            error: Box::new(ApiError::new(ErrorCode::PermissionRequired, msg)),
        });
        assert_eq!(
            described,
            "This device's second desktop grant does not allow that action."
        );
        assert_ne!(translate(Lang::De, &described), described);
    }
    assert_eq!(workstation_describe(&Error::Cancelled), "");
}

#[test]
fn start_enters_starting_and_cancel_restores_phase_without_blocking() {
    let mut pc = Pc::new();
    pc.status(WorkPhase::Ended, true);
    let initial_phase = pc.work().unwrap().phase;

    pc.intent(WorkIntent::Start);
    assert_eq!(pc.work().unwrap().phase, WorkSessionPhase::Starting);
    assert_eq!(pc.coord.hosts[&pc.id].pending_session_requests.len(), 1);

    // A background status poll still showing Ended must not drop the Starting indicator.
    pc.status(WorkPhase::Ended, true);
    assert_eq!(pc.work().unwrap().phase, WorkSessionPhase::Starting);

    // Cancel clears immediately without waiting for the network and restores the prior phase.
    pc.intent(WorkIntent::CancelStart);
    assert_eq!(pc.work().unwrap().phase, initial_phase);
    assert!(pc.coord.hosts[&pc.id].pending_session_requests.is_empty());

    // A resume shows the same and still knows the session was only paused: its answer goes on
    // with that session, its clipboard and its queued files, and does not start afresh.
    pc.status(WorkPhase::Detached, true);
    pc.intent(WorkIntent::Resume);
    pc.status(WorkPhase::Detached, true);
    assert_eq!(pc.work().unwrap().phase, WorkSessionPhase::Starting);
    let pending = &pc.coord.hosts[&pc.id].pending_session_requests;
    assert_eq!(pending.len(), 1);
    assert!(
        pending
            .values()
            .all(|request| request.previous_phase == Some(WorkSessionPhase::Detached))
    );
    pc.intent(WorkIntent::CancelStart);
    assert_eq!(pc.work().unwrap().phase, WorkSessionPhase::Detached);

    // A known refusal code uses Nightjar's own wording for both status notice and toast.
    pc.coord
        .register_pending_session_request_for_test(pc.id, 7, SessionAction::Start {});
    pc.event(WorkstationEvent::Session {
        request_id: 7,
        action: SessionAction::Start {},
        result: Ok(SessionReply::Refused {
            request_id: 7,
            reason: RefusalReason::NotPermitted,
            message: "An active Work Grant is required.".into(),
            code: Some("not_allowed".into()),
        }),
    });
    assert_eq!(
        pc.work().unwrap().status_notice.as_deref(),
        Some("This device's second desktop grant does not allow that action.")
    );
    pc.coord.shutdown();
}
