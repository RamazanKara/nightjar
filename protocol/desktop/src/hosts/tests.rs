//! Unit tests for desktop host workers, polling, discovery, remote paths and native API reads.

use super::*;

mod away_path;
mod beside;
mod chosen;
mod classic_and_links;
mod covers;
mod found;
mod from_moonlight;
mod launch_monitors;
mod moved_addresses;
mod power_and_invites;
mod services;

#[test]
fn the_read_for_a_selected_game_gives_up_at_its_deadline_and_says_why() {
    let started = Instant::now();
    let slow = within(Duration::from_millis(20), || {
        std::thread::sleep(Duration::from_secs(5));
        Ok(1)
    });
    assert!(slow.is_err_and(|e| e.contains("no answer")));
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "it does not wait for the read"
    );
    assert_eq!(within(Duration::from_secs(5), || Ok(1)), Ok(1));
    assert_eq!(
        within(Duration::from_secs(5), || Err::<i32, _>(
            "refused".to_owned()
        )),
        Err("refused".to_owned())
    );
}

/// The native-api capabilities fixture with these features added, and the folder grant.
pub(crate) fn native_caps(features: &[&str], shared_folders: bool) -> NativeCapabilities {
    let mut value: serde_json::Value = serde_json::from_str(include_str!(
        "../../../native-api/tests/fixtures/capabilities.json"
    ))
    .unwrap();
    value["features"]
        .as_array_mut()
        .unwrap()
        .extend(features.iter().map(|f| serde_json::Value::from(*f)));
    value["permissions"]["shared_folders"] = shared_folders.into();
    serde_json::from_value(value).unwrap()
}

/// A full native read of `id` with these capabilities lands, as the worker would send it.
pub(crate) fn native_lands(hosts: &mut Hosts, id: u64, capabilities: NativeCapabilities) {
    let epoch = hosts.get(id).unwrap().native_epoch;
    let read = NativeRead {
        pairing_requests: Vec::new(),
        workstation_status: None,
        capabilities: Some(capabilities),
        library: Some(library().into()),
        session: Ok(session("idle")),
        wake: None,
        wake_relay: None,
        update: None,
    };
    send(
        hosts,
        Event::Native {
            id,
            epoch,
            seq: 1,
            result: Ok(Box::new(read)),
        },
    );
}

/// The PC answers serverinfo again, as every poll does.
pub(crate) fn info_lands(hosts: &mut Hosts, id: u64, info: ServerInfo) {
    let seq = hosts.get(id).unwrap().info_seq + 1;
    let address = hosts.get(id).unwrap().record.address.clone();
    send(
        hosts,
        Event::Info {
            path: InfoPath::Pinned,
            id,
            seq,
            address,
            result: Ok(Box::new(info)),
        },
    );
}

/// Hold an asked poll so the next manual check is reserved without sending any
/// network requests. Supply that answer directly in the same event drain.
pub(crate) fn with_reserved_check(hosts: &mut Hosts, id: u64, request: impl FnOnce(&mut Hosts)) {
    hosts.identity = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    let host = hosts.get_mut(id).unwrap();
    (host.asked_poll, host.poll_seq) = (Some(1), 1);
    request(hosts);
    let host = hosts.get_mut(id).unwrap();
    assert!(host.checking && host.asked_again);
    assert_eq!(host.poll_seq, 2, "one manual retry");
    host.asked_poll = Some(2);
    host.asked_again = false;
    let address = host.record.address.clone();
    send(
        hosts,
        Event::Info {
            path: InfoPath::Plain,
            id,
            seq: 2,
            address,
            result: Err("reset".into()),
        },
    );
    assert!(!hosts.get(id).unwrap().checking);
    assert!(hosts.pc_workers.is_empty());
}

/// Serverinfo of a paired PC with the native API and the clipboard permission.
pub(crate) fn native_info() -> ServerInfo {
    native_info_of("uid", true)
}

/// `native_info` from the PC `unique_id`, which lists this device as paired or not.
/// A PC's requests run one after another on its own worker, which is started once and kept,
/// not a thread for each; a removed PC's worker goes with it.
#[test]
fn a_pcs_requests_share_one_worker_that_goes_with_the_pc() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let (tx, rx) = channel();
    for _ in 0..3 {
        let tx = tx.clone();
        hosts.run_on(id, Lane::Asked, move || {
            let _ = tx.send(std::thread::current().id());
            None
        });
    }
    let threads: Vec<_> = (0..3)
        .map(|_| {
            rx.recv_timeout(Duration::from_secs(5))
                .expect("the job ran")
        })
        .collect();
    assert!(
        threads.iter().all(|t| *t == threads[0]),
        "one worker: {threads:?}"
    );
    assert_ne!(threads[0], std::thread::current().id());
    assert_eq!(hosts.pc_workers.len(), 1);
    hosts.remove(id);
    assert!(hosts.pc_workers.is_empty());
}

/// A slow background poll (an away PC is tried over the internet too) holds up neither a check
/// the user asked for nor a native read: those run on the PC's other worker and answer while it
/// is still out. A removed PC's two workers go with it.
#[test]
fn a_check_asked_for_answers_while_a_slow_background_poll_is_out() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let (release, held) = channel::<()>();
    let (tx, rx) = channel();
    let background = tx.clone();
    hosts.run_on(id, Lane::Background, move || {
        let _ = held.recv_timeout(Duration::from_secs(30));
        let _ = background.send("background");
        None
    });
    hosts.run_on(id, Lane::Asked, move || {
        let _ = tx.send("asked");
        None
    });
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)),
        Ok("asked"),
        "not behind the slow poll"
    );
    assert!(rx.try_recv().is_err(), "which is still out");
    release.send(()).unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok("background"));
    assert_eq!(hosts.pc_workers.len(), 2);
    hosts.remove(id);
    assert!(hosts.pc_workers.is_empty());
}

/// Try again pressed while an older poll is out: that poll's answer lands first and says Offline
/// with the old error, but the card stays at Checking… until the check the user asked for answers.
#[test]
fn an_older_polls_answer_leaves_a_newer_check_checking() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let host = hosts.get_mut(id).unwrap();
    (host.poll_seq, host.polling, host.checking) = (2, true, true);
    send(
        &mut hosts,
        Event::Info {
            path: InfoPath::Pinned,
            id,
            seq: 1,
            address: "192.0.2.1".into(),
            result: Err("timed out".into()),
        },
    );
    let host = hosts.get(id).unwrap();
    assert!(
        host.checking && host.polling,
        "the old poll's answer is not the check's"
    );
    assert_eq!(hosts.polling_seq(id), Some(2));
    info_lands(&mut hosts, id, native_info());
    let host = hosts.get(id).unwrap();
    assert!(
        !host.checking && !host.polling,
        "the check's own answer ends it"
    );
    assert_eq!(host.reach, Reach::Online);
}

/// Background polls of one PC never queue up, and a poll asked for while another asked one is
/// out waits for it instead of queueing behind it, then starts once it answers.
#[test]
fn polls_of_one_pc_never_queue_up() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let now = Instant::now();
    // A background poll is out; the check the user asked for answered first.
    hosts.get_mut(id).unwrap().background_poll = Some(1);
    assert!(
        hosts.due(now, true, None).is_empty(),
        "no second background poll behind the first"
    );
    assert!(!hosts.poll_landed(id, 1) && hosts.get(id).unwrap().background_poll.is_none());
    assert_eq!(hosts.due(now, true, None), vec![id]);
    // An asked poll is out: two more presses reserve one poll, which starts once it answers.
    hosts.set_identity(Arc::new(ClientIdentity::generate().expect("a key")));
    {
        let host = hosts.get_mut(id).unwrap();
        (host.asked_poll, host.poll_seq) = (Some(1), 1);
    }
    hosts.poll_one(id);
    hosts.check_now(id);
    let host = hosts.get(id).unwrap();
    assert!(host.asked_again && host.checking && host.polling);
    assert_eq!(
        (host.asked_poll, host.poll_seq),
        (Some(1), 3),
        "nothing more was sent"
    );
    assert!(hosts.pc_workers.is_empty());
    assert!(
        hosts.poll_landed(id, 1),
        "the reserved poll goes once the one out answers"
    );
    assert!(!hosts.get(id).unwrap().asked_again);
}

pub(super) fn native_info_of(unique_id: &str, paired: bool) -> ServerInfo {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>{unique_id}</uniqueid>\
             <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>{}</PairStatus><currentgame>0</currentgame>\
             <state>SUNSHINE_SERVER_FREE</state><RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion>\
             <Permission>100859904</Permission></root>",
        u8::from(paired)
    );
    ServerInfo::parse(&xml, 47989).unwrap()
}

