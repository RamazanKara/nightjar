//! Comprehensive unit tests for the Nightjar 8.0 Work destination, sub-views, grant gating,
//! compact auto-hiding toolbar, and confirmed lifecycle dialogs.

#![deny(clippy::undocumented_unsafe_blocks)]

use std::collections::BTreeSet;

use super::*;
use crate::ui::work::{
    apps::{APP_SEARCH_ID, APPS_MODE_ID, OPEN_TERMINAL_ID, app_menu_id},
    devices::{
        CLIPBOARD_READ_ID, CLIPBOARD_WRITE_ID, MIC_MUTE_ID, NOTIFICATIONS_ID,
        REMEMBER_IDENTITIES_ID,
    },
    dialogs::{
        WORK_DIALOG_CANCEL_ID, WORK_DIALOG_CONFIRM_DESKTOP_SHARING_ID, WORK_DIALOG_CONFIRM_END_ID,
        WORK_DIALOG_CONFIRM_RESTART_ID, WORK_DIALOG_CONFIRM_TRANSFER_ID,
        WORK_DIALOG_REAUTHORIZE_DESKTOP_SHARING_ID, WORK_DIALOG_SEPARATE_INSTANCE_ID, WorkDialog,
    },
    displays::{APPLY_DISPLAYS_ID, MATCH_CLIENT_ID},
    files::{
        FILES_CLIPBOARD_UPLOAD_ID, FILES_LOAD_MORE_ID, FILES_REFRESH_SHARES_ID, FILES_UPLOAD_ID,
    },
    model::*,
    overview::{
        ACTION_DISCONNECT_ID, ACTION_END_ID, ACTION_HANDOFF_ID, ACTION_MORE_ID, ACTION_REFRESH_ID,
        ACTION_RESTART_ID, ACTION_RESUME_ID, ACTION_START_ID, ACTION_WATCH_ID, OVERVIEW_MODE_ID,
    },
    performance::{APPLY_CAPS_ID, BATTERY_SAVER_ID, RUN_DIAGNOSTICS_ID},
    rows::{self, choice_id},
    toolbar::{
        NO_WINDOW_OPEN, TOOLBAR_CLIPBOARD_ID, TOOLBAR_DISCONNECT_ID, TOOLBAR_END_ID,
        TOOLBAR_FILES_ID, TOOLBAR_HANDOFF_CANCEL_ID, TOOLBAR_HANDOFF_CONFIRM_ID,
        TOOLBAR_HANDOFF_ID, TOOLBAR_MIC_MUTE_ID, TOOLBAR_MODE_APPS_ID, TOOLBAR_MODE_DESKTOP_ID,
        TOOLBAR_MORE_ID, TOOLBAR_PIN_ID, TOOLBAR_RELEASE_INPUT_ID, TOOLBAR_RESTART_ID,
        TOOLBAR_REVEAL_ID, TOOLBAR_VIEWERS_ID, WorkToolbar, WorkToolbarState,
    },
};
use rubylight_native_api::workspace::Template;

fn offer_work(pc: &mut Host, view: bool) {
    let native: nightjar_policy::http::NativeCapabilities = serde_json::from_str(&format!(
        r#"{{"api_version":1,"host":{{"name":"PC","version":"8","unique_id":"pc"}},"features":["workstation.workspaces.v1"],"permissions":{{"list":true,"view":{view},"launch":true,"host_control":true}}}}"#
    ))
    .unwrap();
    let mut info = pc.info.take().unwrap_or_else(|| answer(true, 0));
    info.capabilities = nightjar_policy::http::HostCapabilities::from_server_info_xml(
        include_str!("../../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"),
    )
    .unwrap()
    .with_native(&native);
    pc.reach = Reach::Online;
    pc.info = Some(info);
    pc.native.work_offered = native.offers_workstation_workspaces();
    pc.native.capabilities = Some(native);
}

#[test]
fn access_labels_follow_the_reported_grants_and_never_promote_a_viewer() {
    let mut work = WorkHostState::default();
    assert_eq!(work.access_label(), "No access");
    work.grants.view = true;
    assert_eq!(work.access_label(), "View");
    work.grants.control = true;
    work.grants.approval_required = true;
    work.grants.local_auth_required = true;
    assert_eq!(work.access_label(), "Control");
    work.grants.files_read = true;
    assert_eq!(work.access_label(), "Custom");
    work.grants.terminal = true;
    work.grants.clipboard_read = true;
    work.grants.clipboard_write = true;
    work.grants.files_write = true;
    work.grants.notifications = true;
    assert_eq!(work.access_label(), "Custom");
    work.grants.peripherals.extend(PeripheralClass::ALL);
    assert_eq!(work.access_label(), "Full access");
    work.grants.wan = true;
    assert_eq!(work.access_label(), "Custom");
    work.grants.wan = false;
    work.local_role = WorkRole::Viewer;
    assert_eq!(work.access_label(), "View");
    work.local_role = WorkRole::Control;
    for class in PeripheralClass::ALL {
        work.grants.peripherals.remove(&class);
        assert_eq!(work.access_label(), "Custom");
        work.grants.peripherals.insert(class);
    }
}

