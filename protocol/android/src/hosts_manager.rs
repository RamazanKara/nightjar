//! JNI bridge exports for `NightjarHostsJni` unified [`HostManager`], `HostClientPool`,
//! parallel direct/internet polling, address pinning, certificate management, and STUN helpers.

use std::collections::VecDeque;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JObjectArray, JString};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jint, jlong, jstring};
use nightjar_core::hosts::HostEntry;
use nightjar_core::hosts::manager::{HostManager, HostSnapshot, LinkAddOutcome};
use nightjar_core::http::ClientIdentity;
use nightjar_policy::hosts::{EndpointSlot, HostReachState};
use serde::{Deserialize, Serialize};

use crate::http::{new_jstring, server_info_json};
use crate::slab::{Slab, lock};

use super::{JniHostDto, dto_to_entry, entry_to_dto, jstr};

pub(crate) struct ManagedHostBridge {
    pub(crate) manager: HostManager,
    events: Arc<(Mutex<VecDeque<HostSnapshot>>, Condvar)>,
    closed: Arc<AtomicBool>,
}

// Compare the target the player selected, both before network I/O and at save.
// A local key can survive a DHCP move or a change to the pinned route.
#[derive(Deserialize)]
struct PairingSelection {
    uuid: String,
    server_id: String,
    active: Option<EndpointSlot>,
    pinned: Option<EndpointSlot>,
    https_port: u16,
    server_cert_b64: Option<String>,
}

impl ManagedHostBridge {
    pub(super) fn pairing_target(&self, selection: &str) -> Option<HostSnapshot> {
        let target: PairingSelection = serde_json::from_str(selection).ok()?;
        let current = self.manager.get_snapshot(&target.uuid)?;
        if current.entry.server_id() != target.server_id
            || current.pinned_endpoint != target.pinned
            || current
                .entry
                .server_certificate_der()
                .map(|der| super::base64_encode(&der))
                != target.server_cert_b64
        {
            return None;
        }
        // The address and the HTTPS port are the selected ones, not the latest: the shared rule
        // decides whether a poll during the PIN may have changed them.
        let mut selected = current.clone();
        selected.active_endpoint = target.active;
        selected.server_info = None;
        selected.entry.shared.https_port = target.https_port;
        selected.same_pairing_target(&current).then_some(selected)
    }

    fn shutdown_nonblocking(&self) {
        {
            let _q = lock(&self.events.0);
            self.closed.store(true, Ordering::Release);
            self.events.1.notify_all();
        }
        self.manager.shutdown();
    }
}

pub(crate) static HOST_MANAGERS: Slab<ManagedHostBridge> = Slab::new();
static PENDING_DESTROYS: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

#[derive(Default, Deserialize)]
#[serde(default)]
struct JniHostInputDto {
    #[serde(flatten)]
    host: JniHostDto,
    alias: Option<String>,
    https_port: u16,
    pinned: Option<EndpointSlot>,
    internet_play: Option<String>,
    /// Typed without a port: the ports beside another host are asked too.
    #[serde(default)]
    no_port: bool,
}

fn input_to_entry(dto: JniHostInputDto) -> HostEntry {
    let mut entry = dto_to_entry(dto.host);
    if dto.alias.is_some() {
        entry.shared.alias = dto.alias;
    }
    if dto.https_port != 0 {
        entry.shared.https_port = dto.https_port;
    }
    if dto.pinned.is_some() {
        entry.pinned_endpoint = dto.pinned;
    }
    if dto.internet_play.is_some() {
        entry.shared.internet_play = dto.internet_play;
    }
    entry.sync_shared_from_slots();
    entry
}

#[derive(Serialize)]
struct JniSnapshotDto {
    #[serde(flatten)]
    entry: JniHostDto,
    state: &'static str,
    active: Option<EndpointSlot>,
    pinned: Option<EndpointSlot>,
    alias: Option<String>,
    paired: bool,
    another_certificate: bool,
    running_game_id: i32,
    running_game_uuid: Option<String>,
    https_port: u16,
    external_port: u16,
    unreachable: Option<String>,
    capabilities_json: Option<String>,
    internet_path: Option<String>,
    /// The PC gave this device its key for Play over the internet (never the key itself).
    internet_key: bool,
    private_network_hint: Option<nightjar_policy::away::PrivateNetworkHint>,
    /// `nightjar_policy::away::has_own_way`, of the chosen address alone where there is one.
    own_way: bool,
    needs_vpn_stun: bool,
    server_info: Option<serde_json::Value>,
}