#[test]
fn grants_go_when_the_pc_forgets_this_device_or_another_pc_answers() {
    let gated = |hosts: &Hosts| {
        let info = hosts.list[0].info.as_ref().unwrap();
        [
            Feature::SharedFolders,
            Feature::Coop,
            Feature::ImageClipboard,
            Feature::FileUpload,
        ]
        .map(|f| info.capabilities.has(f))
    };
    let extras = ["folders", "coop", "clipboard.image", "files.upload"];
    let mut granted = native_caps(&extras, true);
    granted.files.file_upload = true;
    for (answer, why) in [
        (
            native_info_of("uid", false),
            "the PC no longer lists this device",
        ),
        (native_info_of("other", true), "another PC answers"),
    ] {
        let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
        hosts.list[0]
            .record
            .claim_notice(crate::config::NOTICE_PYROWAVE_FALLBACK);
        hosts.list[0].record.last_home_work = true;
        let id = hosts.list[0].id;
        info_lands(&mut hosts, id, native_info());
        native_lands(&mut hosts, id, granted.clone());
        assert_eq!(gated(&hosts), [true; 4]);
        let in_flight = hosts.list[0].native_epoch;
        info_lands(&mut hosts, id, answer);
        assert_eq!(
            gated(&hosts),
            [false; 4],
            "{why}: no old grant opens a row or a gate"
        );
        assert!(
            hosts.list[0].native.capabilities.is_none() && hosts.list[0].native.library.is_none(),
            "{why}"
        );
        // A read that started before lands now: dropped.
        let read = NativeRead {
            pairing_requests: Vec::new(),
            workstation_status: None,
            capabilities: Some(granted.clone()),
            library: Some(library().into()),
            session: Ok(session("idle")),
            wake: None,
            wake_relay: None,
            update: None,
        };
        hosts.list[0].record.server_certificate = Some("pem".into());
        send(
            &mut hosts,
            Event::Native {
                id,
                epoch: in_flight,
                seq: 9,
                result: Ok(Box::new(read)),
            },
        );
        assert!(
            hosts.list[0].native.capabilities.is_none(),
            "{why}: the old read is not taken in"
        );
        // A notice told for the old PC is told again for another one; the same PC keeps it.
        let told = hosts.list[0]
            .record
            .notices
            .contains(crate::config::NOTICE_PYROWAVE_FALLBACK);
        assert_eq!(told, why != "another PC answers", "{why}");
        assert_eq!(
            hosts.list[0].record.last_home_work,
            why != "another PC answers",
            "{why}"
        );
    }
}

/// The same PC as a stock Moonlight host sees it: no native API.
pub(crate) fn stock_info() -> ServerInfo {
    let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid>\
             <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame>\
             <state>SUNSHINE_SERVER_FREE</state><Permission>100859904</Permission></root>";
    ServerInfo::parse(xml, 47989).unwrap()
}

pub(crate) const NATIVE_EXTRAS: &[&str] = &["folders", "coop", "clipboard.image"];

#[test]
fn the_native_read_reaches_every_gate_and_stays_across_polls() {
    let gated = |info: &ServerInfo| {
        [
            Feature::SharedFolders,
            Feature::Coop,
            Feature::ImageClipboard,
        ]
        .map(|f| info.capabilities.has(f))
    };
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    assert_eq!(
        gated(hosts.list[0].info.as_ref().unwrap()),
        [false; 3],
        "serverinfo alone offers none of them"
    );
    native_lands(&mut hosts, id, native_caps(NATIVE_EXTRAS, true));
    assert_eq!(
        gated(hosts.list[0].info.as_ref().unwrap()),
        [true; 3],
        "the native read is merged in"
    );
    info_lands(&mut hosts, id, native_info());
    assert_eq!(
        gated(hosts.list[0].info.as_ref().unwrap()),
        [true; 3],
        "and kept when serverinfo is read again"
    );
    // A resume reads serverinfo again too, and merges the plan's native read the same way.
    let mut fresh = native_info();
    merge_native(&mut fresh, hosts.list[0].native.capabilities.as_ref());
    assert_eq!(gated(&fresh), [true; 3]);
    // Without the folder grant the folders stay hidden, the rest stays.
    native_lands(&mut hosts, id, native_caps(NATIVE_EXTRAS, false));
    assert_eq!(
        gated(hosts.list[0].info.as_ref().unwrap()),
        [false, true, true]
    );
    // A PC that no longer offers the native API offers none of them, whatever was read before.
    info_lands(&mut hosts, id, stock_info());
    assert_eq!(gated(hosts.list[0].info.as_ref().unwrap()), [false; 3]);
    let mut fresh = stock_info();
    merge_native(&mut fresh, Some(&native_caps(NATIVE_EXTRAS, true)));
    assert_eq!(
        gated(&fresh),
        [false; 3],
        "offered by capability, never by an old read"
    );
}

#[test]
fn a_native_read_from_before_an_outage_cannot_restore_work_after_reconnect() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    let offered = native_caps(&["workstation.workspaces.v1"], false);
    native_lands(&mut hosts, id, offered.clone());
    assert!(hosts.offers_workstation_workspaces(id));
    let host = &mut hosts.list[0];
    host.native.loading = true;
    host.native.full_at = Some(Instant::now());
    host.native_seq = 2;
    let epoch = host.native_epoch;
    let lost = Event::Info {
        path: InfoPath::Pinned,
        id,
        seq: host.info_seq + 1,
        address: host.record.address.clone(),
        result: Err("offline".into()),
    };
    send(&mut hosts, lost);
    assert!(!hosts.list[0].native.loading);
    info_lands(&mut hosts, id, native_info());
    assert!(hosts.list[0].native.full_at.is_none());
    hosts.list[0].native_seq = 3;
    hosts.list[0].native.loading = true;
    let mut stale = full_read(session("idle"));
    stale.capabilities = Some(offered.clone());
    send(
        &mut hosts,
        Event::Native {
            id,
            epoch,
            seq: 2,
            result: Ok(stale),
        },
    );
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    assert!(
        hosts.list[0].native.loading,
        "the current check is still out"
    );
    let mut fresh = full_read(session("idle"));
    fresh.capabilities = Some(offered);
    send(
        &mut hosts,
        Event::Native {
            id,
            epoch,
            seq: 3,
            result: Ok(fresh),
        },
    );
    assert!(hosts.ui_view().get(id).unwrap().work_available());
}