fn sample_work_state() -> WorkHostState {
    let mut peripherals_granted = BTreeSet::new();
    peripherals_granted.insert(PeripheralClass::Playback);
    peripherals_granted.insert(PeripheralClass::Microphone);

    WorkHostState {
        generation: 42,
        revision: 7,
        phase: WorkSessionPhase::Active,
        readiness: WorkReadiness {
            ready: true,
            summary: String::new(),
            windows_edition: "Windows 11 Pro".into(),
            session_provider: "Native child session".into(),
            encoder: "AMD AMF".into(),
            isolation_verified: true,
            webauthn_channel_bound: true,
            display_count: 1,
            checks: vec![
                ReadinessItem {
                    label: "Session boundary".into(),
                    ready: true,
                    detail: Some("Verified".into()),
                },
                ReadinessItem {
                    label: "Audio isolation".into(),
                    ready: true,
                    detail: None,
                },
            ],
            next_step: None,
        },
        grants: WorkGrants {
            view: true,
            control: true,
            wan: false,
            terminal: false,
            clipboard_read: true,
            clipboard_write: false,
            files_read: true,
            files_write: false,
            mounts: false,
            notifications: true,
            approval_required: true,
            local_auth_required: true,
            peripherals: peripherals_granted,
        },
        controller: Some(WorkMember {
            visit_id: 1,
            device: "ThinkPad".into(),
            role: WorkRole::Control,
            is_self: true,
            since_label: "4m ago".into(),
        }),
        viewer_choices: Default::default(),
        viewers: vec![WorkMember {
            visit_id: 9,
            device: "Den tablet".into(),
            role: WorkRole::Viewer,
            is_self: false,
            since_label: "1m ago".into(),
        }],
        local_role: WorkRole::Control,
        presentation: PresentationMode::Desktop,
        active_display_id: Some(1),
        recent_workspaces: vec![RecentWorkspaceSummary {
            key: "ws-dev".into(),
            name: "Rust Backend".into(),
            template: Template::Development,
            apps: 3,
            displays: 2,
        }],
        apps: vec![
            WorkAppEntry {
                app_id: 101,
                name: "Code Studio".into(),
                category: "Development".into(),
                pinned: true,
                state: AppLaunchState::Running,
                presentation: Some(1),
                handoff: AppHandoffPolicy::DocumentHandoff {
                    open_on_pc: true,
                    document_hint: Some("workspace.sln".into()),
                    affects_original: "Original window on PC stays open until verified.".into(),
                },
                can_create_shortcut: true,
            },
            WorkAppEntry {
                app_id: 102,
                name: "Notes".into(),
                category: "Office".into(),
                pinned: false,
                state: AppLaunchState::Closed,
                presentation: None,
                handoff: AppHandoffPolicy::SeparateInstanceOnly,
                can_create_shortcut: true,
            },
            WorkAppEntry {
                app_id: 103,
                name: "SingleLock App".into(),
                category: "Utilities".into(),
                pinned: false,
                state: AppLaunchState::Closed,
                presentation: None,
                handoff: AppHandoffPolicy::RefusedSingleInstance {
                    reason: "Activating this single-instance app would focus the physical PC."
                        .into(),
                },
                can_create_shortcut: true,
            },
        ],
        processes: vec![
            WorkProcessEntry {
                pid: 4120,
                created_unix_ms: 1_700_000_001_000,
                label: "Code Studio".into(),
                kind: WorkProcessKind::App,
                cpu_pct: Some(12.5),
                memory_mib: Some(640),
                can_terminate: true,
            },
            WorkProcessEntry {
                pid: 4100,
                created_unix_ms: 1_700_000_000_500,
                label: "Workstation worker".into(),
                kind: WorkProcessKind::Worker,
                cpu_pct: Some(1.2),
                memory_mib: Some(48),
                can_terminate: false,
            },
        ],
        terminal: WorkTerminalState {
            running: false,
            app_id: None,
            note: Some("Runs under your standard user token.".into()),
        },
        displays: vec![WorkDisplayEntry {
            id: 1,
            label: "Work 1".into(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            scale_pct: 100,
            orientation: DisplayOrientation::Landscape,
            primary: true,
            refresh_hz: 60,
        }],
        saved_layouts: vec![SavedDisplayLayout {
            id: "single-desk".into(),
            name: "Primary desk".into(),
            display_count: 1,
            active: true,
        }],
        peripherals: vec![
            WorkPeripheralDevice {
                id: 11,
                class: PeripheralClass::Playback,
                name: "Virtual Work Speakers".into(),
                attached: true,
                active_recording: false,
                remembered: false,
            },
            WorkPeripheralDevice {
                id: 12,
                class: PeripheralClass::Microphone,
                name: "USB Desk Mic".into(),
                attached: true,
                active_recording: true,
                remembered: false,
            },
            WorkPeripheralDevice {
                id: 13,
                class: PeripheralClass::Usb,
                name: "3D SpaceMouse".into(),
                attached: false,
                active_recording: false,
                remembered: false,
            },
        ],
        device_settings: WorkDeviceSettings {
            clipboard_read_enabled: true,
            clipboard_write_enabled: false,
            notifications_enabled: false,
            remember_identities_opt_in: true,
            privacy_verified: true,
            mic_muted: false,
        },
        capabilities: WorkUiCapabilities {
            security_key: true,
            wheel_input: true,
            pen_input: true,
            clipboard_image: true,
            files_download: true,
            multi_app: true,
            microphone: true,
            desktop_presentation: true,
            browser_code_expiry: true,
            multi_display: false,
            host_quality_controls: false,
            host_resource_controls: false,
            saved_layouts: false,
            drive_mounts: false,
            app_shortcuts: false,
        },
        shared_folders: vec![WorkSharedFolder {
            id: "proj".into(),
            share_id: 1,
            name: "Projects".into(),
            read_only: false,
            mounted: false,
        }],
        file_browser: WorkFileBrowserState::default(),
        drive_mounts: vec![WorkDriveMount {
            id: "drive-d".into(),
            label: "Local Work Drive".into(),
            mounted: false,
            read_only: false,
        }],
        file_offers: vec![WorkFileOffer {
            offer_id: 55,
            name: "report.pdf".into(),
            size_bytes: 2 * 1024 * 1024,
            source_label: String::new(),
            accepted: false,
            state: WorkFileOfferState::Pending,
        }],
        transfers: vec![
            WorkFileTransfer {
                transfer_id: 77,
                name: "archive.tar.zst".into(),
                direction: TransferDirection::Download,
                origin: TransferOrigin::Direct,
                bytes_done: 512 * 1024,
                bytes_total: 2 * 1024 * 1024,
                status: TransferStatus::PausedResumable,
                integrity_verified: false,
                requires_fresh_consent: true,
                detail: Some("Reattach detected; confirm resume to verify offset.".into()),
            },
            WorkFileTransfer {
                transfer_id: 78,
                name: "upload.bin".into(),
                direction: TransferDirection::Upload,
                origin: TransferOrigin::Direct,
                bytes_done: 0,
                bytes_total: 1024 * 1024,
                status: TransferStatus::AwaitingConsent,
                integrity_verified: false,
                requires_fresh_consent: true,
                detail: None,
            },
        ],
        quality_mode: WorkQualityMode::TextFullChroma,
        lossless_compat: LosslessCompatibility::Incompatible {
            reason: "Current decoder does not support exact 4:4:4 lossless output.".into(),
        },
        battery_saver: false,
        resource_profile: WorkResourceProfile::Balanced,
        video_limits: None,
        custom_caps: CustomResourceCaps {
            cpu_cap_pct: 60,
            bandwidth_mbps: 45,
            max_fps: 60,
            gpu_cap_pct: Some(50),
            can_enforce_gpu_cap: false,
        },
        telemetry: Some(WorkTelemetry {
            scope_label: String::new(),
            cpu_pct: None,
            gpu_pct: None,
            vram_used_mib: None,
            vram_total_mib: None,
            ram_used_mib: None,
            ram_total_mib: None,
            bandwidth_kbps: 24_500,
            video_fps: 60.0,
            encode_ms: None,
            sample_age_ms: 40,
            contention_throttled: false,
        }),
        diagnostics: ConnectionDiagnostic {
            path_label: "Paired TLS 1.3 (rubylight-work/1)".into(),
            healthy: true,
            summary: String::new(),
            recovery_steps: Vec::new(),
        },
        status_notice: None,
        input_release_shortcut: "Ctrl+Alt+Shift+R".into(),
        recording_active: true,
        sharing_active: true,
    }
}

fn work_frames(work: Option<WorkHostState>) -> Frames {
    let mut f = home_with_games(1);
    f.size = vec2(1280.0, 2200.0);
    let pc = &mut f.hosts.list[0];
    offer_work(pc, true);
    pc.record.last_home_work = true;
    pc.native.work = work;
    f.settle();
    f
}

fn click_id(f: &mut Frames, id: Id) -> Vec<HostWorkIntent> {
    let _ = f.l.take_work_intents();
    let rect = f
        .ctx
        .read_response(id)
        .unwrap_or_else(|| panic!("widget {id:?} not laid out; drawn: {:?}", f.drawn))
        .rect;
    f.click_at(rect.center(), egui::PointerButton::Primary);
    f.l.take_work_intents()
}

/// Whether `text` is drawn, on its own or among other facts of its line.
fn says(f: &Frames, text: &str) -> bool {
    f.drawn.iter().any(|t| t.contains(text))
}

/// The entry `key` of the menu that `trigger` opens, after opening it.
fn open_entry(f: &mut Frames, trigger: Id, key: &str) -> Option<Id> {
    assert!(
        click_id(f, trigger).is_empty(),
        "opening a menu does nothing"
    );
    f.settle();
    assert!(rows::menu_is_open(&f.ctx) && f.l.work_ui.has_open_dialog());
    (0..8)
        .map(|n| rows::menu_entry(trigger, n, key))
        .find(|id| f.ctx.read_response(*id).is_some())
}

/// Opens the menu of `trigger` and uses its entry `key`.
fn pick(f: &mut Frames, trigger: Id, key: &str) -> Vec<HostWorkIntent> {
    let entry = open_entry(f, trigger, key).unwrap_or_else(|| panic!("no {key} in the menu"));
    let intents = click_id(f, entry);
    f.settle();
    intents
}

/// Opens the first drop-down that shows `shown` and picks the option that reads `option`.
fn choose(f: &mut Frames, shown: &str, option: &str) {
    let place = |found: Option<&(String, Rect, Rect)>, words: &str| {
        found
            .unwrap_or_else(|| panic!("{words} is not drawn"))
            .1
            .center()
    };
    // The same words can stand in the other column too, and an open list is drawn last.
    let at = place(f.placed.iter().find(|(t, _, _)| t == shown), shown);
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    let at = place(f.placed.iter().rev().find(|(t, _, _)| t == option), option);
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
}

fn focused_id(f: &Frames) -> Option<Id> {
    f.ctx.memory(|m| m.focused())
}

#[test]
fn work_destination_preserves_truthful_placeholder_when_host_work_control_is_none() {
    let mut f = work_frames(None);
    assert!(shows(&f, "No active second desktop session"));
    assert!(shows(&f, "Check again"));
    assert!(shows(&f, "Games"));
    assert!(shows(&f, "Go to PCs"));
    assert!(!shows(&f, "Applications"));
    assert!(!shows(&f, "Performance"));
    assert!(f.l.take_work_intents().is_empty());
}

#[test]
fn work_summarizes_the_live_ticket_and_hides_connection_details_until_requested() {
    let mut work = sample_work_state();
    work.local_role = WorkRole::Viewer;
    let detail = "Work TLS 1.3 connection failed";
    work.status_notice = Some(format!(
        "Nightjar couldn’t connect securely to the second desktop.\n\n{detail}"
    ));
    let generation = work.generation;
    let mut f = work_frames(Some(work));
    assert!(says(&f, "Nightjar couldn’t connect securely to the second desktop."));
    assert!(!says(&f, detail));
    assert!(shows(&f, "Your device") && shows(&f, "View") && !shows(&f, "Full access"));
    let id = Id::unique(("work-error-details", f.hosts.list[0].id, generation, detail));
    assert!(click_id(&mut f, id).is_empty());
    f.settle();
    assert!(says(&f, detail));
    assert!(click_id(&mut f, id).is_empty());
    f.settle();
    assert!(!says(&f, detail));
}

#[test]
fn viewer_picker_requires_a_live_controller_and_uses_handles_instead_of_names() {
    use crate::ui::work::ViewerChoices;
    use rubylight_native_api::workstation::ViewerInvitee;

    let mut work = sample_work_state();
    let device = |id: &str, invited| ViewerInvitee {
        device: id.into(),
        name: "Study tablet".into(),
        invited,
    };
    work.viewer_choices =
        ViewerChoices::Devices(vec![device("hidden-a", true), device("hidden-b", false)]);
    let mut f = work_frames(Some(work));
    let picker = Id::unique("work-viewer-picker");
    assert!(f.ctx.read_response(picker).is_none());
    let host = f.hosts.list[0].id;
    let tag = WorkAttachmentTag {
        host_id: host,
        attachment_epoch: 6,
        generation: 42,
    };
    f.l.work_ui.set_active_attachment(Some(tag));
    f.settle();
    assert!(shows(&f, "Invite viewer"));
    assert!(!shows(&f, "Study tablet"));
    let intent = |intent| HostWorkIntent {
        host,
        attachment: Some(tag),
        intent,
    };
    assert_eq!(
        click_id(&mut f, Id::unique("work-viewer-picker")),
        vec![intent(WorkIntent::RefreshViewers)]
    );
    f.settle();
    assert!(shows(&f, "Study tablet"));
    assert!(shows(&f, "Invite again"));
    assert!(!shows(&f, "hidden-a") && !shows(&f, "hidden-b"));
    assert_eq!(
        click_id(&mut f, Id::unique(("work-viewer-invite", "hidden-b"))),
        vec![intent(WorkIntent::InviteViewer {
            device: "hidden-b".into()
        })]
    );
    f.hosts.list[0].native.work.as_mut().unwrap().viewer_choices = ViewerChoices::Devices(vec![]);
    f.settle();
    assert!(shows(&f, "No paired devices are available to invite."));
    assert!(!shows(&f, "Device key for the viewer you want to invite"));
    f.hosts.list[0].native.work.as_mut().unwrap().viewer_choices = ViewerChoices::Manual;
    f.settle();
    assert!(shows(&f, "Device key for the viewer you want to invite"));
    f.l.work_ui.set_active_attachment(Some(WorkAttachmentTag {
        attachment_epoch: 7,
        ..tag
    }));
    f.settle();
    assert!(!shows(&f, "Device key for the viewer you want to invite"));
    f.hosts.list[0]
        .native
        .work
        .as_mut()
        .unwrap()
        .controller
        .as_mut()
        .unwrap()
        .is_self = false;
    f.settle();
    assert!(!shows(&f, "Invite viewer"));
}

#[test]
fn browser_invite_is_explicit_masked_and_bound_to_one_controller_visit() {
    use crate::ui::work::browser::{Invite, Issued};
    use rubylight_native_api::workstation::BrowserGrant;
    use std::time::{Duration, Instant};
    let mut f = work_frames(Some(sample_work_state()));
    assert!(!shows(&f, "Invite browser"));
    let pc = &mut f.hosts.list[0];
    pc.record.address = "pc.example".to_owned();
    pc.record.http_port = 48523;
    let host = pc.id;
    let tag = WorkAttachmentTag {
        host_id: host,
        attachment_epoch: 6,
        generation: 42,
    };
    f.l.work_ui.set_active_attachment(Some(tag));
    let mut invite = Invite {
        attachment: tag,
        issued: None,
        pending: false,
        notice: None,
    };
    f.l.work_ui.set_browser_invite(Some(invite.clone()));
    f.settle();
    assert!(shows(&f, "Invite browser"));
    assert!(click_id(&mut f, Id::unique("work-browser-panel")).is_empty());
    f.settle();
    assert!(shows(&f, "https://pc.example:48525/work/"));
    assert!(click_id(&mut f, Id::unique("work-browser-copy-address")).is_empty());
    f.settle();
    assert!(shows(&f, "Address copied."));
    let intent = |action| HostWorkIntent {
        host,
        attachment: Some(tag),
        intent: WorkIntent::Browser(action),
    };
    assert_eq!(
        click_id(&mut f, Id::unique("work-browser-issue")),
        vec![intent(BrowserAction::Issue { seconds: 3600 })]
    );
    // A remembered choice goes into the request; a damaged one means an hour.
    for (saved, shown, seconds) in [
        (604_800, "7 days", 604_800),
        (28_800, "8 hours", 28_800),
        (7200, "1 hour", 3600),
    ] {
        f.l.settings.work_browser_seconds = saved;
        f.settle();
        assert!(shows(&f, "Length of visit") && shows(&f, shown));
        assert_eq!(
            click_id(&mut f, Id::unique("work-browser-issue")),
            vec![intent(BrowserAction::Issue { seconds })]
        );
    }
    // A PC whose unused codes don't lapse gets one hour; the remembered choice stays.
    f.l.settings.work_browser_seconds = 604_800;
    let mut older = sample_work_state();
    older.capabilities.browser_code_expiry = false;
    f.hosts.list[0].native.work = Some(older);
    f.settle();
    assert!(shows(&f, "1 hour") && !shows(&f, "7 days"));
    assert_eq!(
        click_id(&mut f, Id::unique("work-browser-issue")),
        vec![intent(BrowserAction::Issue { seconds: 3600 })]
    );
    assert_eq!(f.l.settings.work_browser_seconds, 604_800);
    f.hosts.list[0].native.work = Some(sample_work_state());
    f.settle();
    assert!(shows(&f, "7 days"));
    invite.pending = true;
    f.l.work_ui.set_browser_invite(Some(invite.clone()));
    f.settle();
    assert!(click_id(&mut f, Id::unique("work-browser-issue")).is_empty());
    invite.pending = false;
    let until = Instant::now() + Duration::from_secs(60);
    invite.issued = Some(Issued {
        grant: std::sync::Arc::new(BrowserGrant {
            token: "private-token".to_owned(),
            expires_unix_ms: u64::MAX,
        }),
        code_until: until,
        until,
    });
    f.l.work_ui.set_browser_invite(Some(invite.clone()));
    f.settle();
    assert!(!shows(&f, "private-token"));
    assert!(!format!("{:?}", f.l.work_ui).contains("private-token"));
    assert!(click_id(&mut f, Id::unique("work-browser-reveal")).is_empty());
    f.settle();
    assert!(shows(&f, "private-token"));
    assert_eq!(
        click_id(&mut f, Id::unique("work-browser-copy")),
        vec![intent(BrowserAction::Copy)]
    );
    assert_eq!(
        click_id(&mut f, Id::unique("work-browser-revoke")),
        vec![intent(BrowserAction::Revoke)]
    );
    // After its hour the code is gone for good; only the visit can still be ended.
    let mut lapsed = invite.clone();
    let issued = lapsed.issued.as_mut().unwrap();
    issued.code_until = Instant::now();
    issued.until = Instant::now() + Duration::from_secs(6 * 86_400 - 60);
    f.l.work_ui.set_browser_invite(Some(lapsed));
    f.settle();
    assert!(shows(&f, "Browser access · 6 d left"));
    assert!(!shows(&f, "private-token") && !shows(&f, "Length of visit"));
    assert!(!shows(&f, "Copy code") && !shows(&f, "Show code"));
    assert_eq!(
        click_id(&mut f, Id::unique("work-browser-revoke")),
        vec![intent(BrowserAction::Revoke)]
    );
    f.l.work_ui.set_active_attachment(Some(WorkAttachmentTag {
        attachment_epoch: 7,
        ..tag
    }));
    f.l.work_ui.set_browser_invite(Some(invite));
    f.settle();
    assert!(!shows(&f, "private-token"));
    assert!(!shows(&f, "Copy code"));
    assert!(!shows(&f, "Invite browser"));
}

#[test]
fn work_overview_renders_readiness_never_autostarts_and_emits_lifecycle_intents() {
    let mut work = sample_work_state();
    work.phase = WorkSessionPhase::Idle;
    work.controller = None;
    let mut f = work_frames(Some(work));
    let host = f.hosts.list[0].id;

    // Restoring the Work tab must NEVER auto-start a stream.
    assert!(f.l.take_work_intents().is_empty());
    assert!(shows(&f, "Ready to start the second desktop"));
    assert!(shows(&f, "Windows 11 Pro · Native child session · AMD AMF"));
    // Nothing runs, so there is nothing its sections could show.
    assert!(!shows(&f, "Applications") && !shows(&f, "Performance"));
    assert!(shows(
        &f,
        "Local biometric or PIN verification on this device is required before attaching."
    ));
    assert!(shows(
        &f,
        "Local approval on the PC is required before starting, resuming, or taking control."
    ));

    // Start emits WorkIntent::Start only on explicit click.
    let intents = click_id(&mut f, Id::unique(ACTION_START_ID));
    assert_eq!(
        intents,
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Start
        }]
    );

    // Idle verified host hides the "Second desktop displays" check row even if a stale
    // display entry was present, while keeping Start enabled.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.readiness.checks.clear();
    w.readiness.display_count = 0;
    f.settle();
    assert!(shows(&f, "Verified by host"));
    assert!(shows(&f, "Session isolation"));
    assert!(!shows(&f, "0 virtual displays"));
    assert!(!shows(&f, "Second desktop displays"));

    // Legacy 8.0.0 idle/ended/detached hosts that report ready=false must still keep Start
    // and Resume enabled (matching Android parity) without showing a contradictory Console
    // remediation hint, while Blocked withholds them and shows remediation guidance.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.readiness.ready = false;
    w.readiness.isolation_verified = false;
    w.phase = WorkSessionPhase::Idle;
    f.settle();
    assert!(shows(&f, "Ready to start the second desktop"));
    assert!(shows(&f, "Verification required on PC") && !shows(&f, "Verified by host"));
    assert!(!shows(
        &f,
        "Next step: Open Second desktop on the PC to check this device’s access and the safety checks."
    ));
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_START_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Start
        }]
    );
    f.hosts.list[0].native.work.as_mut().unwrap().phase = WorkSessionPhase::Ended;
    f.settle();
    assert!(shows(&f, "Second desktop ended · Ready to start again"));
    assert!(!shows(&f, "Second desktop displays"));
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_START_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Start
        }]
    );
    f.hosts.list[0].native.work.as_mut().unwrap().phase = WorkSessionPhase::Detached;
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_RESUME_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Resume
        }]
    );
    assert!(
        f.ctx.read_response(Id::unique(ACTION_WATCH_ID)).is_none(),
        "Detached workstation has no live controller/invitation so Watch must be hidden"
    );
    f.hosts.list[0].native.work.as_mut().unwrap().phase = WorkSessionPhase::Blocked;
    f.settle();
    assert!(shows(
        &f,
        "Next step: Open Second desktop on the PC to check this device’s access and the safety checks."
    ));
    assert!(f.ctx.read_response(Id::unique(ACTION_START_ID)).is_none());
    assert!(f.ctx.read_response(Id::unique(ACTION_RESUME_ID)).is_none());

    // Restore ready=true for the remaining Active/Detached lifecycle checks.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.readiness.ready = true;
    w.readiness.isolation_verified = true;
    w.readiness.display_count = 1;

    // Detached phase offers Resume for controllers, never impossible Watch.
    f.hosts.list[0].native.work.as_mut().unwrap().phase = WorkSessionPhase::Detached;
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_RESUME_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Resume
        }]
    );
    assert!(f.ctx.read_response(Id::unique(ACTION_WATCH_ID)).is_none());

    // View-only device in Detached phase sees waiting notice and neither Resume nor Watch.
    f.hosts.list[0].native.work.as_mut().unwrap().grants.control = false;
    f.settle();
    assert!(shows(
        &f,
        "Waiting for a device with Control access to resume the second desktop."
    ));
    assert!(f.ctx.read_response(Id::unique(ACTION_RESUME_ID)).is_none());
    assert!(f.ctx.read_response(Id::unique(ACTION_WATCH_ID)).is_none());
    f.hosts.list[0].native.work.as_mut().unwrap().grants.control = true;

    // Active phase with ready=false (e.g. pending admission / unverified live session) keeps
    // Continue here and Watch disabled and shows remediation guidance.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.phase = WorkSessionPhase::Active;
    w.readiness.ready = false;
    w.readiness.isolation_verified = false;
    w.controller = Some(WorkMember {
        visit_id: 2,
        device: "Surface".into(),
        role: WorkRole::Control,
        is_self: false,
        since_label: "2m ago".into(),
    });
    f.settle();
    assert!(shows(
        &f,
        "Next step: Open Second desktop on the PC to check this device’s access and the safety checks."
    ));
    assert!(
        !f.ctx
            .read_response(Id::unique(ACTION_HANDOFF_ID))
            .unwrap()
            .enabled()
    );
    assert!(
        !f.ctx
            .read_response(Id::unique(ACTION_WATCH_ID))
            .unwrap()
            .enabled()
    );

    // Another device controlling with ready=true offers Continue here (Handoff) and Watch.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.readiness.ready = true;
    w.readiness.isolation_verified = true;
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_HANDOFF_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Handoff
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_WATCH_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Watch
        }]
    );

    // Self controlling offers Disconnect, Viewer removal, Restore workspace, and Refresh.
    let w = f.hosts.list[0].native.work.as_mut().unwrap();
    w.controller.as_mut().unwrap().is_self = true;
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(ACTION_DISCONNECT_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::Disconnect
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-overview-remove-viewer", 9u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::RemoveViewer { visit_id: 9 }
        }]
    );
    // Without a live workspace session a recent workspace is a name with its facts and offers nothing (H8).
    assert!(shows(&f, "Rust Backend") && shows(&f, "Development · 3 apps · 2 displays"));
    assert!(!shows(&f, "Restore"));
    assert_eq!(
        pick(&mut f, Id::unique(ACTION_MORE_ID), ACTION_REFRESH_ID),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::RefreshStatus
        }]
    );
}