fn snapshot_to_dto(s: &HostSnapshot) -> JniSnapshotDto {
    let reply =
        nightjar_core::hosts::poll::parse_internet_reply(s.entry.shared.internet_play.as_deref());
    JniSnapshotDto {
        entry: entry_to_dto(&s.entry),
        state: match s.state {
            HostReachState::Unknown => "UNKNOWN",
            HostReachState::Online => "ONLINE",
            HostReachState::Offline => "OFFLINE",
        },
        active: s.active_endpoint.clone(),
        pinned: s.pinned_endpoint.clone(),
        alias: s.alias.clone(),
        paired: s.paired,
        another_certificate: s.another_certificate,
        running_game_id: s.running_game_id,
        running_game_uuid: s.running_game_uuid.clone(),
        https_port: s.entry.shared.https_port,
        external_port: s.external_port,
        unreachable: s.unreachable.clone(),
        capabilities_json: s.capabilities_json.clone(),
        internet_path: s.internet_path.clone(),
        internet_key: reply
            .as_ref()
            .is_some_and(|reply| reply.enabled && reply.secret.is_some()),
        private_network_hint: reply.and_then(|reply| reply.private_network_hint()),
        own_way: match &s.pinned_endpoint {
            Some(chosen) => nightjar_policy::away::has_own_way(Some(&chosen.address), &[]),
            None => nightjar_policy::away::has_own_way(
                s.entry.manual_endpoint.as_ref().map(|e| e.address.as_str()),
                &s.entry.shared.other_addresses,
            ),
        },
        needs_vpn_stun: s.needs_vpn_stun,
        server_info: s.server_info.as_ref().map(server_info_json),
    }
}

fn jbytes(env: &JNIEnv, arr: &JByteArray) -> Option<Vec<u8>> {
    crate::bridge::byte_array_vec(env, arr)
}

/// The strings of an array; each local reference goes at once, as there can be hundreds.
fn jstrings(env: &mut JNIEnv, array: &JObjectArray) -> Vec<String> {
    let len = env.get_array_length(array).unwrap_or(0);
    (0..len)
        .filter_map(|i| {
            let item = env.get_object_array_element(array, i).ok()?;
            let item = env.auto_local(JString::from(item));
            jstr(env, &item)
        })
        .collect()
}