#[test]
fn workstation_workspaces_gates_on_current_listing_and_view_without_fallback() {
    use nightjar_core::http::native_api::error::ErrorCode;
    use nightjar_core::http::native_api::workstation_workspaces::{Operation, Request};
    let request = Request {
        attachment: "opaque-private-attachment".into(),
        generation: 1,
        request_id: 1,
        operation: Operation::List {},
    };
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    // Offline before serverinfo answers.
    assert!(!hosts.offers_workstation_workspaces(id));
    let offline = hosts.workstation_workspaces(id, &request).unwrap_err();
    assert!(matches!(offline, nightjar_core::http::Error::Io(_)));

    info_lands(&mut hosts, id, native_info());
    assert!(!hosts.offers_workstation_workspaces(id));
    let unlisted = hosts.workstation_workspaces(id, &request).unwrap_err();
    assert_eq!(
        unlisted.api_error().unwrap().code,
        ErrorCode::PermissionRequired
    );

    // Gaming grants alone never enable it without the current native listing.
    let mut granted: serde_json::Value = serde_json::from_str(include_str!(
        "../../../native-api/tests/fixtures/capabilities.json"
    ))
    .unwrap();
    granted["permissions"]["view"] = true.into();
    granted["permissions"]["launch"] = true.into();
    granted["permissions"]["host_control"] = true.into();
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert!(!hosts.offers_workstation_workspaces(id));
    assert!(hosts.workstation_workspaces(id, &request).is_err());

    // Advertised: the exact listing plus live View streams is offered.
    granted["features"]
        .as_array_mut()
        .unwrap()
        .push("workstation.workspaces.v1".into());
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert!(hosts.offers_workstation_workspaces(id));
    assert!(hosts.ui_view().get(id).unwrap().work_available());
    // Work's Check again requests fresh permissions before any older read
    // finishes. Background polls and manual checks in Games keep the interval.
    let recent = Some(Instant::now());
    hosts.list[0].native.full_at = recent;
    hosts.check_now(id);
    assert_eq!(hosts.list[0].native.full_at, recent);
    hosts.list[0].record.last_home_work = true;
    info_lands(&mut hosts, id, native_info());
    assert_eq!(hosts.list[0].native.full_at, recent);
    hosts.list[0].native.loading = true;
    hosts.check_now(id);
    assert_eq!(hosts.list[0].native.full_at, None);
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert_eq!(hosts.list[0].native.full_at, None);
    assert!(!hosts.list[0].native.loading);
    // Losing the host's native interface drops Work. The old cached grant
    // cannot revive it if the interface reappears before the next native read.
    info_lands(&mut hosts, id, stock_info());
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    info_lands(&mut hosts, id, native_info());
    assert!(!hosts.offers_workstation_workspaces(id));
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert!(hosts.offers_workstation_workspaces(id));
    // Rediscovery may merge cached permissions into serverinfo. A fresh native answer is
    // required before a previously offline PC can display Work again.
    let host = hosts.get(id).unwrap();
    let offline = Event::Info {
        path: InfoPath::Pinned,
        id,
        seq: host.info_seq + 1,
        address: host.record.address.clone(),
        result: Err("offline".into()),
    };
    send(&mut hosts, offline);
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    info_lands(&mut hosts, id, native_info());
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert!(hosts.ui_view().get(id).unwrap().work_available());
    hosts.get_mut(id).unwrap().native.error = Some("unavailable".into());
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    hosts.get_mut(id).unwrap().native.error = None;
    // No identity to send with in this offline test; it fails before any network request and
    // keeps no fallback.
    let not_ready = hosts.workstation_workspaces(id, &request).unwrap_err();
    assert!(matches!(
        not_ready,
        nightjar_core::http::Error::InvalidIdentity(_)
    ));

    // Permission lost: View withdrawn while the listing and other gaming grants remain.
    granted["permissions"]["view"] = false.into();
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(granted.clone()).unwrap(),
    );
    assert!(!hosts.offers_workstation_workspaces(id));
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
    let lost = hosts.workstation_workspaces(id, &request).unwrap_err();
    assert_eq!(
        lost.api_error().unwrap().code,
        ErrorCode::PermissionRequired
    );

    // A refreshed listing that withdraws the feature also disables it.
    granted["permissions"]["view"] = true.into();
    granted["features"] = serde_json::json!([]);
    native_lands(&mut hosts, id, serde_json::from_value(granted).unwrap());
    assert!(!hosts.offers_workstation_workspaces(id));
}

#[test]
fn idle_workstation_control_host_offers_work_tab_without_workspaces_feature() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid-ctrl")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    let control_only = serde_json::json!({
        "api_version": 1,
        "host": { "name": "Studio PC", "version": "8.0.0", "unique_id": "uid-ctrl" },
        "features": ["library", "workstation.control.v1"],
        "permissions": { "list": true, "view": true, "launch": true, "host_control": true }
    });
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(control_only.clone()).unwrap(),
    );
    assert!(hosts.offers_workstation_control(id));
    assert!(!hosts.offers_workstation_workspaces(id));
    assert!(hosts.ui_view().get(id).unwrap().work_available());

    // Repeated serverinfo polls on a control-only host must NOT clear work_offered or full_at!
    let full_at_before = hosts.get(id).unwrap().native.full_at;
    info_lands(&mut hosts, id, native_info());
    assert!(hosts.offers_workstation_control(id));
    assert!(hosts.ui_view().get(id).unwrap().work_available());
    assert_eq!(hosts.get(id).unwrap().native.full_at, full_at_before);

    // Disconnect clears the freshness marker; reconnecting serverinfo alone MUST NOT restore
    // Work from stale pre-disconnect permissions until a fresh native capabilities read lands!
    let host = hosts.get(id).unwrap();
    let offline = Event::Info {
        path: InfoPath::Pinned,
        id,
        seq: host.info_seq + 1,
        address: host.record.address.clone(),
        result: Err("offline".into()),
    };
    send(&mut hosts, offline);
    assert!(!hosts.offers_workstation_control(id));
    assert!(!hosts.ui_view().get(id).unwrap().work_available());

    info_lands(&mut hosts, id, native_info());
    assert!(
        !hosts.offers_workstation_control(id),
        "reconnecting serverinfo without fresh native read must not restore Work control"
    );
    assert!(
        !hosts.ui_view().get(id).unwrap().work_available(),
        "reconnecting serverinfo without fresh native read must not expose Work tab"
    );

    // Fresh post-reconnect native read restores Work control cleanly.
    native_lands(
        &mut hosts,
        id,
        serde_json::from_value(control_only.clone()).unwrap(),
    );
    assert!(hosts.offers_workstation_control(id));
    assert!(hosts.ui_view().get(id).unwrap().work_available());

    let mut no_view = control_only;
    no_view["permissions"]["view"] = false.into();
    native_lands(&mut hosts, id, serde_json::from_value(no_view).unwrap());
    assert!(!hosts.offers_workstation_control(id));
    assert!(!hosts.ui_view().get(id).unwrap().work_available());
}

// A PC's remote address: its own ExternalIP, else this device's STUN answer, tried last.
#[test]
fn the_remote_address_is_the_pcs_external_ip_else_stun() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    send(
        &mut hosts,
        Event::Remote {
            id,
            result: Ok(Some(Ipv4Addr::new(93, 184, 216, 34))),
        },
    );
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("93.184.216.34")
    );
    let record = &hosts.list[0].record;
    assert_eq!(
        poll_addresses(record),
        ["192.0.2.1", "93.184.216.34"],
        "after the LAN address"
    );

    let external = |ip: &str| {
        let mut info = native_info();
        info.external_ip = Some(ip.into());
        info
    };
    info_lands(&mut hosts, id, external("10.0.0.5"));
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("93.184.216.34"),
        "a private ExternalIP is no remote address"
    );
    info_lands(&mut hosts, id, external("151.101.1.1"));
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("151.101.1.1"),
        "the PC's own replaces STUN's"
    );
    send(
        &mut hosts,
        Event::Remote {
            id,
            result: Ok(Some(Ipv4Addr::new(93, 184, 216, 34))),
        },
    );
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("151.101.1.1"),
        "and stays over a later STUN answer"
    );
    send(
        &mut hosts,
        Event::Remote {
            id,
            result: Err(std::io::Error::other("unreachable")),
        },
    );
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("151.101.1.1")
    );
}

// A poll lists each address once; only a public IPv4 ExternalIP becomes the remote address.
#[test]
fn the_remote_address_is_listed_once_and_only_public() {
    let mut record = paired_record("uid");
    record.other_addresses = vec!["fe80::1".into()];
    record.remote_address = Some("fe80::1".into());
    assert_eq!(
        poll_addresses(&record),
        ["192.0.2.1", "fe80::1"],
        "listed once"
    );
    assert_eq!(public_ipv4(" 151.101.1.1 "), Some("151.101.1.1".into()));
    for local in [
        "192.168.1.2",
        "10.1.1.1",
        "172.16.0.1",
        "127.0.0.1",
        "169.254.1.1",
        "0.0.0.0",
        "198.51.100.1",
        "x",
    ] {
        assert_eq!(public_ipv4(local), None, "{local}");
    }
}

// Away from home only the remote address answers: requests go there, but the PC keeps its
// LAN address, so a hairpin NAT at home does not turn home streams into internet ones.
#[test]
fn the_remote_address_reaches_the_pc_but_never_becomes_its_own() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    send(
        &mut hosts,
        Event::Remote {
            id,
            result: Ok(Some(Ipv4Addr::new(93, 184, 216, 34))),
        },
    );
    let answer = |hosts: &mut Hosts, address: &str| {
        let seq = hosts.get(id).unwrap().info_seq + 1;
        send(
            hosts,
            Event::Info {
                path: InfoPath::Pinned,
                id,
                seq,
                address: address.into(),
                result: Ok(Box::new(native_info())),
            },
        );
    };
    answer(&mut hosts, "93.184.216.34");
    let host = hosts.get(id).unwrap();
    assert_eq!(
        host.record.address, "192.0.2.1",
        "the remote address is not promoted"
    );
    assert_eq!(
        host.connect_address(),
        "93.184.216.34",
        "but requests and streams go there"
    );
    assert_eq!(host.connect_record().address, "93.184.216.34");
    assert_eq!(
        poll_addresses(&host.record),
        ["192.0.2.1", "93.184.216.34"],
        "the LAN is tried first again"
    );

    answer(&mut hosts, "192.0.2.1");
    let host = hosts.get(id).unwrap();
    assert_eq!(host.record.address, "192.0.2.1");
    assert_eq!(
        host.connect_address(),
        "192.0.2.1",
        "back home the LAN is the primary"
    );

    // Pinned, the pinned address is the only one used.
    answer(&mut hosts, "93.184.216.34");
    assert!(hosts.pin_address(id, Some("192.0.2.1")));
    assert_eq!(hosts.get(id).unwrap().connect_address(), "192.0.2.1");
    assert_eq!(
        poll_addresses(&hosts.get(id).unwrap().record),
        ["192.0.2.1"]
    );
}