#[test]
fn restart_and_end_dialogs_focus_cancel_by_default_and_require_explicit_confirmation() {
    let mut f = work_frames(Some(sample_work_state()));
    let host = f.hosts.list[0].id;

    // 1. Restart workstation dialog: never reboots PC, lists affected apps, Cancel default.
    assert!(pick(&mut f, Id::unique(ACTION_MORE_ID), ACTION_RESTART_ID).is_empty());
    assert!(matches!(
        f.l.work_ui.dialog.active(),
        Some(WorkDialog::RestartWorkstation { .. })
    ));
    assert!(shows(
        &f,
        "Restarts the apps on the second desktop and keeps the PC running."
    ));
    assert!(shows(&f, "• Code Studio"));
    assert_eq!(focused_id(&f), Some(Id::unique(WORK_DIALOG_CANCEL_ID)));

    // Pressing Enter while Cancel has default focus cancels without emitting RestartConfirmed.
    let _ = f.l.take_work_intents();
    f.press(Key::Enter);
    assert!(!f.l.work_ui.has_open_dialog());
    assert!(f.l.take_work_intents().is_empty());

    // Open again and explicitly click Confirm Restart.
    pick(&mut f, Id::unique(ACTION_MORE_ID), ACTION_RESTART_ID);
    let intents = click_id(&mut f, Id::unique(WORK_DIALOG_CONFIRM_RESTART_ID));
    assert_eq!(
        intents,
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::RestartConfirmed {
                expected_generation: 42,
                expected_revision: 7,
            }
        }]
    );

    // 2. End workstation dialog: warns about unsaved documents, Cancel default, Escape closes.
    assert!(click_id(&mut f, Id::unique(ACTION_END_ID)).is_empty());
    assert!(matches!(
        f.l.work_ui.dialog.active(),
        Some(WorkDialog::EndWorkstation { .. })
    ));
    assert!(shows(&f, "End the second desktop and lose any unsaved changes?"));
    assert_eq!(focused_id(&f), Some(Id::unique(WORK_DIALOG_CANCEL_ID)));

    // Escape closes only the modal and stays on Work page without emitting EndConfirmed.
    f.press(Key::Escape);
    assert!(!f.l.work_ui.has_open_dialog());
    assert_eq!(f.l.work_host, Some(host));
    assert!(f.l.take_work_intents().is_empty());

    // Open again and explicitly confirm End workstation.
    click_id(&mut f, Id::unique(ACTION_END_ID));
    let intents = click_id(&mut f, Id::unique(WORK_DIALOG_CONFIRM_END_ID));
    assert_eq!(
        intents,
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::EndConfirmed {
                expected_generation: 42,
                expected_revision: 7,
            }
        }]
    );
}

#[test]
fn apps_handoff_task_manager_and_terminal_grant_gating_are_strictly_enforced() {
    let mut f = work_frames(Some(sample_work_state()));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Applications);
    f.settle();

    // Terminal grant is false initially: launch button must NOT exist.
    assert!(f.ctx.read_response(Id::unique(OPEN_TERMINAL_ID)).is_none());
    assert!(shows(&f, "Permission needed"));

    // Unsafe single-instance app shows refusal reason and disabled launch button emits nothing.
    assert!(shows(
        &f,
        "Single-instance launch refused: Activating this single-instance app would focus the physical PC."
    ));
    let refused_btn = f
        .ctx
        .read_response(Id::unique(("work-app-launch", 103u64)))
        .unwrap();
    assert!(!refused_btn.enabled());
    assert!(click_id(&mut f, Id::unique(("work-app-launch", 103u64))).is_empty());

    // Normal separate-instance launch and pin/shortcut emit typed intents.
    assert_eq!(
        click_id(&mut f, Id::unique(("work-app-launch", 102u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::LaunchApp { app_id: 102 }
        }]
    );
    assert_eq!(
        pick(&mut f, app_menu_id(102), "pin"),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::TogglePinApp {
                app_id: 102,
                pinned: true,
            }
        }]
    );
    // Shortcuts are not offered while the host does not advertise `app_shortcuts` (H8).
    assert!(open_entry(&mut f, app_menu_id(102), "shortcut").is_none());
    f.press(Key::Escape);
    assert!(!f.l.work_ui.has_open_dialog());
    assert_eq!(f.l.work_host, Some(host), "Escape closes the menu alone");
    f.hosts.list[0]
        .native
        .work
        .as_mut()
        .unwrap()
        .capabilities
        .app_shortcuts = true;
    f.settle();
    assert_eq!(
        pick(&mut f, app_menu_id(102), "shortcut"),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::CreateAppShortcut { app_id: 102 }
        }]
    );

    // Transfer opens AppTransfer dialog with Cancel default, offering Separate vs Transfer.
    assert!(pick(&mut f, app_menu_id(101), "transfer").is_empty());
    assert_eq!(focused_id(&f), Some(Id::unique(WORK_DIALOG_CANCEL_ID)));
    assert_eq!(
        click_id(&mut f, Id::unique(WORK_DIALOG_SEPARATE_INSTANCE_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::LaunchApp { app_id: 101 }
        }]
    );
    pick(&mut f, app_menu_id(101), "transfer");
    assert_eq!(
        click_id(&mut f, Id::unique(WORK_DIALOG_CONFIRM_TRANSFER_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::TransferApp {
                app_id: 101,
                close_original_after_verify: false,
            }
        }]
    );

    // Task manager terminates PID+start-time verified App process; Worker has no terminate control.
    assert!(
        f.ctx
            .read_response(Id::unique((
                "work-proc-terminate",
                4100u32,
                1_700_000_000_500u64
            )))
            .is_none()
    );
    assert_eq!(
        click_id(
            &mut f,
            Id::unique(("work-proc-terminate", 4120u32, 1_700_000_001_000u64))
        ),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::TerminateProcess {
                pid: 4120,
                created_unix_ms: 1_700_000_001_000,
            }
        }]
    );

    // Search filters visible apps.
    assert!(f.ctx.read_response(Id::unique(APP_SEARCH_ID)).is_some());
    f.l.work_ui.app_search = "Notes".into();
    f.settle();
    assert!(
        f.ctx
            .read_response(Id::unique(("work-app-launch", 102u64)))
            .is_some()
    );
    assert!(
        f.ctx
            .read_response(Id::unique(("work-app-launch", 101u64)))
            .is_none()
    );

    // Granting terminal reveals the launcher and emits OpenTerminal.
    f.hosts.list[0]
        .native
        .work
        .as_mut()
        .unwrap()
        .grants
        .terminal = true;
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(OPEN_TERMINAL_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::OpenTerminal
        }]
    );
}

#[test]
fn devices_peripherals_and_clipboard_enforce_live_host_grants() {
    let mut f = work_frames(Some(sample_work_state()));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Devices);
    f.settle();

    // Recording badge shows for active microphone.
    assert!(shows(&f, "Microphone · Attached · Recording"));

    // Granted Playback device (id 11) toggles and emits TogglePeripheral.
    assert_eq!(
        click_id(&mut f, Id::unique(("work-peripheral-toggle", 11u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::TogglePeripheral {
                peripheral_id: 11,
                class: PeripheralClass::Playback,
                attach: false,
            }
        }]
    );

    // Ungranted USB device (id 13) is disabled and NEVER emits TogglePeripheral.
    let usb_btn = f
        .ctx
        .read_response(Id::unique(("work-peripheral-toggle", 13u64)))
        .unwrap();
    assert!(!usb_btn.enabled());
    assert!(click_id(&mut f, Id::unique(("work-peripheral-toggle", 13u64))).is_empty());

    // Clipboard read is granted; clipboard write is NOT granted.
    assert_eq!(
        click_id(&mut f, Id::unique(CLIPBOARD_READ_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetClipboardRead(false)
        }]
    );
    assert!(
        !f.ctx
            .read_response(Id::unique(CLIPBOARD_WRITE_ID))
            .unwrap()
            .enabled()
    );
    assert!(click_id(&mut f, Id::unique(CLIPBOARD_WRITE_ID)).is_empty());

    // Notifications and remember-identities opt-in emit typed intents.
    assert_eq!(
        click_id(&mut f, Id::unique(NOTIFICATIONS_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetNotifications(true)
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(REMEMBER_IDENTITIES_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetRememberIdentitiesOptIn(false)
        }]
    );
}

#[test]
fn clipboard_transfer_resume_requires_directional_clipboard_and_files_grants_in_ui() {
    let mut work = sample_work_state();
    work.grants.clipboard_read = true;
    work.grants.clipboard_write = false;
    work.grants.files_read = true;
    work.grants.files_write = false;
    work.transfers = vec![
        WorkFileTransfer {
            transfer_id: 91,
            name: "clip-download.bin".into(),
            direction: TransferDirection::Download,
            origin: TransferOrigin::Clipboard,
            bytes_done: 1,
            bytes_total: 2,
            status: TransferStatus::PausedResumable,
            integrity_verified: false,
            requires_fresh_consent: true,
            detail: None,
        },
        WorkFileTransfer {
            transfer_id: 92,
            name: "clip-upload.bin".into(),
            direction: TransferDirection::Upload,
            origin: TransferOrigin::Clipboard,
            bytes_done: 1,
            bytes_total: 2,
            status: TransferStatus::PausedResumable,
            integrity_verified: false,
            requires_fresh_consent: true,
            detail: None,
        },
        WorkFileTransfer {
            transfer_id: 93,
            name: "direct-upload.bin".into(),
            direction: TransferDirection::Upload,
            origin: TransferOrigin::Direct,
            bytes_done: 1,
            bytes_total: 2,
            status: TransferStatus::PausedResumable,
            integrity_verified: false,
            requires_fresh_consent: true,
            detail: None,
        },
    ];
    let mut f = work_frames(Some(work.clone()));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-resume", 91u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ResumeTransfer { transfer_id: 91 }
        }]
    );
    for id in [92u64, 93u64] {
        assert!(
            !f.ctx
                .read_response(Id::unique(("work-files-resume", id)))
                .unwrap()
                .enabled()
        );
        assert!(click_id(&mut f, Id::unique(("work-files-resume", id))).is_empty());
    }
    assert!(shows(
        &f,
        "To send clipboard files, connect with “Write clipboard” and “Write files” turned on."
    ));

    // Files write alone still cannot unlock clipboard upload; both directional grants are needed.
    work.grants.clipboard_write = true;
    work.grants.files_write = false;
    let mut f = work_frames(Some(work.clone()));
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert!(
        !f.ctx
            .read_response(Id::unique(("work-files-resume", 92u64)))
            .unwrap()
            .enabled()
    );
    assert!(shows(
        &f,
        "To send clipboard files, connect with “Write clipboard” and “Write files” turned on."
    ));
    work.grants.files_write = true;
    let mut f = work_frames(Some(work.clone()));
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-resume", 92u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ResumeTransfer { transfer_id: 92 }
        }]
    );

    // Clipboard download requires Clipboard read together with Files read.
    work.grants.clipboard_read = false;
    let mut f = work_frames(Some(work.clone()));
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert!(
        !f.ctx
            .read_response(Id::unique(("work-files-resume", 91u64)))
            .unwrap()
            .enabled()
    );
    assert!(shows(
        &f,
        "To receive clipboard files, connect with “Read clipboard” and “Read files” turned on."
    ));
    work.grants.clipboard_read = true;
    work.grants.files_read = false;
    let mut f = work_frames(Some(work));
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert!(
        !f.ctx
            .read_response(Id::unique(("work-files-resume", 91u64)))
            .unwrap()
            .enabled()
    );
    assert!(shows(
        &f,
        "To receive clipboard files, connect with “Read clipboard” and “Read files” turned on."
    ));
}

#[test]
fn displays_files_and_performance_sub_views_emit_typed_intents_and_enforce_constraints() {
    let mut work = sample_work_state();
    // Enable host-backed multi-display/quality/resource controls in this interaction test
    // (honest disabled defaults are verified separately below).
    work.capabilities.multi_display = true;
    work.capabilities.saved_layouts = true;
    work.capabilities.host_quality_controls = true;
    work.capabilities.host_resource_controls = true;
    work.viewers.clear();
    work.displays.push(WorkDisplayEntry {
        id: 2,
        label: "Work 2".into(),
        x: 2560,
        y: 0,
        width: 1080,
        height: 1920,
        scale_pct: 125,
        orientation: DisplayOrientation::Portrait,
        primary: false,
        refresh_hz: 60,
    });
    let mut f = work_frames(Some(work));
    let host = f.hosts.list[0].id;

    // 1. Displays sub-view
    f.l.work_ui.select_tab(WorkTab::Displays);
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(MATCH_CLIENT_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::MatchClientMonitors
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-displays-switch", 2u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SelectActiveDisplay { display_id: 2 }
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-displays-layout", "single-desk"))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ApplySavedLayout {
                layout_id: "single-desk".into()
            }
        }]
    );
    // Set display 1's scale and make display 2 the primary one, then apply.
    f.l.work_ui.display_draft[0].scale_pct = 125;
    click_id(&mut f, Id::unique(("work-display-primary", 2u64)));
    let apply_intents = click_id(&mut f, Id::unique(APPLY_DISPLAYS_ID));
    assert_eq!(apply_intents.len(), 1);
    match &apply_intents[0].intent {
        WorkIntent::ApplyDisplays {
            expected_revision,
            displays,
        } => {
            assert_eq!(*expected_revision, 7);
            assert_eq!(displays[0].scale_pct, 125);
            assert!(!displays[0].primary && displays[1].primary);
        }
        other => panic!("unexpected intent: {other:?}"),
    }

    // 2. Files sub-view
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-accept-offer", 55u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::AcceptFileOffer { offer_id: 55 }
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-browse-folder", "proj"))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::BrowseSharedFolder {
                folder_id: "proj".into()
            }
        }]
    );
    assert!(shows(
        &f,
        "Selected drive mounting is not yet supported by this host."
    ));
    // Mounts grant & drive_mounts capability are false -> mount button disabled & emits nothing.
    assert!(
        !f.ctx
            .read_response(Id::unique(("work-files-toggle-mount", "drive-d")))
            .unwrap()
            .enabled()
    );
    assert!(click_id(&mut f, Id::unique(("work-files-toggle-mount", "drive-d"))).is_empty());
    // Download transfer 77 has files_read grant -> Consent & resume emits ResumeTransfer.
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-resume", 77u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ResumeTransfer { transfer_id: 77 }
        }]
    );
    // Upload transfer 78 lacks files_write grant -> disabled & emits nothing, while Cancel works.
    assert!(
        !f.ctx
            .read_response(Id::unique(("work-files-resume", 78u64)))
            .unwrap()
            .enabled()
    );
    assert!(click_id(&mut f, Id::unique(("work-files-resume", 78u64))).is_empty());
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-cancel", 78u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::CancelTransfer { transfer_id: 78 }
        }]
    );

    // 3. Performance sub-view
    f.l.work_ui.select_tab(WorkTab::Performance);
    f.settle();
    assert!(shows(&f, "Second desktop session"));
    assert!(shows(
        &f,
        "Incompatible · Current decoder does not support exact 4:4:4 lossless output."
    ));
    // Lossless desktop is incompatible -> disabled and NEVER emits SetQualityMode(LosslessDesktop).
    assert!(
        !f.ctx
            .read_response(Id::unique(WorkQualityMode::LosslessDesktop.key()))
            .unwrap()
            .enabled()
    );
    assert!(click_id(&mut f, Id::unique(WorkQualityMode::LosslessDesktop.key())).is_empty());

    assert_eq!(
        click_id(
            &mut f,
            Id::unique(WorkQualityMode::Drawing3dLowLatency.key())
        ),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetQualityMode(WorkQualityMode::Drawing3dLowLatency)
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(BATTERY_SAVER_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetBatterySaver(true)
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(WorkResourceProfile::Custom.key())),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SetResourceProfile(WorkResourceProfile::Custom)
        }]
    );
    // Switch host state to Custom and verify ApplyCustomResourceCaps strips unenforced GPU cap.
    f.hosts.list[0]
        .native
        .work
        .as_mut()
        .unwrap()
        .resource_profile = WorkResourceProfile::Custom;
    f.settle();
    let cap_intents = click_id(&mut f, Id::unique(APPLY_CAPS_ID));
    assert_eq!(
        cap_intents,
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ApplyCustomResourceCaps(CustomResourceCaps {
                cpu_cap_pct: 60,
                bandwidth_mbps: 45,
                max_fps: 60,
                gpu_cap_pct: None,
                can_enforce_gpu_cap: false,
            })
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(RUN_DIAGNOSTICS_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::RunConnectionDiagnostics
        }]
    );
}