fn jb(v: bool) -> jboolean {
    if v { JNI_TRUE } else { JNI_FALSE }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerOpen(
    mut env: JNIEnv,
    _: JClass,
    config_dir: JString,
    unique_id: JString,
    cert_pem: JString,
    key_pem: JString,
    settings_keys: JObjectArray,
) -> jlong {
    let Some(dir) = jstr(&mut env, &config_dir) else {
        return 0;
    };
    let settings = jstrings(&mut env, &settings_keys);
    let id = match (
        jstr(&mut env, &unique_id),
        jstr(&mut env, &cert_pem),
        jstr(&mut env, &key_pem),
    ) {
        (Some(uid), Some(cert), Some(key)) if !uid.is_empty() => {
            ClientIdentity::from_pem(&uid, &cert, &key)
                .ok()
                .map(Arc::new)
        }
        _ => None,
    };
    // A list that can't be written stays as it is.
    let _ = HostManager::drop_stale_discoveries(std::path::Path::new(&dir), &settings);
    let Ok(manager) = HostManager::open(std::path::Path::new(&dir), id) else {
        return 0;
    };
    manager.set_settings_keys(settings);
    let events: Arc<(Mutex<VecDeque<HostSnapshot>>, Condvar)> =
        Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
    let closed = Arc::new(AtomicBool::new(false));
    let events_cb = Arc::clone(&events);
    let closed_cb = Arc::clone(&closed);
    manager.set_listener(Some(Arc::new(move |snap| {
        if closed_cb.load(Ordering::Acquire) {
            return;
        }
        let mut q = lock(&events_cb.0);
        if q.len() >= 256 {
            q.pop_front();
        }
        q.push_back(snap.clone());
        events_cb.1.notify_all();
    })));
    HOST_MANAGERS.insert(ManagedHostBridge {
        manager,
        events,
        closed,
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerDestroy(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    let Some(bridge) = HOST_MANAGERS.take(handle) else {
        return;
    };
    bridge.shutdown_nonblocking();
    if bridge.manager.has_active_workers() {
        let reaper = std::thread::Builder::new()
            .name("nj-hm-reaper".into())
            .spawn(move || {
                bridge.manager.wait_for_polling_stopped();
            })
            .ok();
        if let Some(reaper_handle) = reaper {
            let mut pending = lock(&PENDING_DESTROYS);
            pending.retain(|h| !h.is_finished());
            pending.push(reaper_handle);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerResetForTests(
    _: JNIEnv,
    _: JClass,
) {
    for bridge in HOST_MANAGERS.drain_all() {
        bridge.shutdown_nonblocking();
        bridge.manager.wait_for_polling_stopped();
    }
    let pending = {
        let mut guard = lock(&PENDING_DESTROYS);
        guard.drain(..).collect::<Vec<_>>()
    };
    for handle in pending {
        let _ = handle.join();
    }
    super::hosts_poller::drain_all_pollers();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerStartPolling(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    if let Some(bridge) = HOST_MANAGERS.get(handle) {
        bridge.manager.start_polling();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerStopPolling(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    if let Some(bridge) = HOST_MANAGERS.get(handle) {
        bridge.manager.stop_polling();
        let _q = lock(&bridge.events.0);
        bridge.events.1.notify_all();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerWaitForPollingStopped(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    if let Some(bridge) = HOST_MANAGERS.get(handle) {
        bridge.manager.wait_for_polling_stopped();
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerNowMs(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jlong {
    HOST_MANAGERS
        .get(handle)
        .map_or(0, |b| b.manager.now_ms() as jlong)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerNextEvent(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    timeout_ms: jlong,
) -> jstring {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return ptr::null_mut();
    };
    let (lock_q, cvar) = &*bridge.events;
    let mut q = lock(lock_q);
    if q.is_empty() && !bridge.closed.load(Ordering::Acquire) && timeout_ms > 0 {
        let (guard, _) = cvar
            .wait_timeout_while(q, Duration::from_millis(timeout_ms as u64), |queue| {
                queue.is_empty() && !bridge.closed.load(Ordering::Acquire)
            })
            .unwrap_or_else(|e| e.into_inner());
        q = guard;
    }
    let Some(snap) = q.pop_front() else {
        return ptr::null_mut();
    };
    let json = serde_json::to_string(&snapshot_to_dto(&snap)).unwrap_or_default();
    new_jstring(&env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerGetSnapshot(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
) -> jstring {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return ptr::null_mut();
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return ptr::null_mut();
    };
    let Some(snap) = bridge.manager.get_snapshot(&uuid) else {
        return ptr::null_mut();
    };
    let json = serde_json::to_string(&snapshot_to_dto(&snap)).unwrap_or_default();
    new_jstring(&env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerAddComputerBlocking(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    dto_json: JString,
) -> jstring {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return ptr::null_mut();
    };
    let Some(raw) = jstr(&mut env, &dto_json) else {
        return ptr::null_mut();
    };
    let Ok(dto) = serde_json::from_str::<JniHostInputDto>(&raw) else {
        return ptr::null_mut();
    };
    let Some(snap) = bridge.manager.add_computer_blocking(input_to_entry(dto)) else {
        return ptr::null_mut();
    };
    let json = serde_json::to_string(&snapshot_to_dto(&snap)).unwrap_or_default();
    new_jstring(&env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerAddComputerForLink(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    dto_json: JString,
    link_cert_sha256: JByteArray,
) -> jstring {
    const UNREACHABLE: &str = r#"{"outcome":1,"snapshot":null}"#;
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return new_jstring(&env, UNREACHABLE);
    };
    let Some(raw) = jstr(&mut env, &dto_json) else {
        return new_jstring(&env, UNREACHABLE);
    };
    let Ok(dto) = serde_json::from_str::<JniHostInputDto>(&raw) else {
        return new_jstring(&env, UNREACHABLE);
    };
    let Some(sha_vec) = jbytes(&env, &link_cert_sha256) else {
        return new_jstring(&env, UNREACHABLE);
    };
    let (outcome, snap) = if sha_vec.is_empty() {
        let no_port = dto.no_port;
        let entry = input_to_entry(dto);
        let added = if no_port {
            bridge.manager.add_typed_computer_beside(entry)
        } else {
            bridge.manager.add_typed_computer(entry)
        };
        match added {
            Ok(snap) => (LinkAddOutcome::Added, Some(snap)),
            Err(outcome) => (outcome, None),
        }
    } else {
        let Ok(sha) = <[u8; 32]>::try_from(sha_vec) else {
            return new_jstring(&env, UNREACHABLE);
        };
        bridge
            .manager
            .add_computer_for_link(input_to_entry(dto), sha)
    };
    let code = match outcome {
        LinkAddOutcome::Added => 0,
        LinkAddOutcome::Unreachable => 1,
        LinkAddOutcome::CertificateMismatch => 2,
    };
    let payload = serde_json::json!({
        "outcome": code,
        "snapshot": snap.as_ref().map(snapshot_to_dto),
    });
    new_jstring(&env, &payload.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerAddInvitedComputer(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    dto_json: JString,
    internet_play_reply: JString,
) -> jboolean {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return JNI_FALSE;
    };
    let (Some(raw), Some(reply)) = (
        jstr(&mut env, &dto_json),
        jstr(&mut env, &internet_play_reply),
    ) else {
        return JNI_FALSE;
    };
    let Ok(dto) = serde_json::from_str::<JniHostInputDto>(&raw) else {
        return JNI_FALSE;
    };
    jb(bridge
        .manager
        .add_invited_computer(input_to_entry(dto), &reply)
        .unwrap_or(false))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerInviteClaimsKnownPc(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
    link_fp_sha256: JByteArray,
) -> jboolean {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return JNI_FALSE;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return JNI_FALSE;
    };
    let Some(sha_vec) = jbytes(&env, &link_fp_sha256) else {
        return JNI_FALSE;
    };
    let Ok(sha) = <[u8; 32]>::try_from(sha_vec) else {
        return JNI_FALSE;
    };
    jb(bridge.manager.invite_claims_known_pc(&uuid, sha))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerRemoveComputer(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return;
    };
    let _ = bridge.manager.remove_computer(&uuid);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerPinAddress(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
    address: JString,
    port: jint,
) -> jboolean {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return JNI_FALSE;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return JNI_FALSE;
    };
    let slot = jstr(&mut env, &address)
        .filter(|a| !a.is_empty() && port > 0)
        .and_then(|a| EndpointSlot::new(&a, port.min(u16::MAX as i32) as u16));
    jb(bridge.manager.pin_address(&uuid, slot).unwrap_or(false))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerForgetCertificate(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return;
    };
    let _ = bridge.manager.forget_certificate(&uuid);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerSavePairing(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    selection: JString,
    cert_der: JByteArray,
) -> jboolean {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return JNI_FALSE;
    };
    let Some(selected) = jstr(&mut env, &selection).and_then(|s| bridge.pairing_target(&s)) else {
        return JNI_FALSE;
    };
    let Some(der) = jbytes(&env, &cert_der).filter(|bytes| !bytes.is_empty()) else {
        return JNI_FALSE;
    };
    jb(bridge.manager.save_pairing(&selected, &der).is_ok())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerRenameComputer(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
    alias: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return;
    };
    let alias = jstr(&mut env, &alias);
    let _ = bridge.manager.rename_computer(&uuid, alias.as_deref());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerResetNetworkState(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    available: jboolean,
    at_ms: jlong,
) {
    if let Some(bridge) = HOST_MANAGERS.get(handle) {
        bridge
            .manager
            .reset_network_state(available != 0, at_ms.max(0) as u64);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerPollNow(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    if let Some(uuid) = jstr(&mut env, &uuid) {
        // A manual check uses the saved PC's normal poll and event stream, bypassing its cooldown.
        bridge.manager.poll_host(&uuid, true);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerInvalidateState(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    if let Some(uuid) = jstr(&mut env, &uuid) {
        bridge.manager.invalidate_state(&uuid);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerSetVpnActive(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    active: jboolean,
) {
    if let Some(bridge) = HOST_MANAGERS.get(handle) {
        bridge.manager.set_vpn_active(active != 0);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerSetRemoteEndpoint(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
    address: JString,
    port: jint,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return;
    };
    let slot = jstr(&mut env, &address)
        .filter(|a| !a.is_empty() && port > 0)
        .and_then(|a| EndpointSlot::new(&a, port.min(u16::MAX as i32) as u16));
    let _ = bridge.manager.set_remote_endpoint(&uuid, slot);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerImportInternetPlay(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    uuid: JString,
    reply_json: JString,
) {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return;
    };
    let Some(uuid) = jstr(&mut env, &uuid) else {
        return;
    };
    let reply = jstr(&mut env, &reply_json).filter(|s| !s.is_empty());
    let _ = bridge.manager.import_internet_play(&uuid, reply.as_deref());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarHostsJni_hostManagerPollDetails(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    dto_json: JString,
    state: JString,
    active_address: JString,
    active_port: jint,
) -> jstring {
    let Some(bridge) = HOST_MANAGERS.get(handle) else {
        return ptr::null_mut();
    };
    let Some(raw) = jstr(&mut env, &dto_json) else {
        return ptr::null_mut();
    };
    let Ok(dto) = serde_json::from_str::<JniHostInputDto>(&raw) else {
        return ptr::null_mut();
    };
    let reach = match jstr(&mut env, &state).as_deref() {
        Some("ONLINE") => HostReachState::Online,
        Some("OFFLINE") => HostReachState::Offline,
        _ => HostReachState::Unknown,
    };
    let active = jstr(&mut env, &active_address)
        .filter(|a| !a.is_empty() && active_port > 0)
        .and_then(|a| EndpointSlot::new(&a, active_port.min(u16::MAX as i32) as u16));
    let out = bridge
        .manager
        .poll_details(input_to_entry(dto), reach, active);
    let json = serde_json::json!({
        "ok": out.ok,
        "should_clear_cert": out.should_clear_cert,
        "snapshot": snapshot_to_dto(&out.snapshot),
    })
    .to_string();
    new_jstring(&env, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_is_saved_after_a_poll_moved_the_pc_to_another_of_its_addresses() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-android-pairing-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bridge = ManagedHostBridge {
            manager: HostManager::open(&dir, None).unwrap(),
            events: Arc::default(),
            closed: Arc::default(),
        };
        // Added by name, now reached at the address the PC reports.
        let mut entry = HostEntry {
            local_endpoint: EndpointSlot::new("192.0.2.1", 47989),
            manual_endpoint: EndpointSlot::new("tower.lan", 47989),
            ..Default::default()
        };
        entry.shared.unique_id = "pc".into();
        entry.shared.https_port = 47984;
        let current = bridge.manager.upsert_tuple(entry);
        let selection = |address: &str, https_port: u16| {
            serde_json::json!({
                "uuid": "pc",
                "server_id": "pc",
                "active": EndpointSlot::new(address, 47989),
                "pinned": null,
                "https_port": https_port,
                "server_cert_b64": null,
            })
        };
        let accepted =
            |selection: &serde_json::Value| bridge.pairing_target(&selection.to_string()).is_some();
        assert_eq!(current.request_endpoint().address, "192.0.2.1");
        assert!(accepted(&selection("192.0.2.1", 47984)));
        // The HTTPS port was not known yet when the PIN was shown.
        assert!(accepted(&selection("192.0.2.1", 0)));

        assert!(!accepted(&selection("192.0.2.9", 47984)));
        assert!(!accepted(&selection("tower.lan", 48984)));
        for (field, value) in [
            ("server_id", serde_json::json!("other")),
            ("server_cert_b64", serde_json::json!("AAAA")),
            (
                "pinned",
                serde_json::json!(EndpointSlot::new("192.0.2.1", 47989)),
            ),
        ] {
            let mut other = selection("tower.lan", 47984);
            other[field] = value;
            assert!(!accepted(&other), "{field}");
        }

        let named = selection("tower.lan", 47984).to_string();
        let selected = bridge.pairing_target(&named).unwrap();
        assert_eq!(selected.request_endpoint().address, "tower.lan");
        bridge
            .manager
            .save_pairing(&selected, b"the PC's certificate")
            .unwrap();
        let saved = bridge.manager.get_snapshot("pc").unwrap();
        assert!(saved.paired);
        assert_eq!(saved.entry.shared.https_port, 47984);
        // The selection had no certificate, so it can't replace the one saved now.
        assert!(bridge.pairing_target(&named).is_none());
        bridge.shutdown_nonblocking();
        drop(bridge);
        let _ = std::fs::remove_dir_all(dir);
    }
}