// A record an older build saved with the remote address as its own: the LAN answers first
// and takes its place back, and an mDNS sighting does so at once.
#[test]
fn the_lan_address_comes_back_from_a_saved_remote_one() {
    let mut record = paired_record("uid");
    record.address = "93.184.216.34".into();
    record.other_addresses = vec!["192.0.2.1".into()];
    record.remote_address = Some("93.184.216.34".into());
    assert_eq!(
        poll_addresses(&record),
        ["192.0.2.1", "93.184.216.34"],
        "the remote address goes last"
    );

    let mut hosts = Hosts::without_discovery(vec![record.clone()], Arc::new(|| {}));
    let id = hosts.list[0].id;
    send(
        &mut hosts,
        Event::Info {
            path: InfoPath::Pinned,
            id,
            seq: 1,
            address: "192.0.2.1".into(),
            result: Ok(Box::new(native_info())),
        },
    );
    let host = hosts.get(id).unwrap();
    assert_eq!(host.record.address, "192.0.2.1");
    assert!(
        host.record.other_addresses.is_empty(),
        "the remote address stays only the remote one"
    );
    assert_eq!(host.record.remote_address.as_deref(), Some("93.184.216.34"));

    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    assert!(hosts.apply_discovery("PC".into(), vec!["192.0.2.1".parse().unwrap()], 0));
    assert_eq!(hosts.list[0].record.address, "192.0.2.1");
    assert_eq!(hosts.list[0].connect_address(), "192.0.2.1");
}

pub(super) fn sight(hosts: &mut Hosts, name: &str, address: &str, port: u16) -> bool {
    hosts.apply_discovery(name.into(), vec![address.parse().unwrap()], port)
}

#[test]
fn wake_rechecks_stay_on_the_lan_and_respect_the_pin() {
    let mut record = HostRecord {
        address: "127.0.0.2".into(),
        other_addresses: vec![
            "desk.local".into(),
            "pc.example".into(),
            "93.184.216.34".into(),
        ],
        remote_address: Some("192.0.2.5".into()),
        ..Default::default()
    };
    let new = ["127.0.0.3".to_owned()];
    assert_eq!(
        poll::lan_check_addresses(&record, &[]),
        ["127.0.0.2", "desk.local"]
    );
    assert_eq!(
        poll::lan_check_addresses(&record, &new),
        ["127.0.0.3", "127.0.0.2", "desk.local"]
    );
    let partial = [
        "::1".into(),
        "desk.local".into(),
        "::1".into(),
        "pc.example".into(),
    ];
    assert_eq!(
        poll::lan_check_addresses(&record, &partial),
        ["::1", "desk.local", "127.0.0.2"]
    );
    // What one network card alone reaches is asked last, however it was announced.
    assert_eq!(
        poll::lan_check_addresses(&record, &["fe80::7%en0".into(), "127.0.0.3".into()]),
        ["127.0.0.3", "127.0.0.2", "desk.local", "fe80::7%en0"]
    );
    record.pinned_address = Some("desk.local".into());
    assert_eq!(poll::lan_check_addresses(&record, &new), ["desk.local"]);
    record.pinned_address = Some("pc.example".into());
    assert!(poll::lan_check_addresses(&record, &new).is_empty());
}

#[test]
fn a_missed_lan_recheck_leaves_the_full_polls_answer_eligible() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let host = &mut hosts.list[0];
    let id = host.id;
    host.background_poll = Some(1);
    host.asked_poll = Some(2);
    host.poll_seq = 2;
    host.polling = true;
    send(&mut hosts, Event::LanMiss { id, seq: 2 });
    assert!(hosts.list[0].asked_poll.is_none());
    assert_eq!(hosts.list[0].background_poll, Some(1));
    send(
        &mut hosts,
        Event::Info {
            id,
            seq: 1,
            address: "192.0.2.1".into(),
            path: InfoPath::Pinned,
            result: Ok(Box::new(native_info())),
        },
    );
    assert!(hosts.list[0].background_poll.is_none());
    assert_eq!(hosts.list[0].reach, Reach::Online);
}