#[test]
fn subnav_supports_keyboard_arrow_navigation_across_all_work_tabs() {
    let mut f = work_frames(Some(sample_work_state()));
    assert_eq!(f.l.work_ui.tab, WorkTab::Overview);

    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(WorkTab::Overview.key())));
    f.settle();

    for expected in [
        WorkTab::Applications,
        WorkTab::Displays,
        WorkTab::Devices,
        WorkTab::Files,
        WorkTab::Performance,
        WorkTab::Overview,
    ] {
        f.press(Key::ArrowRight);
        assert_eq!(f.l.work_ui.tab, expected);
        assert_eq!(focused_id(&f), Some(Id::unique(expected.key())));
    }
    f.press(Key::ArrowLeft);
    assert_eq!(f.l.work_ui.tab, WorkTab::Performance);
}

#[test]
fn handoff_needs_an_unattached_requester_or_the_current_controller() {
    let mut work = sample_work_state();
    assert!(WorkToolbarState::from(&work).can_handoff);
    work.controller.as_mut().unwrap().is_self = false;
    assert!(WorkToolbarState::from(&work).can_handoff);
    work.viewers[0].is_self = true;
    assert!(
        WorkToolbarState::from(&work).can_handoff,
        "a viewer row marker must not override the authoritative local ticket role"
    );
    work.viewers[0].is_self = false;
    work.local_role = WorkRole::Viewer;
    assert!(!WorkToolbarState::from(&work).can_handoff);
    work.local_role = WorkRole::Control;
    work.controller = None;
    assert!(WorkToolbarState::from(&work).can_handoff);
    work.phase = WorkSessionPhase::Detached;
    assert!(!WorkToolbarState::from(&work).can_handoff);
}

#[test]
fn compact_toolbar_auto_hides_keeps_input_release_reachable_and_confirms_lifecycle_actions() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut toolbar = WorkToolbar::default();
    let state = WorkToolbarState::from(&sample_work_state());
    let mut time = 0.0;

    let run = |ctx: &egui::Context,
               toolbar: &mut WorkToolbar,
               state: &WorkToolbarState,
               time: &mut f64,
               events: Vec<egui::Event>|
     -> (Vec<WorkIntent>, Vec<String>) {
        *time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
            time: Some(*time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut intents = Vec::new();
        let output = ctx.run_ui(input, |_| {
            intents = toolbar.show(ctx, state);
        });
        let mut drawn = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut drawn);
        }
        let mut delta = output.textures_delta;
        delta.clear();
        (intents, drawn)
    };

    // Initially collapsed (auto-hidden), yet Release input and Reveal remain directly reachable.
    let (intents, _) = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    assert!(intents.is_empty());
    assert!(!toolbar.is_expanded(time));
    assert!(ctx.read_response(Id::unique(TOOLBAR_REVEAL_ID)).is_some());
    let release_rect = ctx
        .read_response(Id::unique(TOOLBAR_RELEASE_INPUT_ID))
        .expect("release input must remain reachable while collapsed")
        .rect;

    // Clicking Release input while collapsed immediately emits WorkIntent::ReleaseInput.
    let _ = run(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        vec![egui::Event::PointerMoved(release_rect.center())],
    );
    let _ = run(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        vec![egui::Event::PointerButton {
            pos: release_rect.center(),
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let (intents, _) = run(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        vec![egui::Event::PointerButton {
            pos: release_rect.center(),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert_eq!(intents, vec![WorkIntent::ReleaseInput]);

    // Programmatic keyboard/controller reveal expands the toolbar and focuses Release input.
    toolbar.reveal(time);
    let (_, drawn) = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    assert!(toolbar.is_expanded(time));
    assert!(drawn.iter().any(|t| t == "Sharing"));
    assert!(drawn.iter().any(|t| t == "Recording"));
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(Id::unique(TOOLBAR_RELEASE_INPUT_ID))
    );

    // Pressing Enter while Release input is focused emits ReleaseInput via keyboard/controller.
    let (intents, _) = run(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        tap_key(Key::Enter).to_vec(),
    );
    assert_eq!(intents, vec![WorkIntent::ReleaseInput]);

    // Helper to click a toolbar button by Id.
    let click_tb = |ctx: &egui::Context,
                    toolbar: &mut WorkToolbar,
                    state: &WorkToolbarState,
                    time: &mut f64,
                    id: Id|
     -> (Vec<WorkIntent>, Vec<String>) {
        let pos = ctx
            .read_response(id)
            .expect("toolbar widget exists")
            .rect
            .center();
        let _ = run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerMoved(pos)],
        );
        let _ = run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )
    };

    // What More holds: opens it with the pointer and uses the entry `key`.
    let pick_tb = |ctx: &egui::Context,
                   toolbar: &mut WorkToolbar,
                   state: &WorkToolbarState,
                   time: &mut f64,
                   key: &str|
     -> Vec<WorkIntent> {
        let more = Id::unique(TOOLBAR_MORE_ID);
        let (intents, _) = click_tb(ctx, toolbar, state, time, more);
        assert!(intents.is_empty(), "opening More does nothing");
        for _ in 0..2 {
            let _ = run(ctx, toolbar, state, time, Vec::new());
        }
        assert!(rows::menu_is_open(ctx));
        assert!(
            toolbar.hit_test_point(pos2(20.0, 700.0)),
            "a press beside the menu closes it and never reaches the PC"
        );
        let entry = (0..12)
            .map(|n| rows::menu_entry(more, n, key))
            .find(|id| ctx.read_response(*id).is_some())
            .unwrap_or_else(|| panic!("no {key} in More"));
        let (intents, _) = click_tb(ctx, toolbar, state, time, entry);
        assert!(!rows::menu_is_open(ctx), "a pick closes the menu");
        intents
    };

    // Pin toolbar, switch presentation, open viewers & remove viewer, handoff, disconnect.
    pick_tb(&ctx, &mut toolbar, &state, &mut time, TOOLBAR_PIN_ID);
    assert!(toolbar.pinned);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        None,
        "after a pick with the pointer the keys go to the PC again"
    );
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_MODE_APPS_ID),
    );
    assert_eq!(
        intents,
        vec![WorkIntent::SwitchPresentation(PresentationMode::AppWindows)]
    );
    let _ = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_VIEWERS_ID),
    );
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(("work-toolbar-remove-viewer", 9u64)),
    );
    assert_eq!(intents, vec![WorkIntent::RemoveViewer { visit_id: 9 }]);
    let intents = pick_tb(&ctx, &mut toolbar, &state, &mut time, TOOLBAR_HANDOFF_ID);
    assert!(intents.is_empty());
    assert!(toolbar.has_open_dialog());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(Id::unique(TOOLBAR_HANDOFF_CANCEL_ID))
    );
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_HANDOFF_CONFIRM_ID),
    );
    assert_eq!(intents, vec![WorkIntent::Handoff]);
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_DISCONNECT_ID),
    );
    assert_eq!(intents, vec![WorkIntent::Disconnect]);

    // Leave says on hover that Work keeps running.
    let disconnect = ctx
        .read_response(Id::unique(TOOLBAR_DISCONNECT_ID))
        .expect("Leave is on the line")
        .rect
        .center();
    let hover = vec![egui::Event::PointerMoved(disconnect)];
    let mut said = run(&ctx, &mut toolbar, &state, &mut time, hover).1;
    for _ in 0..15 {
        said = run(&ctx, &mut toolbar, &state, &mut time, Vec::new()).1;
    }
    assert!(
        said.iter()
            .any(|t| t.contains("Leaves the second desktop running on the PC.")),
        "{said:?}"
    );

    // Restart & End from toolbar require confirmation dialogs with Cancel focused by default.
    let intents = pick_tb(&ctx, &mut toolbar, &state, &mut time, TOOLBAR_RESTART_ID);
    assert!(intents.is_empty());
    assert!(toolbar.has_open_dialog());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(Id::unique(WORK_DIALOG_CANCEL_ID))
    );
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(WORK_DIALOG_CONFIRM_RESTART_ID),
    );
    assert_eq!(
        intents,
        vec![WorkIntent::RestartConfirmed {
            expected_generation: 42,
            expected_revision: 7,
        }]
    );

    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_END_ID),
    );
    assert!(intents.is_empty());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    let (intents, _) = click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(WORK_DIALOG_CONFIRM_END_ID),
    );
    assert_eq!(
        intents,
        vec![WorkIntent::EndConfirmed {
            expected_generation: 42,
            expected_revision: 7,
        }]
    );

    // Unpinning and advancing time past auto_hide_delay_secs auto-hides the toolbar again.
    pick_tb(&ctx, &mut toolbar, &state, &mut time, TOOLBAR_PIN_ID);
    click_tb(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        Id::unique(TOOLBAR_VIEWERS_ID),
    );
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    time += toolbar.auto_hide_delay_secs + 1.0;
    let _ = run(
        &ctx,
        &mut toolbar,
        &state,
        &mut time,
        vec![egui::Event::PointerMoved(pos2(640.0, 500.0))],
    );
    assert!(!toolbar.is_expanded(time));
}

fn rich_work_preview_state() -> WorkHostState {
    let mut work = sample_work_state();
    // V3: Honest 8.0 single-panel host preview with localized default readiness/diagnostics,
    // real unavailable-capability badges, single primary display at (0, 0), proper peripheral
    // classes (USB = 3D SpaceMouse, SecurityKey = YubiKey 5C NFC), and write-only share example.
    work.readiness.checks.clear();
    work.readiness.session_provider.clear();
    work.grants.terminal = true;
    work.grants.clipboard_write = true;
    work.grants.files_write = true;
    work.grants.mounts = false;
    work.grants.peripherals.insert(PeripheralClass::Usb);
    work.grants.peripherals.insert(PeripheralClass::Tablet);
    work.grants.peripherals.insert(PeripheralClass::SecurityKey);
    work.presentation = PresentationMode::AppWindows;
    work.controller.as_mut().unwrap().since_label = "Connected".into();
    work.viewers[0].since_label = "Connected".into();
    work.viewer_choices = crate::ui::work::ViewerChoices::Devices(
        [("Tablet", false), ("Office laptop", true)]
            .into_iter()
            .enumerate()
            .map(
                |(index, (name, invited))| rubylight_native_api::workstation::ViewerInvitee {
                    name: name.into(),
                    invited,
                    device: format!("preview-device-{index}"),
                },
            )
            .collect(),
    );
    work.device_settings.clipboard_write_enabled = true;
    work.recent_workspaces = vec![
        RecentWorkspaceSummary {
            key: "ws-dev".into(),
            name: "Rust Backend".into(),
            template: Template::Development,
            apps: 3,
            displays: 1,
        },
        RecentWorkspaceSummary {
            key: "ws-design".into(),
            name: "Design Review".into(),
            template: Template::Creative,
            apps: 2,
            displays: 1,
        },
        RecentWorkspaceSummary {
            key: "ws-docs".into(),
            name: "Quarterly Docs".into(),
            template: Template::Office,
            apps: 2,
            displays: 1,
        },
    ];
    work.apps.push(WorkAppEntry {
        app_id: 104,
        name: "Krita Studio".into(),
        category: "Creative".into(),
        pinned: true,
        state: AppLaunchState::Running,
        presentation: Some(1),
        handoff: AppHandoffPolicy::SeparateInstanceOnly,
        can_create_shortcut: false,
    });
    work.peripherals.push(WorkPeripheralDevice {
        id: 14,
        class: PeripheralClass::Tablet,
        name: "Wacom Intuos Pro".into(),
        attached: true,
        active_recording: false,
        remembered: true,
    });
    work.peripherals.push(WorkPeripheralDevice {
        id: 15,
        class: PeripheralClass::SecurityKey,
        name: "YubiKey 5C NFC".into(),
        attached: true,
        active_recording: false,
        remembered: false,
    });
    work.shared_folders = vec![
        WorkSharedFolder {
            id: "1".into(),
            share_id: 1,
            name: "Projects".into(),
            read_only: false,
            mounted: false,
        },
        WorkSharedFolder {
            id: "2".into(),
            share_id: 2,
            name: "Design Assets".into(),
            read_only: true,
            mounted: false,
        },
    ];
    work.file_browser = WorkFileBrowserState {
        active_share_id: Some(1),
        active_share_name: "Projects".into(),
        active_share_read_only: false,
        breadcrumbs: vec![WorkBrowseBreadcrumb {
            entry_id: Some(10),
            label: "releases".into(),
        }],
        entries: vec![
            WorkBrowseEntry {
                entry_id: 11,
                name: "wave-19".into(),
                is_dir: true,
                size_bytes: 0,
                version: 1,
                modified_label: "2026-12-17".into(),
                has_sha256: false,
            },
            WorkBrowseEntry {
                entry_id: 12,
                name: "architecture-spec.pdf".into(),
                is_dir: false,
                size_bytes: 4_820_992,
                version: 3,
                modified_label: "2026-12-17 18:40".into(),
                has_sha256: true,
            },
            WorkBrowseEntry {
                entry_id: 13,
                name: "release-notes.md".into(),
                is_dir: false,
                size_bytes: 18_432,
                version: 2,
                modified_label: "2026-12-17 19:05".into(),
                has_sha256: true,
            },
        ],
        next_cursor: Some("page-2".into()),
        loading: false,
        error: None,
        policy_revision: 5,
    };
    work.transfers = vec![
        WorkFileTransfer {
            transfer_id: 76,
            name: "build-artifacts.zip".into(),
            direction: TransferDirection::Download,
            origin: TransferOrigin::Direct,
            bytes_done: 18 * 1024 * 1024,
            bytes_total: 24 * 1024 * 1024,
            status: TransferStatus::InProgress,
            integrity_verified: false,
            requires_fresh_consent: false,
            detail: None,
        },
        WorkFileTransfer {
            transfer_id: 77,
            name: "archive.tar.zst".into(),
            direction: TransferDirection::Download,
            origin: TransferOrigin::Direct,
            bytes_done: 512 * 1024,
            bytes_total: 2 * 1024 * 1024,
            status: TransferStatus::PausedResumable,
            integrity_verified: false,
            requires_fresh_consent: true,
            detail: None,
        },
        WorkFileTransfer {
            transfer_id: 78,
            name: "design-mockups.png".into(),
            direction: TransferDirection::Upload,
            origin: TransferOrigin::Direct,
            bytes_done: 3 * 1024 * 1024,
            bytes_total: 3 * 1024 * 1024,
            status: TransferStatus::CompletedVerified,
            integrity_verified: true,
            requires_fresh_consent: false,
            detail: None,
        },
    ];
    work
}

#[test]
fn desktop_presentation_switch_confirms_when_viewers_watch_and_switches_cleanly_otherwise() {
    let mut work = rich_work_preview_state();
    work.presentation = PresentationMode::AppWindows;
    let mut f = work_frames(Some(work));
    let host = f.hosts.list[0].id;

    // Overview: clicking Full Desktop while viewers are attached opens confirmation dialog with Cancel focused.
    assert!(click_id(&mut f, choice_id(Id::unique(OVERVIEW_MODE_ID), 0)).is_empty());
    assert!(matches!(
        f.l.work_ui.dialog.active(),
        Some(WorkDialog::ConfirmDesktopSharing {
            viewer_count: 1,
            expected_generation: 42,
            expected_revision: 7,
            ..
        })
    ));
    assert_eq!(focused_id(&f), Some(Id::unique(WORK_DIALOG_CANCEL_ID)));
    assert_eq!(
        click_id(&mut f, Id::unique(WORK_DIALOG_CONFIRM_DESKTOP_SHARING_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ConfirmDesktopSwitch {
                target: PresentationMode::Desktop,
                expected_generation: 42,
                expected_revision: 7,
                viewer_visit_ids: vec![9],
                reauthorize_viewers: false,
            },
        }]
    );

    // B5: ConfirmDesktopSharing ALSO exposes explicit "Keep & reauthorize listed viewers"
    // (`reauthorize_viewers: true`) alongside "Disconnect viewers & switch"!
    assert!(click_id(&mut f, choice_id(Id::unique(OVERVIEW_MODE_ID), 0)).is_empty());
    assert!(matches!(
        f.l.work_ui.dialog.active(),
        Some(WorkDialog::ConfirmDesktopSharing {
            viewer_count: 1,
            ..
        })
    ));
    assert_eq!(focused_id(&f), Some(Id::unique(WORK_DIALOG_CANCEL_ID)));
    assert_eq!(
        click_id(
            &mut f,
            Id::unique(WORK_DIALOG_REAUTHORIZE_DESKTOP_SHARING_ID)
        ),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ConfirmDesktopSwitch {
                target: PresentationMode::Desktop,
                expected_generation: 42,
                expected_revision: 7,
                viewer_visit_ids: vec![9],
                reauthorize_viewers: true,
            },
        }]
    );

    // Applications tab: same safety confirmation when viewers are watching.
    f.l.work_ui.select_tab(WorkTab::Applications);
    f.settle();
    assert!(click_id(&mut f, choice_id(Id::unique(APPS_MODE_ID), 0)).is_empty());
    assert!(matches!(
        f.l.work_ui.dialog.active(),
        Some(WorkDialog::ConfirmDesktopSharing { .. })
    ));
    f.press(Key::Escape);
    assert!(!f.l.work_ui.has_open_dialog());

    // Without viewers, switching to Full Desktop emits directly without modal friction.
    f.hosts.list[0]
        .native
        .work
        .as_mut()
        .unwrap()
        .viewers
        .clear();
    f.l.work_ui.select_tab(WorkTab::Overview);
    f.settle();
    assert_eq!(
        click_id(&mut f, choice_id(Id::unique(OVERVIEW_MODE_ID), 0)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SwitchPresentation(PresentationMode::Desktop),
        }]
    );
    f.hosts.list[0].native.work.as_mut().unwrap().presentation = PresentationMode::Desktop;
    f.settle();
    assert_eq!(
        click_id(&mut f, choice_id(Id::unique(OVERVIEW_MODE_ID), 1)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::SwitchPresentation(PresentationMode::AppWindows),
        }]
    );
}

#[test]
fn displays_arrangement_editor_devices_mic_mute_and_files_browser_emit_typed_intents() {
    let mut f = work_frames(Some(rich_work_preview_state()));
    let host = f.hosts.list[0].id;

    // 1. Displays (M1): single-panel Decision 1A notice shown, resolution & orientation swap cleanly!
    f.l.work_ui.select_tab(WorkTab::Displays);
    f.settle();
    assert!(shows(&f, "This PC supports one virtual display on the second desktop."));
    choose(&mut f, "2560 × 1440", "3840 × 2160");
    choose(&mut f, "Landscape", "Portrait");
    let apply = click_id(&mut f, Id::unique(APPLY_DISPLAYS_ID));
    assert_eq!(apply.len(), 1);
    match &apply[0].intent {
        WorkIntent::ApplyDisplays { displays, .. } => {
            assert_eq!(displays.len(), 1);
            // 2560x1440 -> 3840x2160 Landscape, then turned to Portrait swaps to 2160x3840!
            assert_eq!((displays[0].width, displays[0].height), (2160, 3840));
            assert_eq!(displays[0].orientation, DisplayOrientation::Portrait);
            assert_eq!((displays[0].x, displays[0].y), (0, 0));
            assert!(displays[0].primary);
            assert!(displays[0].width.is_multiple_of(2));
        }
        other => panic!("unexpected intent: {other:?}"),
    }

    // 2. Devices: mute toggle & RGBA image capability badge.
    f.l.work_ui.select_tab(WorkTab::Devices);
    f.settle();
    assert!(says(&f, "RGBA images · 32 MiB"));
    assert!(shows(&f, "Sharing active"));
    assert_eq!(
        click_id(&mut f, Id::unique(MIC_MUTE_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::ToggleMicrophoneMute,
        }]
    );

    // 3. Files: refresh shares, navigate folder, download, upload, load more, and pause transfer.
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert_eq!(
        click_id(&mut f, Id::unique(FILES_REFRESH_SHARES_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::RefreshSharedFolders,
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-open-dir", 11u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::BrowseDirectory {
                share_id: 1,
                parent_entry: Some(11),
                cursor: None,
            },
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-download", 12u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::DownloadSharedFile {
                share_id: 1,
                entry_id: 12,
                name: "architecture-spec.pdf".into(),
            },
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(FILES_UPLOAD_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::UploadFilesToShare {
                share_id: 1,
                parent_entry: Some(10),
            },
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(FILES_LOAD_MORE_ID)),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::BrowseDirectory {
                share_id: 1,
                parent_entry: Some(10),
                cursor: Some("page-2".into()),
            },
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-pause", 76u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::PauseTransfer { transfer_id: 76 },
        }]
    );
}

#[test]
fn a_folder_page_without_entries_is_not_an_empty_folder_while_more_follow() {
    let mut work = rich_work_preview_state();
    work.file_browser.entries.clear();
    let mut last = work.clone();
    last.file_browser.next_cursor = None;
    for (work, empty) in [(work, false), (last, true)] {
        let mut f = work_frames(Some(work));
        f.l.work_ui.select_tab(WorkTab::Files);
        f.settle();
        assert_eq!(shows(&f, "This folder is empty."), empty);
        assert_eq!(
            f.ctx
                .read_response(Id::unique(FILES_LOAD_MORE_ID))
                .is_some(),
            !empty
        );
    }
}

#[test]
fn toolbar_quick_access_mic_mute_and_desktop_sharing_confirmation_work() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut toolbar = WorkToolbar::default();
    let work = rich_work_preview_state();
    let state = WorkToolbarState::from(&work);
    assert_eq!(state.input_release_shortcut, "Ctrl+Alt+Shift+R");
    assert!(state.mic_active);
    assert!(state.playback_active);
    assert!(state.clipboard_active);
    assert_eq!(state.active_transfers, 2);

    let mut time = 0.0;
    toolbar.pinned = true;
    let run = |ctx: &egui::Context,
               toolbar: &mut WorkToolbar,
               state: &WorkToolbarState,
               time: &mut f64,
               events: Vec<egui::Event>|
     -> Vec<WorkIntent> {
        *time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
            time: Some(*time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut intents = Vec::new();
        let output = ctx.run_ui(input, |_| {
            intents = toolbar.show(ctx, state);
        });
        let mut delta = output.textures_delta;
        delta.clear();
        intents
    };
    let click_tb = |ctx: &egui::Context,
                    toolbar: &mut WorkToolbar,
                    state: &WorkToolbarState,
                    time: &mut f64,
                    id: Id|
     -> Vec<WorkIntent> {
        let pos = ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("toolbar widget {id:?} missing"))
            .rect
            .center();
        let _ = run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerMoved(pos)],
        );
        let _ = run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        run(
            ctx,
            toolbar,
            state,
            time,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        )
    };

    for _ in 0..4 {
        let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    }
    assert_eq!(
        click_tb(
            &ctx,
            &mut toolbar,
            &state,
            &mut time,
            Id::unique(TOOLBAR_MIC_MUTE_ID)
        ),
        vec![WorkIntent::ToggleMicrophoneMute]
    );
    assert_eq!(
        click_tb(
            &ctx,
            &mut toolbar,
            &state,
            &mut time,
            Id::unique(TOOLBAR_FILES_ID)
        ),
        vec![WorkIntent::OpenWorkTab(WorkTab::Files)]
    );
    assert_eq!(
        click_tb(
            &ctx,
            &mut toolbar,
            &state,
            &mut time,
            Id::unique(TOOLBAR_CLIPBOARD_ID)
        ),
        vec![WorkIntent::OpenWorkTab(WorkTab::Devices)]
    );

    // Switching from AppWindows to Desktop while viewers are attached triggers ConfirmDesktopSharing.
    assert!(
        click_tb(
            &ctx,
            &mut toolbar,
            &state,
            &mut time,
            Id::unique(TOOLBAR_MODE_DESKTOP_ID)
        )
        .is_empty()
    );
    assert!(matches!(
        toolbar.active_dialog(),
        Some(WorkDialog::ConfirmDesktopSharing {
            viewer_count: 1,
            ..
        })
    ));
    for _ in 0..3 {
        let _ = run(&ctx, &mut toolbar, &state, &mut time, Vec::new());
    }
    assert_eq!(
        click_tb(
            &ctx,
            &mut toolbar,
            &state,
            &mut time,
            Id::unique(WORK_DIALOG_CONFIRM_DESKTOP_SHARING_ID)
        ),
        vec![WorkIntent::ConfirmDesktopSwitch {
            target: PresentationMode::Desktop,
            expected_generation: 42,
            expected_revision: 7,
            viewer_visit_ids: vec![9],
            reauthorize_viewers: false,
        }]
    );
}

/// The toolbar pinned open with everything on it, in a window `size` large: its place and its words.
fn open_toolbar(
    state: &WorkToolbarState,
    lang: crate::strings::Lang,
    size: egui::Vec2,
) -> (egui::Context, WorkToolbar, Vec<String>) {
    crate::theme::own_palette();
    crate::strings::set(lang);
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    crate::theme::fonts_for(&ctx, lang);
    let mut toolbar = WorkToolbar::default();
    toolbar.pinned = true;
    let mut drawn = Vec::new();
    for n in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(f64::from(n) * 0.1),
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            let _ = toolbar.show(&ctx, state);
        });
        output.textures_delta.clear();
        drawn.clear();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut drawn);
        }
    }
    crate::strings::set(crate::strings::Lang::En);
    (ctx, toolbar, drawn)
}

#[test]
fn the_toolbar_is_one_line_in_every_language_and_window() {
    use crate::strings::{Lang, translate};

    let mut state = WorkToolbarState::from(&rich_work_preview_state());
    assert!(state.sharing_active && state.recording_active && state.playback_active);
    for lang in Lang::all() {
        for (width, muted) in [
            (1920.0, false),
            (1280.0, false),
            (1280.0, true),
            (720.0, false),
            (320.0, true),
        ] {
            state.mic_muted = muted;
            let (ctx, toolbar, drawn) = open_toolbar(&state, lang, vec2(width, 720.0));
            let bar = toolbar.last_area_rect().expect("the toolbar is drawn");
            assert!(
                bar.height() < 80.0 && bar.left() >= 0.0 && bar.right() <= width,
                "{lang:?} at {width}: {bar:?}"
            );
            for id in [
                TOOLBAR_RELEASE_INPUT_ID,
                TOOLBAR_MORE_ID,
                TOOLBAR_DISCONNECT_ID,
            ] {
                let place = ctx.read_response(Id::unique(id)).expect(id).rect;
                assert!(bar.contains_rect(place), "{lang:?} at {width}: {id}");
            }
            if width >= 1280.0 {
                let short = translate(lang, "Release input");
                let long = translate(lang, "Release input ({})")
                    .replace("{}", &state.input_release_shortcut);
                let says = drawn.iter().any(|t| *t == short || *t == long);
                assert!(says, "{lang:?} at {width}: {drawn:?}");
            }
        }
    }
    state.mic_muted = false;
    let (_, _, drawn) = open_toolbar(&state, Lang::En, vec2(1280.0, 720.0));
    for words in ["Desktop", "App windows", "Leave", "End second desktop", "Recording"] {
        assert!(drawn.iter().any(|t| t == words), "{words}: {drawn:?}");
    }
}

#[test]
fn more_opened_with_keys_gives_the_focus_back_and_holds_what_has_no_room() {
    let state = WorkToolbarState::from(&rich_work_preview_state());
    let size = vec2(320.0, 640.0);
    let (ctx, mut toolbar, _) = open_toolbar(&state, crate::strings::Lang::En, size);
    let more = Id::unique(TOOLBAR_MORE_ID);
    let mut time = 1.0;
    let mut run = |toolbar: &mut WorkToolbar, events: Vec<egui::Event>| {
        time += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(time),
            events,
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            let _ = toolbar.show(&ctx, &state);
        });
        output.textures_delta.clear();
    };
    ctx.memory_mut(|m| m.request_focus(more));
    run(&mut toolbar, Vec::new());
    run(&mut toolbar, tap_key(Key::Enter).to_vec());
    for _ in 0..2 {
        run(&mut toolbar, Vec::new());
    }
    assert!(rows::menu_is_open(&ctx));
    for key in [
        TOOLBAR_FILES_ID,
        TOOLBAR_CLIPBOARD_ID,
        TOOLBAR_VIEWERS_ID,
        TOOLBAR_HANDOFF_ID,
        TOOLBAR_RESTART_ID,
        TOOLBAR_PIN_ID,
    ] {
        let on_line = ctx.read_response(Id::unique(key)).is_some();
        let in_menu = (0..12).any(|n| ctx.read_response(rows::menu_entry(more, n, key)).is_some());
        assert!(in_menu && !on_line, "{key} is in More");
    }
    run(&mut toolbar, tap_key(Key::Escape).to_vec());
    run(&mut toolbar, Vec::new());
    assert!(!rows::menu_is_open(&ctx));
    assert_eq!(ctx.memory(|m| m.focused()), Some(more));

    // A menu never outlives the attachment it was opened for.
    run(&mut toolbar, tap_key(Key::Enter).to_vec());
    assert!(rows::menu_is_open(&ctx));
    toolbar.reset_for_attachment();
    run(&mut toolbar, Vec::new());
    assert!(!rows::menu_is_open(&ctx));
}

#[test]
fn the_work_window_says_when_no_window_is_open_and_when_typing_does_not_arrive() {
    const LOST: &str = "Your typing doesn’t reach this window right now. Click into it to go on.";
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut toolbar = WorkToolbar::default();
    for (no_window, lost) in [(false, false), (true, false), (true, true), (false, true)] {
        let state = WorkToolbarState {
            picture_note: no_window.then_some(NO_WINDOW_OPEN),
            typing_note: lost.then_some(LOST),
            ..WorkToolbarState::from(&rich_work_preview_state())
        };
        let (mut inks, mut inks_lost) = (Vec::new(), Vec::new());
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |_| {
                let _ = toolbar.show(&ctx, &state);
            });
            output.textures_delta.clear();
            inks.clear();
            inks_lost.clear();
            for clipped in &output.shapes {
                galley_inks(&clipped.shape, "No window open on the second desktop", &mut inks);
                galley_inks(&clipped.shape, LOST, &mut inks_lost);
            }
        }
        assert_eq!((!inks.is_empty(), !inks_lost.is_empty()), (no_window, lost));
    }
}

/// The toolbar over a single window of a program.
struct OneWindow {
    ctx: egui::Context,
    toolbar: WorkToolbar,
    state: WorkToolbarState,
    size: egui::Vec2,
    now: f64,
}