#[test]
fn rediscovery_checks_a_changed_lease_beside_a_slow_poll_before_saving_it() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    let (wake, ready) = channel();
    let mut hosts = Hosts::without_discovery(
        vec![HostRecord {
            unique_id: "uid".into(),
            address: "127.0.0.2".into(),
            other_addresses: vec!["::1".into()],
            http_port: port,
            ..Default::default()
        }],
        Arc::new(move || {
            let _ = wake.send(());
        }),
    );
    hosts.set_identity(Arc::new(ClientIdentity::generate().unwrap()));
    let id = hosts.list[0].id;
    hosts.list[0].reach = Reach::Offline;
    hosts.list[0].poll_seq = 1;
    hosts.list[0].background_poll = Some(1);
    hosts.list[0].polling = true;
    let server = std::thread::spawn(move || {
        for uuid in ["other", "uid", "uid"] {
            let (mut client, _) = socket.accept().unwrap();
            let mut reader = BufReader::new(&client);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 && !line.ends_with("\r\n\r\n") {}
            let body = format!(
                r#"<root status_code="200"><uniqueid>{uuid}</uniqueid><PairStatus>0</PairStatus><state>MJ_SERVER_FREE</state></root>"#
            );
            write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    // Same IPv6, new IPv4. A sighting is a hint, even when it overlaps a known PC.
    let addresses = vec!["127.0.0.1".parse().unwrap(), "::1".parse().unwrap()];
    assert!(!hosts.apply_discovery("PC".into(), addresses, port));
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(hosts.list[0].record.address, "127.0.0.2");
    ready
        .recv_timeout(Duration::from_secs(10))
        .expect("sighting checked immediately");
    hosts.drain(&egui::Context::default());
    assert_eq!(hosts.list[0].record.unique_id, "uid");
    assert_eq!(hosts.list[0].record.address, "127.0.0.2");
    assert_eq!(hosts.list[0].reach, Reach::Offline);

    // A wake retries locally even while a pre-wake internet lookup is still outstanding.
    hosts.list[0].last_poll = Some(Instant::now() - POLL_INTERVAL);
    assert!(hosts.poll_tracked(false, Some(id)));
    assert!(
        !hosts.poll_tracked(false, Some(id)),
        "no duplicate in-flight probe"
    );
    ready
        .recv_timeout(Duration::from_secs(10))
        .expect("wake checked the LAN again");
    assert!(hosts.drain(&egui::Context::default()).1);
    assert_eq!(hosts.list[0].record.address, "127.0.0.1");
    assert!(
        hosts.list[0]
            .record
            .other_addresses
            .contains(&"127.0.0.2".into())
    );
    send(
        &mut hosts,
        Event::Info {
            id,
            seq: 1,
            address: "127.0.0.2".into(),
            path: InfoPath::Plain,
            result: Err("old poll".into()),
        },
    );
    assert_eq!(hosts.list[0].reach, Reach::Online);
    assert!(hosts.list[0].background_poll.is_none());

    // On the next wake mDNS only returns the stale IPv6 route. The last
    // verified IPv4 address still answers beside an outstanding full poll.
    let host = &mut hosts.list[0];
    host.reach = Reach::Offline;
    host.poll_seq += 1;
    host.background_poll = Some(host.poll_seq);
    host.polling = true;
    assert!(!sight(&mut hosts, "PC", "::1", port));
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    hosts.drain(&egui::Context::default());
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(hosts.list[0].reach, Reach::Online);
    assert_eq!(hosts.list[0].record.address, "127.0.0.1");
    server.join().unwrap();
}

// Nightjar #7: two hosts on one machine share an address, so a sighting is a listed PC only
// at its port too. Either side may write the default port as 0.
#[test]
fn a_sighting_is_a_listed_pc_at_its_address_and_port() {
    let listed = |port, other: &str| {
        let record = HostRecord {
            address: "192.0.2.1".into(),
            other_addresses: vec![other.into()],
            http_port: port,
            ..Default::default()
        };
        Hosts::without_discovery(vec![record], Arc::new(|| {}))
    };
    for (saved, sighted) in [
        (0, 0),
        (0, DEFAULT_HTTP_PORT),
        (DEFAULT_HTTP_PORT, 0),
        (48989, 48989),
    ] {
        for address in ["192.0.2.1", "192.0.2.2"] {
            let mut hosts = listed(saved, "192.0.2.2");
            sight(&mut hosts, "Desk", address, sighted);
            assert_eq!(
                hosts.list.len(),
                1,
                "{address}, saved {saved}, seen {sighted}"
            );
            assert_eq!(
                (
                    hosts.list[0].record.name.as_str(),
                    hosts.list[0].record.http_port
                ),
                ("Desk", saved),
                "its name, and its port as saved"
            );
        }
    }
    // Another port is another PC, listed once however often it is seen.
    for (saved, sighted) in [
        (48989, 0),
        (48989, DEFAULT_HTTP_PORT),
        (0, 48989),
        (DEFAULT_HTTP_PORT, 48989),
    ] {
        for address in ["192.0.2.1", "192.0.2.2"] {
            let mut hosts = listed(saved, "192.0.2.2");
            for _ in 0..3 {
                sight(&mut hosts, "Desk", address, sighted);
            }
            let pcs: Vec<(&str, &str, u16)> = hosts
                .list
                .iter()
                .map(|h| {
                    (
                        h.record.name.as_str(),
                        h.record.address.as_str(),
                        h.record.http_port,
                    )
                })
                .collect();
            assert_eq!(
                pcs,
                [
                    ("", "192.0.2.1", saved),
                    ("Desk", address, http_port(sighted))
                ],
                "saved {saved}, seen {sighted}"
            );
        }
    }
}

// Once the worker verifies an alias it still resolves to the listed PC.
#[test]
fn a_sighting_that_answers_with_a_listed_pcs_unique_id_is_that_pc() {
    for address in ["192.0.2.1", "192.0.2.7"] {
        let mut record = paired_record("uid");
        (record.http_port, record.manual) = (48989, true);
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let known = hosts.list[0].id;
        sight(&mut hosts, "Desk", address, 0);
        assert_eq!(
            hosts.list.len(),
            2,
            "{address}: another port, so another PC until it answers"
        );
        let seen = hosts.list[1].id;
        info_lands(&mut hosts, seen, native_info_of("uid", true));
        assert_eq!(hosts.list.len(), 1, "{address}");
        let host = &hosts.list[0];
        assert_eq!(
            (host.id, host.record.http_port, host.record.manual),
            (known, 48989, true),
            "{address}: the PC as it was listed"
        );
        assert!(
            host.record.server_certificate.is_some(),
            "{address}: still paired"
        );
        assert!(
            host.record.address == address
                || host.record.other_addresses.iter().any(|a| a == address),
            "{address}: {:?}",
            host.record
        );
        for _ in 0..2 {
            sight(&mut hosts, "Desk", address, DEFAULT_HTTP_PORT);
            let checking = hosts.list[1].id;
            info_lands(&mut hosts, checking, native_info_of("uid", true));
        }
        assert_eq!(hosts.list.len(), 1, "{address}: seen again, it is that PC");

        // Another PC on a third port there is its own, also once it has answered.
        sight(&mut hosts, "Den", address, 50000);
        let den = hosts.list[1].id;
        info_lands(&mut hosts, den, native_info_of("den", false));
        sight(&mut hosts, "Den", address, 50000);
        assert_eq!(
            hosts
                .list
                .iter()
                .map(|h| (h.id, h.record.http_port))
                .collect::<Vec<_>>(),
            [(known, 48989), (den, 50000)],
            "{address}"
        );

        // Forgotten, the PC is found again like any other.
        hosts.remove(known);
        sight(&mut hosts, "Desk", address, 0);
        assert_eq!(
            hosts
                .list
                .iter()
                .map(|h| h.record.http_port)
                .collect::<Vec<_>>(),
            [50000, DEFAULT_HTTP_PORT],
            "{address}"
        );
    }
}

// A PC added by hand with its own port and the one discovery finds at the default port of
// the same address are two PCs: neither takes the other's place, neither is listed twice.
#[test]
fn a_pc_added_by_hand_with_a_port_stays_beside_the_one_found_at_the_default_port() {
    let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    let own = hosts.add_manual("192.0.2.1", Some(48989));
    for port in [0, DEFAULT_HTTP_PORT, 0] {
        sight(&mut hosts, "Desk", "192.0.2.1", port);
    }
    assert_eq!(hosts.list.len(), 2, "the one at the default port, once");
    let by_hand = &hosts.get(own).unwrap().record;
    assert_eq!(
        (by_hand.name.as_str(), by_hand.http_port, by_hand.manual),
        ("", 48989, true),
        "not the found PC's name or port"
    );
    let found = hosts.list[1].id;
    let record = &hosts.list[1].record;
    assert_eq!(
        (record.name.as_str(), record.http_port, record.manual),
        ("Desk", DEFAULT_HTTP_PORT, false)
    );

    // Each is seen and added again as itself.
    sight(&mut hosts, "Den", "192.0.2.1", 48989);
    assert_eq!(hosts.get(own).unwrap().record.name, "Den");
    assert_eq!(hosts.add_manual("192.0.2.1", Some(48989)), own);
    assert_eq!(
        hosts.add_manual("192.0.2.1", Some(DEFAULT_HTTP_PORT)),
        found
    );
    assert_eq!(hosts.list.len(), 2);

    // By hand at the default port, saved as 0 by an older build: discovery's is that PC.
    let mut hosts = Hosts::without_discovery(
        vec![HostRecord {
            address: "192.0.2.1".into(),
            manual: true,
            ..Default::default()
        }],
        Arc::new(|| {}),
    );
    sight(&mut hosts, "Desk", "192.0.2.1", DEFAULT_HTTP_PORT);
    assert_eq!(
        hosts.add_manual("192.0.2.1", Some(DEFAULT_HTTP_PORT)),
        hosts.list[0].id
    );
    assert_eq!(
        (
            hosts.list.len(),
            hosts.list[0].record.name.as_str(),
            hosts.list[0].record.manual
        ),
        (1, "Desk", true)
    );
}

// A PC that answered on a second port with its unique ID stays that PC there after Nightjar
// restarts. Recheck the port before treating a new sighting as that PC.
#[test]
fn a_port_that_answered_as_a_listed_pc_is_saved_with_it() {
    let mut record = paired_record("uid");
    record.http_port = 48989;
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    let known = hosts.list[0].id;
    sight(&mut hosts, "Desk", "192.0.2.1", 0);
    let seen = hosts.list[1].id;
    info_lands(&mut hosts, seen, native_info_of("uid", true));
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(
        (hosts.list[0].id, hosts.list[0].record.http_port),
        (known, 48989)
    );
    assert_eq!(hosts.list[0].record.other_http_ports, [DEFAULT_HTTP_PORT]);
    // Seen and merged there again, the port is listed once.
    sight(&mut hosts, "Desk", "192.0.2.1", 0);
    let checking = hosts.list[1].id;
    info_lands(&mut hosts, checking, native_info_of("uid", true));
    assert_eq!(
        (
            hosts.list.len(),
            hosts.list[0].record.other_http_ports.len()
        ),
        (1, 1)
    );

    let saved = serde_json::to_string(&hosts.records()).unwrap();
    let records: Vec<HostRecord> = serde_json::from_str(&saved).unwrap();
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    for port in [0, DEFAULT_HTTP_PORT] {
        sight(&mut hosts, "Desk", "192.0.2.1", port);
    }
    assert_eq!(hosts.list.len(), 2, "one recheck for both announcements");
    let checking = hosts.add_manual("192.0.2.1", None);
    info_lands(&mut hosts, checking, native_info_of("uid", true));
    assert_eq!(
        hosts.canonical_id(checking),
        hosts.list[0].id,
        "added by hand there, it is that PC too"
    );
    assert_eq!(hosts.list.len(), 1);
    // Another port there is still another PC.
    sight(&mut hosts, "Den", "192.0.2.1", 50000);
    assert_eq!(hosts.list.len(), 2);

    // A hosts file from before the field loads with none.
    let old: Vec<HostRecord> =
        serde_json::from_str(r#"[{"address":"192.0.2.1","http_port":48989,"manual":true}]"#)
            .unwrap();
    assert!(old[0].other_http_ports.is_empty());
}

// The ports go with the PC that answered there: another PC answering at its address has none.
#[test]
fn another_pc_at_the_address_drops_the_saved_ports() {
    let mut record = paired_record("uid");
    record.other_http_ports = vec![DEFAULT_HTTP_PORT];
    record.http_port = 48989;
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info_of("another", false));
    assert!(hosts.list[0].record.other_http_ports.is_empty());
    sight(&mut hosts, "Desk", "192.0.2.1", DEFAULT_HTTP_PORT);
    assert_eq!(hosts.list.len(), 2);
}

// Added by hand without a port is the PC at the default port, never one listed at that
// address under another port.
#[test]
fn a_pc_added_by_hand_without_a_port_is_the_one_at_the_default_port() {
    let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    let other = hosts.add_manual("192.0.2.1", Some(48989));
    let plain = hosts.add_manual("192.0.2.1", None);
    assert_ne!(plain, other);
    assert_eq!(
        hosts.get(plain).unwrap().record.http_port,
        DEFAULT_HTTP_PORT
    );
    assert_eq!(hosts.add_manual("192.0.2.1", None), plain);
    assert_eq!(
        hosts.add_manual("192.0.2.1", Some(DEFAULT_HTTP_PORT)),
        plain
    );
    assert_eq!(hosts.add_manual("192.0.2.1", Some(48989)), other);
    assert_eq!(hosts.list.len(), 2);
    // Discovery at the default port finds the one added without a port.
    sight(&mut hosts, "Desk", "192.0.2.1", 0);
    assert_eq!(
        (
            hosts.list.len(),
            hosts.get(plain).unwrap().record.name.as_str()
        ),
        (2, "Desk")
    );

    // Saved as 0 by an older build, a PC added without a port is still that one.
    let mut hosts = Hosts::without_discovery(
        vec![HostRecord {
            address: "192.0.2.1".into(),
            manual: true,
            ..Default::default()
        }],
        Arc::new(|| {}),
    );
    assert_eq!(hosts.add_manual("192.0.2.1", None), hosts.list[0].id);
    assert_eq!(hosts.list.len(), 1);
}

// Test speed goes to a Sunshine-family PC only once it said it has Foundation's test; stock
// Sunshine, Apollo and Vibepollo do not. Rubylight keeps its own test without asking.
#[test]
fn the_bandwidth_test_is_offered_only_where_the_pc_has_one() {
    let sunshine = |unique_id: &str| {
        let xml = format!(
            "<root status_code=\"200\"><uniqueid>{unique_id}</uniqueid><state>SUNSHINE_SERVER_FREE</state>\
                <PairStatus>1</PairStatus><appversion>7.1.431.-1</appversion><SunshineVersion>2025.1</SunshineVersion></root>"
        );
        ServerInfo::parse(&xml, 47989).unwrap()
    };
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, sunshine("uid"));
    assert!(
        !hosts.list[0].bandwidth_test(),
        "not before the PC answered"
    );
    send(
        &mut hosts,
        Event::FoundationProbe {
            id,
            epoch: 0,
            unique_id: "uid".into(),
            found: Some(false),
        },
    );
    assert!(!hosts.list[0].bandwidth_test(), "stock Sunshine");
    hosts.list[0].foundation_probe = None;
    send(
        &mut hosts,
        Event::FoundationProbe {
            id,
            epoch: 0,
            unique_id: "other".into(),
            found: Some(true),
        },
    );
    assert!(!hosts.list[0].bandwidth_test(), "another PC's answer");
    send(
        &mut hosts,
        Event::FoundationProbe {
            id,
            epoch: 0,
            unique_id: "uid".into(),
            found: Some(true),
        },
    );
    assert!(hosts.list[0].bandwidth_test(), "Foundation Sunshine");
    info_lands(&mut hosts, id, sunshine("another-pc-uid"));
    assert_eq!(
        hosts.list[0].foundation_probe, None,
        "another PC at this address is asked again"
    );

    let rubylight = "<root status_code=\"200\"><uniqueid>uid</uniqueid><state>SUNSHINE_SERVER_FREE</state><PairStatus>1</PairStatus>\
            <RustHostVersion>3.0.0</RustHostVersion><PyroWaveBandwidthProbeBytes>33554432</PyroWaveBandwidthProbeBytes></root>";
    info_lands(&mut hosts, id, ServerInfo::parse(rubylight, 47989).unwrap());
    assert_eq!(hosts.list[0].foundation_probe, None);
    assert!(
        hosts.list[0].bandwidth_test(),
        "Rubylight's PyroWave test, without asking"
    );
}

pub(crate) fn paired_record(unique_id: &str) -> HostRecord {
    HostRecord {
        pace: None,
        unique_id: unique_id.into(),
        name: "PC".into(),
        alias: None,
        address: "192.0.2.1".into(),
        http_port: 0,
        https_port: 0,
        other_addresses: Vec::new(),
        other_http_ports: Vec::new(),
        pinned_address: None,
        remote_address: None,
        server_certificate: Some("pem".into()),
        mac: None,
        wake_macs: Vec::new(),
        wake_broadcasts: Vec::new(),
        own_wake_macs: Vec::new(),
        manual: true,
        settings: None,
        app_settings: Default::default(),
        quit_on_leave: Default::default(),
        notices: Default::default(),
        full_chroma: Default::default(),
        internet_play: Default::default(),
        ..Default::default()
    }
}

pub(super) fn library() -> Library {
    serde_json::from_str(include_str!(
        "../../../native-api/tests/fixtures/library.json"
    ))
    .unwrap()
}

pub(super) fn session(state: &str) -> Session {
    let text = include_str!("../../../native-api/tests/fixtures/session.json")
        .replace("\"suspended\"", &format!("\"{state}\""));
    serde_json::from_str(&text).unwrap()
}

pub(super) fn full_read(session: Session) -> Box<NativeRead> {
    Box::new(NativeRead {
        pairing_requests: Vec::new(),
        workstation_status: None,
        capabilities: None,
        library: Some(library().into()),
        session: Ok(session),
        wake: None,
        wake_relay: None,
        update: None,
    })
}

#[test]
fn wake_uses_the_last_real_mac_across_pairing_polls_and_restart() {
    let mut record = paired_record("uid");
    // Older versions saved the placeholder from the first unpaired HTTP reply.
    record.mac = Some("00:00:00:00:00:00".into());
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    let id = hosts.list[0].id;
    for (reported, expected) in [
        ("02:AA:BB:CC:DD:01", "02:AA:BB:CC:DD:01"),
        ("00-00-00-00-00-00", "02:AA:BB:CC:DD:01"),
        ("unknown", "02:AA:BB:CC:DD:01"),
        ("02:AA:BB:CC:DD:02", "02:AA:BB:CC:DD:02"),
    ] {
        let mut info = native_info();
        info.mac_address = Some(reported.into());
        info_lands(&mut hosts, id, info);
        assert_eq!(hosts.list[0].record.mac.as_deref(), Some(expected));
    }
    let saved = serde_json::to_string(&hosts.records()).unwrap();
    let restored = Hosts::without_discovery(serde_json::from_str(&saved).unwrap(), Arc::new(|| {}));
    let record = &restored.list[0].record;
    assert!(record.can_wake());
    assert_eq!(record.mac.as_deref(), Some("02:AA:BB:CC:DD:02"));
}

#[test]
fn wake_targets_follow_the_pc_and_stay_when_they_could_not_be_read() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let mut read = |wake: Option<(Vec<String>, Vec<String>)>| {
        let mut native = full_read(session("idle"));
        native.wake = wake;
        hosts
            .sender
            .send(Event::Native {
                id,
                epoch: 0,
                seq: 1,
                result: Ok(native),
            })
            .unwrap();
        let changed = hosts.drain(&egui::Context::default()).1;
        (
            changed,
            hosts.list[0].record.wake_macs.clone(),
            hosts.list[0].record.wake_broadcasts.clone(),
        )
    };
    let targets = (
        vec!["0a:00:27:00:00:05".to_string()],
        vec!["10.0.0.255".to_string()],
    );
    assert_eq!(
        read(Some(targets.clone())),
        (true, targets.0.clone(), targets.1.clone()),
        "kept, and saved"
    );
    assert_eq!(
        read(Some(targets.clone())),
        (false, targets.0.clone(), targets.1.clone()),
        "the same ones save nothing"
    );
    assert_eq!(
        read(None),
        (false, targets.0.clone(), targets.1.clone()),
        "a failed read keeps them"
    );
    assert_eq!(
        read(Some((Vec::new(), Vec::new()))),
        (true, Vec::new(), Vec::new()),
        "a PC without wake has none"
    );
}