impl OneWindow {
    fn new(size: egui::Vec2) -> Self {
        crate::theme::own_palette();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let state = WorkToolbarState::from(&rich_work_preview_state());
        assert_eq!(state.presentation, PresentationMode::AppWindows);
        let mut one = Self {
            ctx,
            toolbar: WorkToolbar::default(),
            state,
            size,
            now: 0.0,
        };
        for _ in 0..3 {
            let _ = one.pass(Vec::new());
        }
        one
    }

    fn pass(&mut self, events: Vec<egui::Event>) -> Vec<WorkIntent> {
        self.now += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.now),
            events,
            focused: true,
            ..Default::default()
        };
        let mut intents = Vec::new();
        let mut output = self.ctx.run_ui(input, |_| {
            intents = self.toolbar.show(&self.ctx, &self.state);
        });
        output.textures_delta.clear();
        intents
    }

    fn wait(&mut self, secs: f64) {
        for _ in 0..(secs * 10.0).round() as usize {
            assert_eq!(self.pass(Vec::new()), []);
        }
    }

    fn move_to(&mut self, pos: Pos2) {
        assert_eq!(self.pass(vec![egui::Event::PointerMoved(pos)]), []);
    }

    fn click(&mut self, id: &str) -> Vec<WorkIntent> {
        let pos = self.place(id).unwrap_or_else(|| panic!("no {id}")).center();
        assert!(self.toolbar.takes_pointer(&self.ctx, pos), "{id}");
        self.move_to(pos);
        let mut intents = Vec::new();
        for pressed in [true, false] {
            intents.extend(self.pass(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]));
        }
        // What opens takes its size in one pass and its place in the next, and egui names the place a
        // pass late.
        self.wait(0.3);
        intents
    }

    fn place(&self, id: &str) -> Option<Rect> {
        let last = self.ctx.read_response(Id::unique(id))?;
        let bar = self.toolbar.last_area_rect()?;
        bar.contains_rect(last.rect).then_some(last.rect)
    }

    /// Only the arrow shows, and it has the keys of nobody.
    fn is_arrow(&self) -> bool {
        let area = self.toolbar.last_area_rect().expect("the toolbar is drawn");
        area.height() <= 14.5
            && area.width() <= 48.0
            && area.top() == 0.0
            && !self.toolbar.is_expanded(self.now)
            && !self.ctx.egui_wants_keyboard_input()
    }
}

#[test]
fn a_single_window_keeps_everything_but_the_arrow_for_the_program() {
    // A form (nightjar's own case), a message, small and large programs.
    for (width, height) in [
        (624.0, 441.0),
        (320.0, 180.0),
        (400.0, 300.0),
        (1280.0, 720.0),
        (1920.0, 1080.0),
    ] {
        let mut one = OneWindow::new(vec2(width, height));
        // A note is only read. What lies under it still gets its press.
        one.state.picture_note = Some(NO_WINDOW_OPEN);
        one.state.agent_feedback = Some(("The PC refused it".to_owned(), true));
        one.wait(0.3);
        assert!(one.is_arrow(), "{width}x{height}");
        let arrow = one.toolbar.last_area_rect().unwrap();
        let mut taken = 0;
        for y in 0..(height as usize) {
            for x in (0..(width as usize)).step_by(4) {
                let at = pos2(x as f32 + 0.5, y as f32 + 0.5);
                if one.toolbar.takes_pointer(&one.ctx, at) {
                    assert!(
                        arrow.contains(at),
                        "{width}x{height}: {at:?} is the program's"
                    );
                    taken += 1;
                }
            }
        }
        assert!(taken > 0, "the arrow takes a press");
        // The title is on the left. A message has one button on the right, other windows three.
        let buttons = if width < 477.0 { 47.0 } else { 141.0 };
        assert!(
            arrow.left() >= width * 0.4 && arrow.right() <= width - buttons,
            "{width}x{height}: {arrow:?}"
        );
    }
}

#[test]
fn the_arrow_opens_with_a_press_and_comes_back_after_use() {
    let mut one = OneWindow::new(vec2(624.0, 441.0));
    // Below the open toolbar.
    let field = pos2(200.0, 200.0);

    // The pointer on its way to the title bar opens nothing.
    one.move_to(one.toolbar.last_area_rect().unwrap().center());
    one.wait(5.0);
    assert!(one.is_arrow(), "it opens with a press only");

    // A press opens it and leaves the keys to the PC.
    assert_eq!(one.click(TOOLBAR_REVEAL_ID), []);
    assert!(one.toolbar.is_expanded(one.now));
    assert!(!one.ctx.egui_wants_keyboard_input());
    let bar = one.toolbar.last_area_rect().unwrap();
    assert!(bar.left() >= 0.0 && bar.right() <= 624.0, "{bar:?}");
    assert_eq!(
        one.click(TOOLBAR_RELEASE_INPUT_ID),
        [WorkIntent::ReleaseInput]
    );
    assert!(one.is_arrow(), "it was used");

    // It stays while the pointer is on it, and a while longer.
    let _ = one.click(TOOLBAR_REVEAL_ID);
    one.move_to(
        one.place(TOOLBAR_FILES_ID)
            .expect("Files has room")
            .center(),
    );
    one.wait(10.0);
    assert!(one.toolbar.is_expanded(one.now));
    one.move_to(field);
    one.wait(3.0);
    assert!(one.toolbar.is_expanded(one.now));
    one.wait(1.0);
    assert!(one.is_arrow());

    // A finger is nowhere once it lifts.
    let _ = one.click(TOOLBAR_REVEAL_ID);
    let _ = one.pass(vec![egui::Event::PointerGone]);
    one.wait(4.0);
    assert!(one.is_arrow());

    // The microphone's button shows what it did. A press in the program ends it at once.
    let _ = one.click(TOOLBAR_REVEAL_ID);
    if one.place(TOOLBAR_MIC_MUTE_ID).is_some() {
        assert_eq!(
            one.click(TOOLBAR_MIC_MUTE_ID),
            [WorkIntent::ToggleMicrophoneMute]
        );
        assert!(one.toolbar.is_expanded(one.now));
    }
    one.move_to(field);
    assert!(!one.toolbar.takes_pointer(&one.ctx, field));
    assert!(one.toolbar.make_room(&one.ctx));
    let _ = one.pass(Vec::new());
    assert!(one.is_arrow());
    assert!(!one.toolbar.make_room(&one.ctx), "nothing was open");

    // Pinned it stays, whatever is used or pressed.
    one.toolbar.toggle_pin();
    let _ = one.pass(Vec::new());
    let _ = one.pass(Vec::new());
    let _ = one.click(TOOLBAR_RELEASE_INPUT_ID);
    let _ = one.toolbar.make_room(&one.ctx);
    one.move_to(field);
    one.wait(10.0);
    assert!(one.toolbar.is_expanded(one.now));
    assert!(one.place(TOOLBAR_RELEASE_INPUT_ID).is_some());
}

#[test]
fn who_watches_and_a_question_close_with_the_toolbar_over_a_single_window() {
    let mut one = OneWindow::new(vec2(1280.0, 720.0));
    let away = pos2(200.0, 600.0);
    let _ = one.click(TOOLBAR_REVEAL_ID);
    let line = one.toolbar.last_area_rect().unwrap().height();
    let _ = one.click(TOOLBAR_VIEWERS_ID);
    one.wait(0.3);
    let list = one.toolbar.last_area_rect().unwrap().height();
    assert!(list > line + 20.0, "{list} after {line}");
    one.move_to(away);
    one.wait(4.0);
    assert!(one.is_arrow(), "the list goes with it");
    let _ = one.click(TOOLBAR_REVEAL_ID);
    one.wait(0.3);
    assert_eq!(one.toolbar.last_area_rect().unwrap().height(), line);

    let _ = one.click(TOOLBAR_END_ID);
    one.move_to(away);
    one.wait(10.0);
    assert!(
        one.toolbar.has_open_dialog(),
        "a question waits for its answer"
    );
    assert!(!one.toolbar.make_room(&one.ctx));
    one.toolbar.close_dialog();
    one.wait(0.3);
    assert!(one.is_arrow());
}

#[test]
fn the_keyboard_reaches_everything_on_the_toolbar_of_a_single_window() {
    let mut one = OneWindow::new(vec2(1280.0, 720.0));
    one.wait(60.0);
    one.toolbar.offer_keys();
    one.wait(0.3);
    let focused = |one: &OneWindow| one.ctx.memory(|m| m.focused());
    assert_eq!(focused(&one), Some(Id::unique(TOOLBAR_RELEASE_INPUT_ID)));

    let mut missing: std::collections::BTreeSet<&str> = [
        TOOLBAR_RELEASE_INPUT_ID,
        TOOLBAR_MODE_DESKTOP_ID,
        TOOLBAR_MODE_APPS_ID,
        TOOLBAR_MIC_MUTE_ID,
        TOOLBAR_FILES_ID,
        TOOLBAR_CLIPBOARD_ID,
        TOOLBAR_VIEWERS_ID,
        TOOLBAR_MORE_ID,
        TOOLBAR_DISCONNECT_ID,
        TOOLBAR_END_ID,
    ]
    .into();
    for _ in 0..missing.len() {
        let at = focused(&one).expect("the keys stay on the toolbar");
        missing.retain(|id| Id::unique(id) != at);
        // Slower than the toolbar closes by itself.
        one.wait(4.0);
        // What the right side of the pad and the stick send, too.
        let _ = one.pass(tap_key(Key::ArrowRight).to_vec());
        let _ = one.pass(Vec::new());
    }
    assert!(missing.is_empty(), "not reached: {missing:?}");

    let _ = one.pass(tap_key(Key::Escape).to_vec());
    let _ = one.pass(Vec::new());
    assert!(one.is_arrow(), "Escape closes it");

    // The keys are the PC's again once the person goes on there.
    one.toolbar.offer_keys();
    one.wait(0.3);
    assert!(one.ctx.egui_wants_keyboard_input());
    assert!(one.toolbar.make_room(&one.ctx));
    let _ = one.pass(Vec::new());
    assert!(one.is_arrow());
}

#[test]
fn the_full_desktop_keeps_its_toolbar() {
    let mut one = OneWindow::new(vec2(1280.0, 720.0));
    one.state.presentation = PresentationMode::Desktop;
    one.wait(4.0);
    for id in [TOOLBAR_REVEAL_ID, TOOLBAR_RELEASE_INPUT_ID] {
        assert!(one.place(id).is_some_and(|at| at.height() >= 47.9), "{id}");
    }
    let handle = one.toolbar.last_area_rect().unwrap();
    assert_eq!(handle.top(), 8.0);
    assert!((handle.center().x - 640.0).abs() <= 1.0);
    assert!(one.toolbar.takes_pointer(&one.ctx, pos2(20.0, 5.0)));
    one.toolbar.offer_keys();
    assert!(!one.toolbar.make_room(&one.ctx));
    one.wait(0.3);
    assert!(!one.toolbar.is_expanded(one.now));
    // The way to the upper edge opens it.
    one.move_to(pos2(20.0, 5.0));
    assert!(one.toolbar.is_expanded(one.now));
}

#[test]
fn v2_toolbar_48dp_targets_progress_bar_contrast_and_h7_write_only_share_upload() {
    use crate::config::Theme;

    // 1. V2: Every interactive toolbar button meets >= 48dp hit target height.
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut toolbar = WorkToolbar::default();
    toolbar.pinned = true;
    let state = WorkToolbarState::from(&rich_work_preview_state());
    let mut now = 0.0;
    for _ in 0..4 {
        now += 0.1;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
            time: Some(now),
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| {
            let _ = toolbar.show(&ctx, &state);
        });
        output.textures_delta.clear();
    }
    for id_key in [
        TOOLBAR_RELEASE_INPUT_ID,
        TOOLBAR_MODE_DESKTOP_ID,
        TOOLBAR_MODE_APPS_ID,
        TOOLBAR_MIC_MUTE_ID,
        TOOLBAR_FILES_ID,
        TOOLBAR_CLIPBOARD_ID,
        TOOLBAR_VIEWERS_ID,
        TOOLBAR_MORE_ID,
        TOOLBAR_DISCONNECT_ID,
        TOOLBAR_END_ID,
    ] {
        let rect = ctx
            .read_response(Id::unique(id_key))
            .unwrap_or_else(|| panic!("toolbar button {id_key} missing"))
            .rect;
        assert!(
            rect.height() >= 48.0 - 0.1,
            "toolbar button {id_key} height {}dp must be >= 48dp",
            rect.height()
        );
    }

    // 2. V2: Transfer progress bar fill-vs-track WCAG contrast >= 3.0:1 across all 4 themes!
    fn rel_lum(c: egui::Color32) -> f64 {
        let lin = |u: u8| {
            let s = f64::from(u) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
    }
    fn contrast(a: egui::Color32, b: egui::Color32) -> f64 {
        let la = rel_lum(a);
        let lb = rel_lum(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }
    for (label, theme, hc) in [
        ("Night", Theme::Dark, false),
        ("Day", Theme::Light, false),
        ("OLED", Theme::Oled, false),
        ("HighContrast", Theme::Dark, true),
    ] {
        let look = crate::theme::Look::of(theme, false, hc);
        crate::theme::own_look(look);
        let (track, fill) = rows::progress_colors();
        let ratio = contrast(fill, track);
        assert!(
            ratio >= 3.0,
            "{label} progress bar fill-vs-track contrast {ratio:.2}:1 must be >= 3.0:1"
        );
    }
    crate::theme::own_palette();

    // 3. H7: Write-only share (files_write = true, files_read = false) exposes direct Upload button!
    let mut wo = sample_work_state();
    wo.grants.files_read = false;
    wo.grants.files_write = true;
    wo.shared_folders = vec![WorkSharedFolder {
        id: "drop".into(),
        share_id: 9,
        name: "Incoming Drop".into(),
        read_only: false,
        mounted: false,
    }];
    let mut f = work_frames(Some(wo));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();
    assert!(
        f.ctx
            .read_response(Id::unique(("work-files-browse-folder", "drop")))
            .is_none(),
        "write-only share must not offer Browse when files_read is false"
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-upload-share", 9u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::UploadFilesToShare {
                share_id: 9,
                parent_entry: None,
            },
        }]
    );
}

#[test]
fn m2_overview_readiness_badge_requires_controller_grant_and_bound_channel() {
    // 1. Capability + grant + controller WITHOUT bound WebAuthn channel MUST NOT say ready!
    let mut work = sample_work_state();
    work.readiness.checks.clear();
    work.readiness.isolation_verified = true;
    work.readiness.webauthn_channel_bound = false;
    work.capabilities.security_key = true;
    work.grants.peripherals.insert(PeripheralClass::SecurityKey);
    let mut f = work_frames(Some(work.clone()));
    f.l.work_ui.select_tab(WorkTab::Overview);
    f.settle();
    assert!(
        shows(
            &f,
            "Waiting for a secure connection to the device in control"
        ),
        "unbound controller must report pending channel negotiation, not ready"
    );
    assert!(
        !shows(&f, "Isolated child channel ready"),
        "capability alone must NEVER render green 'Isolated child channel ready'"
    );

    // 2. View-only role reports controller required.
    let mut viewer_work = work.clone();
    viewer_work.grants.control = false;
    viewer_work.grants.view = true;
    viewer_work.local_role = WorkRole::Viewer;
    viewer_work.controller = Some(WorkMember {
        visit_id: 2,
        device: "OtherPC".into(),
        role: WorkRole::Control,
        is_self: false,
        since_label: "Connected".into(),
    });
    viewer_work.viewers.push(WorkMember {
        visit_id: 1,
        device: "ThinkPad (this device)".into(),
        role: WorkRole::Viewer,
        is_self: true,
        since_label: "Connected".into(),
    });
    let mut f_viewer = work_frames(Some(viewer_work));
    f_viewer.l.work_ui.select_tab(WorkTab::Overview);
    f_viewer.settle();
    assert!(shows(&f_viewer, "Take control to use security keys"));
    assert!(!shows(&f_viewer, "Isolated child channel ready"));

    // 3. Missing security_key peripheral grant reports Not granted for this device.
    let mut ungranted = work.clone();
    ungranted
        .grants
        .peripherals
        .remove(&PeripheralClass::SecurityKey);
    let mut f_ungranted = work_frames(Some(ungranted));
    f_ungranted.l.work_ui.select_tab(WorkTab::Overview);
    f_ungranted.settle();
    assert!(shows(&f_ungranted, "This device doesn’t have permission"));
    assert!(!shows(&f_ungranted, "Isolated child channel ready"));

    // 4. Controller + grant + capability + verified bound channel reports ready!
    let mut bound = work;
    bound.readiness.webauthn_channel_bound = true;
    let mut f_bound = work_frames(Some(bound));
    f_bound.l.work_ui.select_tab(WorkTab::Overview);
    f_bound.settle();
    assert!(shows(&f_bound, "Isolated child channel ready"));
}

#[test]
fn clipboard_file_upload_requires_both_live_grants_and_emits_explicit_user_intent() {
    let mut work = sample_work_state();
    work.grants.clipboard_write = false;
    work.grants.files_write = true;
    let mut f = work_frames(Some(work.clone()));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();

    let upload_id = Id::unique(FILES_CLIPBOARD_UPLOAD_ID);
    assert!(shows(&f, "Send file via clipboard"));
    assert!(shows(&f, "Requires “Write clipboard” on the PC."));
    assert!(!f.ctx.read_response(upload_id).unwrap().enabled());
    assert!(click_id(&mut f, upload_id).is_empty());

    work.grants.clipboard_write = true;
    work.grants.files_write = false;
    f.hosts.list[0].native.work = Some(work.clone());
    f.settle();
    assert!(shows(
        &f,
        "Uploading files requires “Write files” on this PC."
    ));
    assert!(!f.ctx.read_response(upload_id).unwrap().enabled());
    assert!(click_id(&mut f, upload_id).is_empty());

    work.grants.files_write = true;
    f.hosts.list[0].native.work = Some(work);
    f.settle();
    assert!(f.ctx.read_response(upload_id).unwrap().enabled());
    assert_eq!(
        click_id(&mut f, upload_id),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::UploadClipboardFile,
        }]
    );

    // A refusal/status notice from dispatch is surfaced directly on the Files view.
    f.hosts.list[0].native.work.as_mut().unwrap().status_notice =
        Some("Requires “Write clipboard” on the PC.".into());
    f.settle();
    assert!(shows(&f, "Requires “Write clipboard” on the PC."));
}

#[test]
fn clipboard_offers_require_the_controller_and_both_read_permissions_even_on_retry() {
    let mut work = sample_work_state();
    work.grants.files_write = true;
    work.grants.clipboard_write = true;
    for (id, state) in [
        (201, WorkFileOfferState::Pending),
        (202, WorkFileOfferState::Failed(String::new())),
    ] {
        work.file_offers.push(WorkFileOffer {
            offer_id: id,
            name: format!("example-{id}.pdf"),
            size_bytes: 4096,
            source_label: String::new(),
            accepted: false,
            state,
        });
    }
    let mut f = work_frames(Some(work.clone()));
    f.l.work_ui.select_tab(WorkTab::Files);
    for (controller, attached, clipboard, files) in [
        (false, true, true, true),
        (true, false, true, true),
        (true, true, false, true),
        (true, true, true, false),
        (true, true, true, true),
    ] {
        work.controller.as_mut().unwrap().is_self = controller;
        work.phase = if attached {
            WorkSessionPhase::Active
        } else {
            WorkSessionPhase::Detached
        };
        work.grants.clipboard_read = clipboard;
        work.grants.files_read = files;
        f.hosts.list[0].native.work = Some(work.clone());
        f.settle();
        let can_send = controller && attached;
        assert_eq!(
            f.ctx
                .read_response(Id::unique(FILES_CLIPBOARD_UPLOAD_ID))
                .unwrap()
                .enabled(),
            can_send
        );
        for id in [201u64, 202] {
            let accept = Id::unique(("work-files-accept-offer", id));
            let decline = Id::unique(("work-files-decline-offer", id));
            assert_eq!(
                f.ctx.read_response(accept).unwrap().enabled(),
                can_send && clipboard && files
            );
            assert!(f.ctx.read_response(decline).unwrap().enabled());
        }
    }
}

#[test]
fn h8_files_clipboard_offer_shows_negotiating_and_actionable_retry_on_failure() {
    let mut work = sample_work_state();
    work.file_offers = vec![
        WorkFileOffer {
            offer_id: 201,
            name: "in-flight.pdf".into(),
            size_bytes: 4096,
            source_label: String::new(),
            accepted: false,
            state: WorkFileOfferState::Negotiating,
        },
        WorkFileOffer {
            offer_id: 202,
            name: "rejected.pdf".into(),
            size_bytes: 8192,
            source_label: String::new(),
            accepted: false,
            state: WorkFileOfferState::Failed("Host rejected the file offer negotiation.".into()),
        },
    ];
    let mut f = work_frames(Some(work));
    let host = f.hosts.list[0].id;
    f.l.work_ui.select_tab(WorkTab::Files);
    f.settle();

    // Negotiating offer shows Negotiating badge and neither Accept nor Accepted.
    assert!(shows(&f, "Negotiating…"));
    assert!(
        f.ctx
            .read_response(Id::unique(("work-files-accept-offer", 201u64)))
            .is_none(),
        "offer in Negotiating state must not expose duplicate Accept button"
    );

    // Failed offer shows Negotiation failed badge + localized detail + actionable Retry & Decline!
    assert!(shows(&f, "Negotiation failed"));
    assert!(shows(&f, "Host rejected the file offer negotiation."));
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-accept-offer", 202u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::AcceptFileOffer { offer_id: 202 },
        }]
    );
    assert_eq!(
        click_id(&mut f, Id::unique(("work-files-decline-offer", 202u64))),
        vec![HostWorkIntent {
            host,
            attachment: None,
            intent: WorkIntent::DeclineFileOffer { offer_id: 202 },
        }]
    );
}

/// A PC's saved workspaces as a controller's live connection shows them.
struct Desk(Vec<nightjar_policy::workstation::panel::Item>);

impl nightjar_policy::workstation::panel::WorkspaceUi for Desk {
    fn view(&self) -> Option<nightjar_policy::workstation::panel::View> {
        Some(nightjar_policy::workstation::panel::View {
            version: "1".into(),
            state: nightjar_policy::workstation::panel::State::Ready,
            can_save: true,
            can_restore: true,
            can_update: true,
            entries: self.0.clone(),
        })
    }
    fn open(&self) -> Result<(), nightjar_policy::workstation::catalog::Error> {
        Ok(())
    }
    fn submit(
        &self,
        _: nightjar_policy::workstation::panel::Action,
    ) -> Result<(), nightjar_policy::workstation::catalog::Error> {
        panic!("these tests send no edit")
    }
}

fn desk() -> std::sync::Arc<Desk> {
    let item = |key: &str, name: &str, template, apps, displays, autosave| {
        nightjar_policy::workstation::panel::Item {
            key: key.into(),
            name: name.into(),
            template,
            apps,
            displays,
            autosave,
        }
    };
    std::sync::Arc::new(Desk(vec![
        item("1", "Editing suite", Template::Creative, 3, 2, false),
        item("2", "Code review", Template::Development, 4, 1, true),
        item("3", "Meeting desk", Template::Office, 2, 1, false),
    ]))
}

#[test]
fn escape_closes_a_question_about_a_workspace_and_stays_on_the_page() {
    let mut f = work_frames(Some(sample_work_state()));
    let host = f.hosts.list[0].id;
    f.hosts.list[0].native.workspace = Some(desk());
    f.settle();
    let restore = Id::unique(("nightjar-workspaces-row", "1", "restore"));
    assert!(click_id(&mut f, restore).is_empty());
    f.settle();
    assert!(shows(&f, "Restore the layout and reopen missing apps?"));
    assert!(f.l.work_ui.has_open_dialog());
    f.press(Key::Escape);
    assert!(!shows(&f, "Restore the layout and reopen missing apps?"));
    assert!(!f.l.work_ui.has_open_dialog());
    assert_eq!((f.l.screen, f.l.work_host), (Screen::Home, Some(host)));
}

/// What a picture of Work shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shot {
    Idle,
    Starting,
    Active,
    Detached,
    Elsewhere,
    Blocked,
    NoAccess,
    NoSession,
    Tab(WorkTab),
    /// The displays of a host that arranges several.
    Displays,
    /// A host that lets quality and resources be chosen.
    Performance,
    SaveForm,
    Menu,
    Invite,
    BrowserNew,
    Browser,
    BrowserLapsed,
    EndQuestion,
    SharingQuestion,
    SecurityKey,
}

fn shot_state(shot: Shot) -> WorkHostState {
    let mut work = rich_work_preview_state();
    work.presentation = PresentationMode::Desktop;
    work.grants.approval_required = false;
    work.grants.local_auth_required = false;
    let elsewhere = WorkMember {
        visit_id: 2,
        device: "Office laptop".into(),
        role: WorkRole::Control,
        is_self: false,
        since_label: "Connected".into(),
    };
    match shot {
        Shot::Idle => work.phase = WorkSessionPhase::Idle,
        Shot::Starting => work.phase = WorkSessionPhase::Starting,
        Shot::Detached => work.phase = WorkSessionPhase::Detached,
        Shot::Blocked => {
            work.phase = WorkSessionPhase::Blocked;
            work.readiness.ready = false;
            work.readiness.isolation_verified = false;
        }
        Shot::NoAccess => {
            work.phase = WorkSessionPhase::Idle;
            work.grants = WorkGrants::default();
            work.recent_workspaces.clear();
        }
        Shot::Elsewhere => {
            work.controller = Some(elsewhere);
            work.viewers.clear();
            work.local_role = WorkRole::None;
            work.grants.approval_required = true;
        }
        Shot::Displays => {
            work.capabilities.multi_display = true;
            work.capabilities.saved_layouts = true;
            work.displays.push(WorkDisplayEntry {
                id: 2,
                label: "Work 2".into(),
                x: 2560,
                y: 0,
                width: 1080,
                height: 1920,
                scale_pct: 125,
                orientation: DisplayOrientation::Portrait,
                primary: false,
                refresh_hz: 60,
            });
        }
        Shot::Performance => {
            work.capabilities.host_quality_controls = true;
            work.capabilities.host_resource_controls = true;
            work.resource_profile = WorkResourceProfile::Custom;
        }
        Shot::SharingQuestion => work.presentation = PresentationMode::AppWindows,
        _ => {}
    }
    if matches!(shot, Shot::Idle | Shot::Detached | Shot::Starting) {
        work.controller = None;
        work.viewers.clear();
    }
    work
}

/// Brings the page into the state that `shot` shows.
fn stage_shot(f: &mut Frames, shot: Shot) {
    let host = f.hosts.list[0].id;
    let pc = &mut f.hosts.list[0];
    offer_work(pc, true);
    pc.record.last_home_work = true;
    pc.record.alias = Some("Studio PC".to_owned());
    pc.record.address = "studio.example".to_owned();
    pc.record.http_port = 47989;
    pc.native.work = (shot != Shot::NoSession).then(|| shot_state(shot));
    let tag = WorkAttachmentTag {
        host_id: host,
        attachment_epoch: 1,
        generation: 42,
    };
    let inside = !matches!(
        shot,
        Shot::Idle
            | Shot::Starting
            | Shot::Detached
            | Shot::Elsewhere
            | Shot::Blocked
            | Shot::NoAccess
            | Shot::NoSession
    );
    if inside {
        pc.native.workspace = Some(desk());
        f.settle();
        f.l.work_ui.set_active_attachment(Some(tag));
    }
    f.settle();
    match shot {
        Shot::Tab(tab) => f.l.work_ui.select_tab(tab),
        Shot::Displays => f.l.work_ui.select_tab(WorkTab::Displays),
        Shot::Performance => f.l.work_ui.select_tab(WorkTab::Performance),
        Shot::SaveForm => {
            click_id(f, Id::unique("nightjar-workspaces-add"));
        }
        Shot::Menu => {
            click_id(f, Id::unique(("nightjar-workspaces-row", "1", "more")));
        }
        Shot::Invite => {
            click_id(f, Id::unique("work-viewer-picker"));
        }
        Shot::BrowserNew => {
            f.l.work_ui
                .set_browser_invite(Some(crate::ui::work::browser::Invite {
                    attachment: tag,
                    issued: None,
                    pending: false,
                    notice: None,
                }));
            f.settle();
            click_id(f, Id::unique("work-browser-panel"));
            f.settle();
            assert!(shows(f, "https://studio.example:47991/work/"));
        }
        Shot::Browser | Shot::BrowserLapsed => {
            let grant = rubylight_native_api::workstation::BrowserGrant {
                token: "mock-invite".into(),
                expires_unix_ms: u64::MAX,
            };
            let now = std::time::Instant::now();
            let hour = std::time::Duration::from_secs(3600);
            let (code_until, until) = match shot {
                Shot::Browser => (now + hour, now + hour * 8),
                _ => (now, now + hour * 166),
            };
            f.l.work_ui
                .set_browser_invite(Some(crate::ui::work::browser::Invite {
                    attachment: tag,
                    issued: Some(crate::ui::work::browser::Issued {
                        grant: std::sync::Arc::new(grant),
                        code_until,
                        until,
                    }),
                    pending: false,
                    notice: None,
                }));
            f.settle();
            click_id(f, Id::unique("work-browser-panel"));
            f.settle();
            assert!(shows(f, "https://studio.example:47991/work/"));
            assert!(!shows(f, "mock-invite"));
        }
        Shot::EndQuestion => {
            click_id(f, Id::unique(ACTION_END_ID));
        }
        Shot::SharingQuestion => {
            click_id(f, choice_id(Id::unique(OVERVIEW_MODE_ID), 0));
            assert!(f.l.work_ui.has_open_dialog());
        }
        Shot::SecurityKey => f.l.work_ui.set_webauthn_state(
            nightjar_policy::workstation::webauthn::CeremonyState::AwaitingApproval(
                nightjar_policy::workstation::webauthn::CeremonyPrompt {
                    ceremony_id: [7; 16],
                    pc_name: "Studio PC".into(),
                    rp_id: "github.com".into(),
                    timeout_ms: 30_000,
                },
            ),
        ),
        _ => {}
    }
}