pub(super) fn send(hosts: &mut Hosts, event: Event) {
    hosts.sender.send(event).unwrap();
    hosts.drain(&egui::Context::default());
}

#[test]
fn a_hosts_networks_epoch_change_asks_for_its_addresses_again() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let epoch = |value: u64| {
        let xml = format!(
            "<?xml version=\"1.0\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state><RustHostVersion>3.0.0</RustHostVersion><PrivateNetworksEpoch>{value}</PrivateNetworksEpoch></root>"
        );
        ServerInfo::parse(&xml, 47989).unwrap()
    };
    info_lands(&mut hosts, id, epoch(1));
    hosts.get_mut(id).unwrap().internet_read = Some(Instant::now());
    info_lands(&mut hosts, id, epoch(1));
    assert!(hosts.get(id).unwrap().internet_read.is_some());
    info_lands(&mut hosts, id, epoch(2));
    assert!(hosts.get(id).unwrap().internet_read.is_none());
}

#[test]
fn wait_quits_blocks_until_inflight_quit_guard_finishes() {
    let mut hosts = Hosts::without_discovery(vec![], Arc::new(|| {}));
    assert!(!hosts.has_pending_quits());
    let pending = Arc::new((Mutex::new(false), Condvar::new()));
    hosts.pending_quits.push(Arc::clone(&pending));
    assert!(hosts.has_pending_quits());

    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done_bg = Arc::clone(&done);
    let guard = QuitGuard(pending);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        done_bg.store(true, std::sync::atomic::Ordering::Release);
        drop(guard);
    });

    hosts.wait_quits(Duration::from_secs(2));
    assert!(
        done.load(std::sync::atomic::Ordering::Acquire),
        "shutdown wait must block until QuitGuard drops"
    );
    assert!(!hosts.has_pending_quits());
}

fn hosts_with_igdb() -> Hosts {
    struct NoopHttp;
    impl crate::game_info::Http for NoopHttp {
        fn send(&self, _: &nightjar_policy::game_info::job::Request) -> crate::game_info::Answer {
            crate::game_info::Answer {
                status: 0,
                retry_after: None,
                body: Vec::new(),
            }
        }
        fn store(&self, id: u32) -> Option<Vec<u8>> {
            (id == 7).then(|| {
                br#"{"7":{"success":true,"data":{"steam_appid":7,"genres":[{"description":"Racing"}]}}}"#
                    .to_vec()
            })
        }
    }
    hosts_with(Box::new(NoopHttp), "nightjar-game-info-unused")
}

fn hosts_with(http: Box<dyn crate::game_info::Http>, folder: &str) -> Hosts {
    let folder = std::env::temp_dir().join(folder);
    let _ = std::fs::remove_dir_all(&folder);
    let mut hosts = Hosts::without_discovery(vec![], Arc::new(|| {}));
    let keys = nightjar_policy::game_info::job::Keys {
        igdb_client_id: "id".into(),
        igdb_client_secret: "secret".into(),
        ..Default::default()
    };
    hosts.game_info = Some(Arc::new(crate::game_info::GameInfo::new(
        &folder, keys, http,
    )));
    hosts
}

#[cfg(not(feature = "demo-library"))]
#[test]
fn an_igdb_failure_does_not_disable_or_undo_a_steam_lookup() {
    use nightjar_policy::game_info::cache::{Facts, Outcome, Record};

    let mut hosts = hosts_with_igdb();
    let failed = Record {
        key: "steam:7".into(),
        info: Outcome::Failed,
        ..Default::default()
    };
    Arc::make_mut(&mut hosts.facts_asked).insert(failed.key.clone());
    hosts.game_info_landed(failed.clone());
    assert!(hosts.facts_asked.contains("steam:7"));
    hosts.store_lookup(7, true);
    let Ok(Event::StoreFacts {
        id: 7,
        fetch: true,
        facts,
    }) = hosts.events.recv_timeout(Duration::from_secs(5))
    else {
        panic!("no answer to the press")
    };
    let chosen = Facts {
        steam_id: Some(7),
        genres: vec!["Racing".into()],
        ..Default::default()
    };
    hosts.store_facts_landed(7, true, facts);
    hosts.game_info_landed(failed);
    assert_eq!(hosts.facts.get("steam:7"), Some(&chosen));
    hosts.set_game_info_keys(Default::default());
    hosts.game_info_landed(Record {
        key: "steam:8".into(),
        facts: Some(Facts {
            genres: vec!["Adventure".into()],
            ..Default::default()
        }),
        ..Default::default()
    });
    assert!(!hosts.facts.contains_key("steam:8"));
    assert_eq!(hosts.facts.get("steam:7"), Some(&chosen));
}

/// Steam's info came over IGDB's and there was no way back to it.
#[cfg(not(feature = "demo-library"))]
#[test]
fn steams_info_keeps_igdbs_and_igdb_can_be_asked_again() {
    use nightjar_policy::game_info::job::{Request, Service};
    use nightjar_policy::game_info::names;

    /// IGDB answers from the second round on, as after a wait or a corrected key.
    struct Both(Arc<std::sync::atomic::AtomicBool>);
    impl crate::game_info::Http for Both {
        fn send(&self, request: &Request) -> crate::game_info::Answer {
            let up = self.0.load(std::sync::atomic::Ordering::Relaxed);
            let body = match request.service {
                Service::Twitch => r#"{"access_token":"t","expires_in":5000000}"#,
                _ if !up => "[]",
                _ if request.url.contains("external_games") => r#"[{"id":1,"game":9}]"#,
                _ if request.url.contains("time_to_beat") => {
                    r#"[{"id":1,"game_id":9,"normally":36000}]"#
                }
                _ => {
                    r#"[{"id":9,"name":"Test","summary":"IGDB's.","rating":88.0,"rating_count":5}]"#
                }
            };
            crate::game_info::Answer {
                status: 200,
                retry_after: None,
                body: body.into(),
            }
        }
        fn store(&self, _: u32) -> Option<Vec<u8>> {
            Some(
                br#"{"7":{"success":true,"data":{"steam_appid":7,"short_description":"Steam's.","publishers":["Paper"]}}}"#
                    .to_vec(),
            )
        }
    }
    let up = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let folder = "nightjar-game-info-both";
    let mut hosts = hosts_with(Box::new(Both(up.clone())), folder);
    let info = hosts.game_info.clone().unwrap();
    let game = crate::game_info::game_of("Test", Some("steam:7"), None);
    let key = names::key(&game.name, game.steam);
    let wait = |hosts: &mut Hosts| match hosts.events.recv_timeout(Duration::from_secs(5)) {
        Ok(Event::StoreFacts { id, fetch, facts }) => hosts.store_facts_landed(id, fetch, facts),
        Ok(Event::IgdbFacts { key, result }) => hosts.igdb_facts_landed(key, result),
        _ => panic!("no answer to the press"),
    };

    // IGDB knows nothing yet: the page may ask again, and says so when nothing came.
    hosts.game_info_landed(info.record(&game, false).unwrap());
    assert!(hosts.igdb_missing.contains(&key));
    hosts.igdb_lookup(game.clone());
    wait(&mut hosts);
    assert_eq!(
        hosts.igdb_lookup,
        IgdbLookup::Failed {
            key: key.clone(),
            refused: false
        }
    );
    // A second press asks at once, though "not found" would hold for a week.
    up.store(true, std::sync::atomic::Ordering::Relaxed);
    hosts.igdb_lookup(game.clone());
    wait(&mut hosts);
    assert_eq!(hosts.igdb_lookup, IgdbLookup::Ready);
    assert!(!hosts.igdb_missing.contains(&key));
    assert_eq!(hosts.facts[&key].summary.as_deref(), Some("IGDB's."));

    // Steam's words now, and still IGDB's score and time.
    hosts.store_lookup(7, true);
    wait(&mut hosts);
    let both = hosts.facts[&key].clone();
    assert_eq!(both.summary.as_deref(), Some("Steam's."));
    assert_eq!((both.rating, both.normally), (Some(88), Some(36_000)));
    // A background answer changes nothing of that.
    hosts.game_info_landed(info.record(&game, false).unwrap());
    assert_eq!(hosts.facts[&key], both);

    // Back to IGDB's words, with what only Steam knew, also after a restart.
    hosts.igdb_lookup(game.clone());
    wait(&mut hosts);
    let back = &hosts.facts[&key];
    assert_eq!(back.summary.as_deref(), Some("IGDB's."));
    assert_eq!(
        (back.steam_id, back.publisher.as_deref()),
        (None, Some("Paper"))
    );
    let again = crate::game_info::GameInfo::new(
        &std::env::temp_dir().join(folder),
        info.keys(),
        Box::new(Both(up)),
    );
    assert!(again.store_facts(7, false).unwrap().behind);
    // Asked again, Steam's come first again.
    hosts.store_lookup(7, true);
    wait(&mut hosts);
    assert_eq!(hosts.facts[&key], both);
    // Without IGDB's keys nothing of it stays.
    hosts.set_game_info_keys(Default::default());
    assert_eq!(hosts.facts[&key].rating, None);
    assert_eq!(hosts.facts[&key].summary.as_deref(), Some("Steam's."));
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(folder));
}