/// Every state and section of Work, then the page in every look, on every form of screen and in the
/// longest languages. Set NIGHTJAR_SHOTS to the folder, and NIGHTJAR_SHOTS_JA_FONT to a Japanese typeface. A
/// `scenes.txt` in the folder keeps to the names that contain one of its lines.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn work_screenshots() {
    use crate::config::{Language, Theme};
    use crate::strings::Lang;

    const NIGHT: (Theme, bool) = (Theme::Dark, false);
    const DAY: (Theme, bool) = (Theme::Light, false);
    const OLED: (Theme, bool) = (Theme::Oled, false);
    const CONTRAST: (Theme, bool) = (Theme::Dark, true);
    const WIDE: [f32; 3] = [1280.0, 800.0, 1.5];
    const TALL: [f32; 3] = [1280.0, 1500.0, 1.0];
    const HD: [f32; 3] = [1280.0, 720.0, 1.0];
    const FULL_HD: [f32; 3] = [1920.0, 1080.0, 1.0];
    const FOUR_K: [f32; 3] = [1920.0, 1080.0, 2.0];
    const SMALL: [f32; 3] = [720.0, 1100.0, 1.0];
    const PHONE: [f32; 3] = [393.0, 1300.0, 2.0];
    const TV: [f32; 3] = [960.0, 540.0, 2.0];

    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let only = std::fs::read_to_string(dir.join("scenes.txt")).unwrap_or_default();
    let only: Vec<&str> = only.lines().map(str::trim).collect();
    let ja_font = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT")
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(
            [
                r"C:\Windows\Fonts\YuGothM.ttc",
                r"C:\Windows\Fonts\msgothic.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
            ]
            .map(std::path::PathBuf::from),
        )
        .find_map(|path| std::fs::read(path).ok());

    type Scene = (String, Shot, [f32; 3], (Theme, bool), Lang);
    let draw = |(name, shot, [width, height, ppp], look, lang): &Scene| {
        let (shot, width, height, ppp, lang) = (*shot, *width, *height, *ppp, *lang);
        let (theme, high_contrast) = *look;
        if !only.is_empty() && !only.iter().any(|o| !o.is_empty() && name.contains(o)) {
            return;
        }
        let look = crate::theme::Look::of(theme, false, high_contrast);
        crate::theme::own_look(look);
        crate::strings::set(lang);
        let mut f = home_with_games(1);
        f.l.settings.ui_zoom = 100;
        f.l.settings.reduce_motion = crate::config::ReduceMotion::Reduce;
        f.l.settings.theme = theme;
        f.l.settings.high_contrast = high_contrast;
        f.l.settings.language = match lang {
            Lang::De => Language::German,
            Lang::Ja => Language::Japanese,
            _ => Language::English,
        };
        crate::theme::set_theme_look(&f.ctx, look, true);
        if lang == Lang::Ja {
            let Some(bytes) = &ja_font else {
                return;
            };
            let font = egui::FontData::from_owned(bytes.clone());
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), Lang::Ja));
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        } else {
            crate::theme::fonts_for(&f.ctx, lang);
        }
        f.size = vec2(width, height);
        f.native_ppp = ppp;
        f.l.tv = [width, height, ppp] == TV;
        f.shots = true;
        stage_shot(&mut f, shot);
        for _ in 0..6 {
            f.settle();
        }
        f.shoot(&dir, name);
    };
    let mut scenes: Vec<Scene> = Vec::new();
    let mut shoot = |name: &str, shot, size, look, lang| {
        scenes.push((name.to_owned(), shot, size, look, lang));
    };

    let en = Lang::En;
    for (name, shot, size) in [
        ("state-idle", Shot::Idle, WIDE),
        ("state-starting", Shot::Starting, WIDE),
        ("state-active", Shot::Active, WIDE),
        ("state-detached", Shot::Detached, WIDE),
        ("state-elsewhere", Shot::Elsewhere, WIDE),
        ("state-blocked", Shot::Blocked, WIDE),
        ("state-no-access", Shot::NoAccess, WIDE),
        ("state-no-session", Shot::NoSession, WIDE),
        ("state-security-key", Shot::SecurityKey, WIDE),
        ("tab-applications", Shot::Tab(WorkTab::Applications), TALL),
        ("tab-displays", Shot::Tab(WorkTab::Displays), TALL),
        ("tab-displays-two", Shot::Displays, TALL),
        ("tab-devices", Shot::Tab(WorkTab::Devices), TALL),
        ("tab-files", Shot::Tab(WorkTab::Files), TALL),
        ("tab-performance", Shot::Tab(WorkTab::Performance), TALL),
        ("tab-performance-choices", Shot::Performance, TALL),
        ("open-save", Shot::SaveForm, WIDE),
        ("open-menu", Shot::Menu, WIDE),
        ("open-invite", Shot::Invite, TALL),
        ("open-browser", Shot::Browser, TALL),
        ("open-browser-new", Shot::BrowserNew, TALL),
        ("open-browser-lapsed", Shot::BrowserLapsed, TALL),
        ("ask-end", Shot::EndQuestion, WIDE),
        ("ask-sharing", Shot::SharingQuestion, WIDE),
    ] {
        shoot(name, shot, size, NIGHT, en);
    }
    let tabs = [
        ("overview", Shot::Active),
        ("applications", Shot::Tab(WorkTab::Applications)),
        ("displays", Shot::Displays),
        ("devices", Shot::Tab(WorkTab::Devices)),
        ("files", Shot::Tab(WorkTab::Files)),
        ("performance", Shot::Performance),
    ];
    for (tab, shot) in tabs {
        shoot(&format!("day-{tab}"), shot, TALL, DAY, en);
        shoot(&format!("contrast-{tab}"), shot, TALL, CONTRAST, en);
        shoot(&format!("de-{tab}"), shot, TALL, NIGHT, Lang::De);
        shoot(&format!("ja-{tab}"), shot, TALL, NIGHT, Lang::Ja);
        shoot(&format!("small-de-{tab}"), shot, SMALL, NIGHT, Lang::De);
        shoot(&format!("phone-{tab}"), shot, PHONE, NIGHT, en);
        shoot(&format!("tv-{tab}"), shot, TV, NIGHT, en);
    }
    for (name, shot) in [
        ("browser-new", Shot::BrowserNew),
        ("browser", Shot::Browser),
        ("browser-lapsed", Shot::BrowserLapsed),
    ] {
        // High enough for the whole panel under the workspaces.
        let (small, phone) = ([SMALL[0], 1900.0, 1.0], [PHONE[0], 1700.0, 2.0]);
        shoot(&format!("small-de-{name}"), shot, small, DAY, Lang::De);
        shoot(&format!("phone-{name}"), shot, phone, NIGHT, en);
    }
    for (name, size) in [("hd", HD), ("full-hd", FULL_HD), ("4k", FOUR_K)] {
        shoot(&format!("{name}-overview"), Shot::Active, size, NIGHT, en);
        shoot(&format!("{name}-idle"), Shot::Idle, size, NIGHT, en);
    }
    shoot("oled-overview", Shot::Active, WIDE, OLED, en);
    shoot("day-active", Shot::Active, WIDE, DAY, en);
    shoot("day-ask-end", Shot::EndQuestion, WIDE, DAY, en);
    let (de, ja) = (Lang::De, Lang::Ja);
    shoot(
        "contrast-ask-sharing",
        Shot::SharingQuestion,
        WIDE,
        CONTRAST,
        de,
    );
    shoot(
        "phone-de-ask-sharing",
        Shot::SharingQuestion,
        PHONE,
        NIGHT,
        de,
    );
    shoot("phone-ja-overview", Shot::Active, PHONE, NIGHT, ja);
    shoot("phone-day-de-overview", Shot::Active, PHONE, DAY, de);
    shoot("phone-idle", Shot::Idle, PHONE, NIGHT, en);
    shoot("phone-de-no-session", Shot::NoSession, PHONE, NIGHT, de);
    shoot("tv-idle", Shot::Idle, TV, NIGHT, en);
    shoot("tv-de-overview", Shot::Active, TV, NIGHT, de);

    let waiting = std::sync::Mutex::new(scenes.iter());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
    std::thread::scope(|threads| {
        for _ in 0..workers {
            threads.spawn(|| {
                loop {
                    let next = waiting.lock().expect("no scene panicked").next();
                    let Some(scene) = next else { return };
                    draw(scene);
                }
            });
        }
    });
}

/// A program's window as the PC sends it: its title bar, then a form or tabs and a menu.
fn paint_program(painter: &egui::Painter, size: egui::Vec2, form: bool) {
    let ink = egui::Color32::from_gray(40);
    let fill = |rect: Rect, gray: u8| {
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(gray));
    };
    let say = |at: Pos2, words: &str| {
        let font = egui::FontId::proportional(13.0);
        painter.text(at, egui::Align2::LEFT_CENTER, words, font, ink);
    };
    let field = |rect: Rect, words: &str| {
        fill(rect, 255);
        let line = egui::Stroke::new(1.0, egui::Color32::from_gray(150));
        painter.rect_stroke(rect, 2.0, line, egui::StrokeKind::Inside);
        say(pos2(rect.left() + 8.0, rect.center().y), words);
    };
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
    fill(Rect::from_min_size(Pos2::ZERO, size), 243);
    fill(at(0.0, 0.0, size.x, 31.0), if form { 255 } else { 222 });
    for (n, sign) in ["\u{2013}", "\u{25a1}", "\u{d7}"].iter().enumerate() {
        say(pos2(size.x - 121.0 + 47.0 * n as f32, 15.0), sign);
    }
    if form {
        say(pos2(12.0, 15.0), "New customer");
        for (n, label) in ["Name", "Street", "City", "Phone", "Notes"]
            .iter()
            .enumerate()
        {
            let y = 41.0 + 56.0 * n as f32;
            say(pos2(16.0, y + 13.0), label);
            field(at(110.0, y, size.x - 130.0, 26.0), "");
        }
        field(at(size.x - 210.0, size.y - 44.0, 90.0, 28.0), "Save");
        field(at(size.x - 110.0, size.y - 44.0, 90.0, 28.0), "Cancel");
        return;
    }
    for (n, tab) in ["Offer 2027", "Orders", "Mail"].iter().enumerate() {
        let x = 8.0 + 170.0 * n as f32;
        fill(at(x, 5.0, 164.0, 26.0), if n == 0 { 243 } else { 205 });
        say(pos2(x + 12.0, 18.0), tab);
    }
    field(at(size.x / 2.0 - 90.0, 4.0, 250.0, 23.0), "Search");
    for (n, menu) in ["File", "Edit", "View", "Insert", "Help"]
        .iter()
        .enumerate()
    {
        say(pos2(16.0 + 62.0 * n as f32, 46.0), menu);
    }
    fill(at(90.0, 80.0, size.x - 180.0, size.y - 110.0), 255);
    for n in 0..((size.y - 170.0) / 24.0) as usize {
        fill(at(130.0, 110.0 + 24.0 * n as f32, size.x - 300.0, 6.0), 215);
    }
}

/// The toolbar over single windows of programs, waiting and open.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn work_window_screenshots() {
    use crate::config::Theme;

    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    for (name, theme, form, open, recording) in [
        ("form", Theme::Dark, true, false, false),
        ("form-open", Theme::Dark, true, true, false),
        ("form-day", Theme::Light, true, false, true),
        ("program", Theme::Dark, false, false, false),
        ("program-open", Theme::Dark, false, true, false),
        ("program-recording", Theme::Dark, false, false, true),
    ] {
        let look = crate::theme::Look::of(theme, false, false);
        crate::theme::own_look(look);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        crate::theme::set_theme_look(&ctx, look, true);
        let state = WorkToolbarState {
            sharing_active: false,
            recording_active: recording,
            ..WorkToolbarState::from(&rich_work_preview_state())
        };
        let size = if form {
            vec2(624.0, 441.0)
        } else {
            vec2(1280.0, 720.0)
        };
        let mut toolbar = WorkToolbar::default();
        let mut textures = egui::TexturesDelta::default();
        let mut shapes = Vec::new();
        for n in 0..6 {
            if open && n == 2 {
                toolbar.toggle_pin();
            }
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(f64::from(n) * 0.1),
                focused: true,
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                paint_program(ui.painter(), size, form);
                let _ = toolbar.show(&ctx, &state);
            });
            textures.append(output.textures_delta);
            shapes = output.shapes;
        }
        let primitives = ctx.tessellate(shapes, 1.0);
        let mut canvas = crate::shot::Canvas::new(size.x as usize, size.y as usize);
        canvas.update_textures(&textures);
        textures.clear();
        canvas.paint(&primitives, 1.0);
        canvas.save(&dir.join(format!("window-{name}.png")));
    }
    crate::theme::own_palette();
}

/// The stream's toolbar over a neutral picture, with the question it asks, in every look.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn work_toolbar_screenshots() {
    use crate::config::Theme;
    use crate::strings::Lang;

    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    #[derive(Clone, Copy, PartialEq)]
    enum Open {
        Nothing,
        Question,
        More,
    }
    for (name, theme, high_contrast, lang, width, open) in [
        ("night", Theme::Dark, false, Lang::En, 1280.0, Open::Nothing),
        ("day", Theme::Light, false, Lang::En, 1280.0, Open::Nothing),
        ("oled", Theme::Oled, false, Lang::En, 1280.0, Open::Nothing),
        (
            "contrast",
            Theme::Dark,
            true,
            Lang::En,
            1280.0,
            Open::Nothing,
        ),
        ("de", Theme::Dark, false, Lang::De, 1280.0, Open::Nothing),
        ("fr", Theme::Dark, false, Lang::Fr, 1280.0, Open::Nothing),
        ("uk", Theme::Dark, false, Lang::Uk, 1280.0, Open::Nothing),
        ("ja", Theme::Light, false, Lang::Ja, 1280.0, Open::Nothing),
        ("wide", Theme::Dark, false, Lang::En, 1920.0, Open::Nothing),
        (
            "wide-de",
            Theme::Dark,
            false,
            Lang::De,
            1920.0,
            Open::Nothing,
        ),
        ("small", Theme::Dark, false, Lang::En, 720.0, Open::Nothing),
        ("least", Theme::Dark, false, Lang::En, 360.0, Open::Nothing),
        ("more", Theme::Dark, false, Lang::En, 1280.0, Open::More),
        (
            "least-more",
            Theme::Light,
            false,
            Lang::De,
            360.0,
            Open::More,
        ),
        ("ask", Theme::Dark, false, Lang::En, 1280.0, Open::Question),
        (
            "de-ask",
            Theme::Light,
            false,
            Lang::De,
            1280.0,
            Open::Question,
        ),
    ] {
        let look = crate::theme::Look::of(theme, false, high_contrast);
        crate::theme::own_look(look);
        crate::strings::set(lang);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        crate::theme::set_theme_look(&ctx, look, true);
        crate::theme::fonts_for(&ctx, lang);
        let mut toolbar = WorkToolbar::default();
        toolbar.pinned = true;
        let state = WorkToolbarState::from(&rich_work_preview_state());
        let size = vec2(width, 520.0);
        let mut textures = egui::TexturesDelta::default();
        let mut shapes = Vec::new();
        let mut now = 0.0f64;
        let mut frame = |toolbar: &mut WorkToolbar, events: Vec<egui::Event>| {
            now += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(now),
                focused: true,
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let picture = egui::Color32::from_gray(92);
                ui.painter()
                    .rect_filled(Rect::from_min_size(Pos2::ZERO, size), 0.0, picture);
                let _ = toolbar.show(&ctx, &state);
            });
            textures.append(output.textures_delta);
            shapes = output.shapes;
        };
        for _ in 0..4 {
            frame(&mut toolbar, Vec::new());
        }
        if open != Open::Nothing {
            let id = Id::unique(if open == Open::More {
                TOOLBAR_MORE_ID
            } else {
                TOOLBAR_MODE_DESKTOP_ID
            });
            let pos = ctx.read_response(id).expect("drawn").rect.center();
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut toolbar, vec![egui::Event::PointerMoved(pos)]);
            frame(&mut toolbar, vec![press(true)]);
            frame(&mut toolbar, vec![press(false)]);
            for _ in 0..4 {
                frame(&mut toolbar, Vec::new());
            }
            assert_eq!(toolbar.active_dialog().is_some(), open == Open::Question);
            assert_eq!(rows::menu_is_open(&ctx), open == Open::More);
        }
        let primitives = ctx.tessellate(shapes, 1.0);
        let mut canvas = crate::shot::Canvas::new(size.x as usize, size.y as usize);
        canvas.update_textures(&textures);
        textures.clear();
        canvas.paint(&primitives, 1.0);
        canvas.save(&dir.join(format!("toolbar-{name}.png")));
    }
    crate::strings::set(Lang::En);
}