#[test]
fn game_info_keys_removed_clears_cached_facts_and_retries_failed_entries() {
    let mut hosts = hosts_with_igdb();
    Arc::make_mut(&mut hosts.facts).insert(
        "entry-1".into(),
        nightjar_policy::game_info::cache::Facts {
            genres: vec!["Action".into()],
            ..Default::default()
        },
    );
    Arc::make_mut(&mut hosts.facts_asked).insert("entry-1".into());
    hosts
        .sender
        .send(Event::GameInfo(Box::new(
            nightjar_policy::game_info::cache::Record {
                key: "entry-1".into(),
                info: nightjar_policy::game_info::cache::Outcome::Failed,
                ..Default::default()
            },
        )))
        .unwrap();
    hosts.drain(&egui::Context::default());
    assert!(!hosts.facts_asked.contains("entry-1"));
    assert!(!hosts.facts.contains_key("entry-1"));
    // Failed again, it is not asked with every picture of the page that shows it.
    Arc::make_mut(&mut hosts.facts_asked).insert("entry-1".into());
    hosts.game_info_landed(nightjar_policy::game_info::cache::Record {
        key: "entry-1".into(),
        info: nightjar_policy::game_info::cache::Outcome::Failed,
        ..Default::default()
    });
    assert!(hosts.facts_asked.contains("entry-1"));

    Arc::make_mut(&mut hosts.facts).insert(
        "entry-2".into(),
        nightjar_policy::game_info::cache::Facts {
            genres: vec!["RPG".into()],
            ..Default::default()
        },
    );
    Arc::make_mut(&mut hosts.facts_asked).insert("entry-2".into());
    hosts.set_game_info_keys(nightjar_policy::game_info::job::Keys::default());
    assert!(hosts.facts.is_empty());
    assert!(hosts.facts_asked.is_empty());
}

#[test]
fn pin_move_external_ip_and_stun_keep_typed_endpoints_in_sync() {
    use nightjar_policy::hosts::EndpointSlot;

    let mut record = HostRecord {
        unique_id: "uid-sync".into(),
        name: "SyncEndpointHost".into(),
        address: "10.220.41.10".into(),
        http_port: 47989,
        other_addresses: vec!["10.220.41.20".into()],
        remote_address: Some("8.8.8.8".into()),
        local_endpoint: EndpointSlot::new("10.220.41.10", 47989),
        remote_endpoint: EndpointSlot::new("8.8.8.8", 47989),
        ..HostRecord::default()
    };
    let mut hosts = Hosts::without_discovery(vec![record.clone()], Arc::new(|| {}));
    let id = hosts.list[0].id;

    // Pinning and unpinning updates and clears pinned_endpoint alongside pinned_address.
    assert!(hosts.pin_address(id, Some("10.220.41.20")));
    assert_eq!(
        hosts.list[0].record.pinned_address.as_deref(),
        Some("10.220.41.20")
    );
    assert_eq!(
        hosts.list[0].record.pinned_endpoint,
        EndpointSlot::new("10.220.41.20", 47989)
    );
    assert!(hosts.pin_address(id, None));
    assert_eq!(hosts.list[0].record.pinned_address, None);
    assert_eq!(hosts.list[0].record.pinned_endpoint, None);
    // Re-syncing shared fields from slots must keep pinned_address cleared.
    record = hosts.list[0].record.clone();
    record.pinned_address = Some("10.220.41.20".into());
    record.sync_shared_from_slots();
    assert_eq!(record.pinned_address, None);

    // STUN remote update overwrites stale remote_endpoint directly.
    send(
        &mut hosts,
        Event::Remote {
            id,
            result: Ok(Some(Ipv4Addr::new(1, 1, 1, 1))),
        },
    );
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("1.1.1.1")
    );
    assert_eq!(
        hosts.list[0].record.remote_endpoint,
        EndpointSlot::new("1.1.1.1", 47989)
    );

    // ServerInfo move_to + external_ip overwrite stale local_endpoint and remote_endpoint.
    let mut info = native_info_of("uid-sync", true);
    info.hostname = "SyncEndpointHost".into();
    info.external_ip = Some("9.9.9.9".into());
    send(
        &mut hosts,
        Event::Info {
            id,
            seq: 1,
            address: "10.220.41.55".into(),
            path: InfoPath::Plain,
            result: Ok(Box::new(info)),
        },
    );
    assert_eq!(hosts.list[0].record.address, "10.220.41.55");
    assert_eq!(
        hosts.list[0].record.local_endpoint,
        EndpointSlot::new("10.220.41.55", 47989)
    );
    assert_eq!(
        hosts.list[0].record.remote_address.as_deref(),
        Some("9.9.9.9")
    );
    assert_eq!(
        hosts.list[0].record.remote_endpoint,
        EndpointSlot::new("9.9.9.9", 47989)
    );
}

/// A permission or a streaming app that comes a minute after the start is still found, and a
/// search that has its PC, cannot pair yet or never started is left alone.
#[test]
fn an_empty_search_asks_the_network_again() {
    let start = Instant::now();
    let due = start + poll::SEARCH_AGAIN_AFTER;
    let early = due - Duration::from_millis(1);
    assert!(poll::search_again_due(true, true, Some(start), due));
    assert!(!poll::search_again_due(true, true, Some(start), early));
    assert!(!poll::search_again_due(true, false, Some(start), due));
    assert!(!poll::search_again_due(false, true, Some(start), due));
    assert!(!poll::search_again_due(true, true, None, due));
}

/// Where multicast is blocked, a streaming app started after the first sweep is found by a later
/// one, without "Search again". Multicast that works needs none, and most searches do without.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
#[test]
fn an_empty_search_sweeps_the_subnet_again_now_and_then() {
    let start = Instant::now();
    let due = start + poll::SWEEP_AGAIN_AFTER;
    assert!(poll::sweep_again_due(false, Some(start), due));
    assert!(poll::sweep_again_due(false, None, start));
    assert!(!poll::sweep_again_due(true, Some(start), due));
    assert!(!poll::sweep_again_due(
        false,
        Some(start),
        start + poll::SEARCH_AGAIN_AFTER
    ));
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
#[test]
fn set_identity_launches_unicast_probe_once_per_generation_and_probe_batch_joins_all_workers() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // When Hosts::new runs before set_identity, discovery starts with `discovery_gen = Some(g)`
    // and `spawned_gen = None`. `set_identity` triggers the probe for generation `g` once.
    assert_eq!(
        poll::should_launch_unicast_probe(false, true, true, false, Some(1), None),
        None
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, false, true, false, Some(1), None),
        None
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, true, false, false, Some(1), None),
        None
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, true, true, true, Some(1), None),
        None
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, true, true, false, Some(1), Some(1)),
        None
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, true, true, false, Some(1), None),
        Some(1)
    );
    assert_eq!(
        poll::should_launch_unicast_probe(true, true, true, false, Some(2), Some(1)),
        Some(2)
    );

    // probe_batch_with must return the first answering IP in batch order AND join every worker
    // thread even when an early IP finishes before slower siblings.
    let batch = [
        Ipv4Addr::new(192, 0, 2, 10),
        Ipv4Addr::new(192, 0, 2, 11),
        Ipv4Addr::new(192, 0, 2, 12),
    ];
    let finished = AtomicUsize::new(0);
    let found = poll::probe_batch_with(&batch, |ip| {
        if ip != Ipv4Addr::new(192, 0, 2, 10) {
            std::thread::sleep(Duration::from_millis(30));
        }
        finished.fetch_add(1, Ordering::SeqCst);
        match ip.octets()[3] {
            10 => Some("FirstHost".into()),
            12 => Some("LaterHost".into()),
            _ => None,
        }
    });
    assert_eq!(
        found,
        Some((Ipv4Addr::new(192, 0, 2, 10), "FirstHost".into()))
    );
    assert_eq!(
        finished.load(Ordering::SeqCst),
        3,
        "every worker in the batch must finish before return"
    );
}
