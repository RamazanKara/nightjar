//! The JNI side of `com.limelight.nvstream.jni.NativeApiBridge`: the Rubylight native API v1
//! (`HostClient::{native_capabilities, library, session, session_action, couch_menu, radeon,
//! write_radeon, restore_radeon, wake, audio, write_audio}`) for the console screens and the
//! stream menu, and Sleep PC (`power_capabilities`, `sleep`), Restart and Shut down PC
//! (`pc_power`, `power_pc`), the host's update (`host_update`, `install_host_update`), the file
//! transfer permissions (`files.capabilities`), Nucleus Co-op (`coop`, `coop.join`), and Stream
//! Doctor 2.0 (`stream_doctor`, `stream_doctor.apply`).
//! Calls block on HTTPS, so Java runs them on worker threads, never on the UI thread.
//!
//! One entry point, `request`, takes the operation, the host endpoint and an optional JSON
//! argument, and always answers with one JSON object: `{"ok": <the API's JSON>}` or
//! `{"error": {...}}`. Java decodes both, so no exception crosses the JNI boundary and the
//! error keeps its API code, HTTP status and setting.

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{JNI_FALSE, jboolean, jint, jstring};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use nightjar_core::hosts::client_pool::{HostClientPool, PooledHostClient};
use nightjar_core::http::native_api::audio::{Audio, AudioWrite};
use nightjar_core::http::native_api::library::{UpdateReply, UpdateRequest};
use nightjar_core::http::native_api::radeon::{Radeon, SettingsWrite};
use nightjar_core::http::native_api::session::{
    ActionId, CouchMenu, CouchMenuRequest, GameTarget, Session,
};
use nightjar_core::http::native_api::usb::UsbSetup;
use nightjar_core::http::native_api::wake::Wake;
use nightjar_core::http::native_api::workstation;
use nightjar_core::http::native_api::workstation_workspaces as workspaces;
use nightjar_core::http::{
    AddedGame, ClientIdentity, Coop, CoopJoined, Error, GuestAction, HostClient, HostUpdate,
    InviteCreate, InviteCreated, NativeCapabilities, NativeLibrary, PairingApprove,
    PairingApproved, PairingRequests, PcPower, PcPowerOffer, PowerError, PowerReply, Refusal,
    SessionGuests, StreamMove, pem_decode_certificate, update_arrived,
};

/// What the client of one host needs; Java builds it from the paired host's stored data.
pub struct Endpoint {
    pub address: String,
    pub http_port: u16,
    /// 0 when unknown: the client asks the host's serverinfo.
    pub https_port: u16,
    pub server_certificate_pem: String,
    pub unique_id: String,
    pub client_certificate_der: Vec<u8>,
    pub client_private_key_pkcs8: Vec<u8>,
}

/// The calls of `HostClient` this module makes, so the dispatch is testable without a host.
pub trait Host {
    fn capabilities_with_files(&self) -> Result<NativeCapabilities, Error>;
    fn workstation_workspaces(
        &self,
        request: &workspaces::Request,
    ) -> Result<workspaces::Response, Error>;
    fn workstation_status(&self) -> Result<workstation::Status, Error>;
    fn workstation_session(
        &self,
        request: &workstation::SessionRequest,
    ) -> Result<workstation::SessionReply, Error>;
    fn workstation_viewers(
        &self,
        request: &workstation::ViewersRequest,
    ) -> Result<workstation::Viewers, Error>;
    fn workstation_displays(
        &self,
        request: &workstation::DisplaysRequest,
    ) -> Result<workstation::Displays, Error>;
    fn workstation_apps(
        &self,
        request: &workstation::AppsRequest,
    ) -> Result<workstation::Apps, Error>;
    fn workstation_manage(
        &self,
        request: &workstation::ManageRequest,
    ) -> Result<workstation::Manage, Error>;
    fn workstation_browser(
        &self,
        request: &workstation::BrowserRequest,
    ) -> Result<workstation::Browser, Error>;
    fn workstation_files(
        &self,
        _request: &workstation::FilesRequest,
    ) -> Result<workstation::FilesReply, Error> {
        Err(Error::workspace_access_lost())
    }
    fn library(&self) -> Result<NativeLibrary, Error>;
    fn library_with_unadded(&self, include_unadded: bool) -> Result<NativeLibrary, Error>;
    fn add_to_library(&self, game_id: &str) -> Result<Option<AddedGame>, Error>;
    fn update_game(&self, install_id: &str) -> Result<UpdateReply, Error>;
    fn session(&self) -> Result<Session, Error>;
    fn session_action(
        &self,
        action: ActionId,
        target: Option<&GameTarget>,
    ) -> Result<Session, Error>;
    fn stream_move(&self) -> Result<StreamMove, Error>;
    fn continue_here(&self) -> Result<Session, Error>;
    fn couch_menu(&self, open: bool) -> Result<CouchMenu, Error>;
    fn radeon(&self) -> Result<Radeon, Error>;
    fn write_radeon(&self, write: &SettingsWrite) -> Result<Radeon, Error>;
    fn restore_radeon(&self) -> Result<Radeon, Error>;
    fn power_capabilities(&self) -> Result<PowerReply, PowerError>;
    fn sleep(&self, token: &str) -> Result<PowerReply, PowerError>;
    fn pc_power(&self) -> Result<PcPowerOffer, Error>;
    fn power_pc(&self, action: PcPower, token: &str) -> Result<(), Error>;
    fn usb_setup(&self) -> Result<UsbSetup, Error>;
    fn set_up_usb(&self) -> Result<UsbSetup, Error>;
    fn host_update(&self) -> Result<HostUpdate, Error>;
    fn install_host_update(&self) -> Result<HostUpdate, Error>;
    fn pairing_requests(&self) -> Result<PairingRequests, Error>;
    fn approve_pairing(&self, id: &str, pin: &str) -> Result<PairingApproved, Error>;
    fn deny_pairing(&self, id: &str) -> Result<PairingRequests, Error>;
    fn session_guests(&self) -> Result<SessionGuests, Error>;
    fn guest_action(&self, action: &GuestAction) -> Result<SessionGuests, Error>;
    fn create_invite(&self, create: &InviteCreate) -> Result<InviteCreated, Error>;
    fn wake(&self) -> Result<Wake, Error>;
    fn coop(&self) -> Result<Coop, Error>;
    fn join_coop(&self, session: u32) -> Result<CoopJoined, Error>;
    fn audio(&self) -> Result<Audio, Error>;
    fn write_audio(&self, write: &AudioWrite) -> Result<Audio, Error>;
}

impl Host for HostClient {
    fn workstation_workspaces(
        &self,
        request: &workspaces::Request,
    ) -> Result<workspaces::Response, Error> {
        HostClient::workstation_workspaces(self, request)
    }
    fn workstation_status(&self) -> Result<workstation::Status, Error> {
        HostClient::workstation_status(self)
    }
    fn workstation_session(
        &self,
        request: &workstation::SessionRequest,
    ) -> Result<workstation::SessionReply, Error> {
        HostClient::workstation_session(self, request)
    }
    fn workstation_viewers(
        &self,
        request: &workstation::ViewersRequest,
    ) -> Result<workstation::Viewers, Error> {
        HostClient::workstation_viewers(self, request)
    }
    fn workstation_displays(
        &self,
        request: &workstation::DisplaysRequest,
    ) -> Result<workstation::Displays, Error> {
        HostClient::workstation_displays(self, request)
    }
    fn workstation_apps(
        &self,
        request: &workstation::AppsRequest,
    ) -> Result<workstation::Apps, Error> {
        HostClient::workstation_apps(self, request)
    }
    fn workstation_manage(
        &self,
        request: &workstation::ManageRequest,
    ) -> Result<workstation::Manage, Error> {
        HostClient::workstation_manage(self, request)
    }
    fn workstation_browser(
        &self,
        request: &workstation::BrowserRequest,
    ) -> Result<workstation::Browser, Error> {
        HostClient::workstation_browser(self, request)
    }
    fn workstation_files(
        &self,
        request: &workstation::FilesRequest,
    ) -> Result<workstation::FilesReply, Error> {
        HostClient::workstation_files(self, request)
    }
    fn capabilities_with_files(&self) -> Result<NativeCapabilities, Error> {
        self.native_capabilities_with_files()
    }
    fn library(&self) -> Result<NativeLibrary, Error> {
        HostClient::library(self)
    }
    fn library_with_unadded(&self, include_unadded: bool) -> Result<NativeLibrary, Error> {
        HostClient::library_with_unadded(self, include_unadded)
    }
    fn add_to_library(&self, game_id: &str) -> Result<Option<AddedGame>, Error> {
        HostClient::add_to_library(self, game_id)
    }
    fn update_game(&self, install_id: &str) -> Result<UpdateReply, Error> {
        HostClient::update_game(self, install_id)
    }
    fn session(&self) -> Result<Session, Error> {
        HostClient::session(self)
    }
    fn session_action(
        &self,
        action: ActionId,
        target: Option<&GameTarget>,
    ) -> Result<Session, Error> {
        HostClient::session_action_for(self, action, target)
    }
    fn stream_move(&self) -> Result<StreamMove, Error> {
        HostClient::stream_move(self)
    }
    fn continue_here(&self) -> Result<Session, Error> {
        HostClient::continue_here(self)
    }
    fn couch_menu(&self, open: bool) -> Result<CouchMenu, Error> {
        HostClient::couch_menu(self, open)
    }
    fn radeon(&self) -> Result<Radeon, Error> {
        HostClient::radeon(self)
    }
    fn write_radeon(&self, write: &SettingsWrite) -> Result<Radeon, Error> {
        HostClient::write_radeon(self, write)
    }
    fn restore_radeon(&self) -> Result<Radeon, Error> {
        HostClient::restore_radeon(self)
    }
    fn power_capabilities(&self) -> Result<PowerReply, PowerError> {
        HostClient::power_capabilities(self)
    }
    fn sleep(&self, token: &str) -> Result<PowerReply, PowerError> {
        HostClient::sleep(self, token)
    }
    fn pc_power(&self) -> Result<PcPowerOffer, Error> {
        HostClient::pc_power(self)
    }
    fn power_pc(&self, action: PcPower, token: &str) -> Result<(), Error> {
        HostClient::power_pc(self, action, token)
    }
    fn usb_setup(&self) -> Result<UsbSetup, Error> {
        HostClient::usb_setup(self)
    }
    fn set_up_usb(&self) -> Result<UsbSetup, Error> {
        HostClient::set_up_usb(self)
    }
    fn host_update(&self) -> Result<HostUpdate, Error> {
        HostClient::host_update(self)
    }
    fn install_host_update(&self) -> Result<HostUpdate, Error> {
        HostClient::install_host_update(self)
    }
    fn pairing_requests(&self) -> Result<PairingRequests, Error> {
        HostClient::pairing_requests(self)
    }
    fn approve_pairing(&self, id: &str, pin: &str) -> Result<PairingApproved, Error> {
        HostClient::approve_pairing(self, id, pin)
    }
    fn deny_pairing(&self, id: &str) -> Result<PairingRequests, Error> {
        HostClient::deny_pairing(self, id)
    }
    fn session_guests(&self) -> Result<SessionGuests, Error> {
        HostClient::session_guests(self)
    }
    fn guest_action(&self, action: &GuestAction) -> Result<SessionGuests, Error> {
        HostClient::guest_action(self, action)
    }
    fn create_invite(&self, create: &InviteCreate) -> Result<InviteCreated, Error> {
        HostClient::create_invite(self, create)
    }
    fn wake(&self) -> Result<Wake, Error> {
        HostClient::wake(self)
    }
    fn coop(&self) -> Result<Coop, Error> {
        HostClient::coop(self)
    }
    fn join_coop(&self, session: u32) -> Result<CoopJoined, Error> {
        HostClient::join_coop(self, session)
    }
    fn audio(&self) -> Result<Audio, Error> {
        HostClient::audio(self)
    }
    fn write_audio(&self, write: &AudioWrite) -> Result<Audio, Error> {
        HostClient::write_audio(self, write)
    }
}

/// Set in the process of a device's second screen (Dual screen mode): every client this module
/// builds marks its requests as that stream's.
pub(crate) static SECOND_SCREEN: AtomicBool = AtomicBool::new(false);

const MAX_CACHED_IDENTITIES: usize = 8;
const MAX_CACHED_SERVER_CERTS: usize = 16;

struct CachedIdentity {
    unique_id: String,
    cert_der: Vec<u8>,
    key_pkcs8: Vec<u8>,
    identity: Arc<ClientIdentity>,
    pool: Arc<HostClientPool>,
}

impl CachedIdentity {
    fn matches(&self, unique_id: &str, cert_der: &[u8], key_pkcs8: &[u8]) -> bool {
        self.unique_id == unique_id && self.cert_der == cert_der && self.key_pkcs8 == key_pkcs8
    }
}

type CachedServerCert = (String, Arc<[u8]>);

static IDENTITY_CACHE: LazyLock<Mutex<Vec<CachedIdentity>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));
static SERVER_CERT_CACHE: LazyLock<Mutex<Vec<CachedServerCert>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

fn cached_identity_and_pool(
    endpoint: &Endpoint,
) -> Result<(Arc<ClientIdentity>, Arc<HostClientPool>), Error> {
    identity_and_pool(
        &endpoint.unique_id,
        &endpoint.client_certificate_der,
        &endpoint.client_private_key_pkcs8,
    )
}

/// The one identity and pool of clients the whole app has for this certificate and key.
pub(crate) fn identity_and_pool(
    unique_id: &str,
    cert_der: &[u8],
    key_pkcs8: &[u8],
) -> Result<(Arc<ClientIdentity>, Arc<HostClientPool>), Error> {
    {
        let mut cache = IDENTITY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = cache
            .iter()
            .position(|entry| entry.matches(unique_id, cert_der, key_pkcs8))
        {
            let last = cache.len() - 1;
            if pos != last {
                let entry = cache.remove(pos);
                cache.push(entry);
            }
            let hit = cache.last().expect("non-empty cache");
            return Ok((Arc::clone(&hit.identity), Arc::clone(&hit.pool)));
        }
    }

    let identity = Arc::new(ClientIdentity::from_der(
        unique_id.to_owned(),
        cert_der.to_vec(),
        key_pkcs8.to_vec(),
    )?);
    let pool = Arc::new(HostClientPool::new(Arc::clone(&identity)));

    let mut cache = IDENTITY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cache
        .iter()
        .find(|entry| entry.matches(unique_id, cert_der, key_pkcs8))
    {
        return Ok((Arc::clone(&entry.identity), Arc::clone(&entry.pool)));
    }
    if cache.len() >= MAX_CACHED_IDENTITIES {
        cache.remove(0);
    }
    cache.push(CachedIdentity {
        unique_id: unique_id.to_owned(),
        cert_der: cert_der.to_vec(),
        key_pkcs8: key_pkcs8.to_vec(),
        identity: Arc::clone(&identity),
        pool: Arc::clone(&pool),
    });
    Ok((identity, pool))
}

fn cached_server_cert_der(pem: &str) -> Result<Arc<[u8]>, Error> {
    {
        let mut cache = SERVER_CERT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = cache.iter().position(|(cached_pem, _)| cached_pem == pem) {
            let last = cache.len() - 1;
            if pos != last {
                let entry = cache.remove(pos);
                cache.push(entry);
            }
            return Ok(Arc::clone(&cache.last().expect("non-empty cache").1));
        }
    }

    let der: Arc<[u8]> = Arc::from(pem_decode_certificate(pem)?);

    let mut cache = SERVER_CERT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, existing)) = cache.iter().find(|(cached_pem, _)| cached_pem == pem) {
        return Ok(Arc::clone(existing));
    }
    if cache.len() >= MAX_CACHED_SERVER_CERTS {
        cache.remove(0);
    }
    cache.push((pem.to_owned(), Arc::clone(&der)));
    Ok(der)
}

pub fn pooled_client(endpoint: &Endpoint) -> Result<PooledHostClient, Error> {
    let (_, pool) = cached_identity_and_pool(endpoint)?;
    let server_cert_der = cached_server_cert_der(&endpoint.server_certificate_pem)?;
    pool.borrow_with_options(
        &endpoint.address,
        endpoint.http_port,
        endpoint.https_port,
        Some(&server_cert_der),
        SECOND_SCREEN.load(Ordering::Relaxed),
    )
}

pub fn client(endpoint: &Endpoint) -> Result<HostClient, Error> {
    let (identity, _) = cached_identity_and_pool(endpoint)?;
    let client = HostClient::new(&endpoint.address, endpoint.http_port, identity)?
        .with_https_port(endpoint.https_port);
    let server_cert_der = cached_server_cert_der(&endpoint.server_certificate_pem)?;
    client.pin_server_certificate_der(Some(server_cert_der.to_vec()));
    Ok(if SECOND_SCREEN.load(Ordering::Relaxed) {
        client.with_second_screen()
    } else {
        client
    })
}

pub(crate) fn ok<T: Serialize>(result: Result<T, Error>) -> String {
    match result.and_then(|value| {
        serde_json::to_value(value).map_err(|e| Error::Malformed(format!("native API reply: {e}")))
    }) {
        Ok(value) => json!({ "ok": value }).to_string(),
        Err(error) => error_envelope(&error),
    }
}

/// `{"error": {"kind", "message", ...}}`; `code`, `setting` and `retry_after_ms` come from the
/// host's error body, `http_status` from any answer of the host.
pub fn error_envelope(error: &Error) -> String {
    let kind = match error {
        Error::Io(_) => "network",
        Error::Tls(_) => "tls",
        Error::CertificateMismatch => "certificate_mismatch",
        Error::Status { .. } | Error::OtherAccount { .. } => "status",
        Error::NotFound(_) => "not_found",
        Error::Api { .. } => "api",
        Error::Malformed(_) => "malformed",
        Error::NotPaired => "not_paired",
        Error::InvalidIdentity(_) => "identity",
        Error::InvalidArgument(_) => "invalid_argument",
        Error::Cancelled => "cancelled",
    };
    let mut body = json!({ "kind": kind, "message": error.to_string() });
    if let Some(status) = error.http_status() {
        body["http_status"] = json!(status);
    }
    if let Some(api) = error.api_error() {
        body["code"] = serde_json::to_value(api.code).unwrap_or(Value::Null);
        body["setting"] = json!(api.setting);
        body["retry_after_ms"] = json!(api.retry_after_ms);
        crate::http::put_explanation(&mut body, api);
    }
    json!({ "error": body }).to_string()
}

/// The capabilities with the permissions the pinned `Permissions` drops put back, so Java's
/// `HostCapabilities.withNativeCapabilities` reads them as the host sent them.
fn capabilities_with_files(result: Result<NativeCapabilities, Error>) -> String {
    ok(result.and_then(|native| {
        let mut value = serde_json::to_value(&native.capabilities)
            .map_err(|e| Error::Malformed(format!("native API reply: {e}")))?;
        let files = native.files;
        let Some(permissions) = value.get_mut("permissions").and_then(Value::as_object_mut) else {
            return Err(Error::Malformed("capabilities without permissions".into()));
        };
        permissions.insert("file_upload".into(), json!(files.file_upload));
        permissions.insert("file_download".into(), json!(files.file_download));
        permissions.insert("usb".into(), json!(files.usb));
        permissions.insert("shared_folders".into(), json!(files.shared_folders));
        permissions.insert("restart_shutdown".into(), json!(files.restart_shutdown));
        permissions.insert("pairing_approve".into(), json!(files.pairing_approve));
        Ok(value)
    }))
}

/// Serializes an [`AddedGame`] as the flat native library game JSON object Java expects.
pub(crate) fn added_game_json(added: &AddedGame) -> Value {
    let mut val = serde_json::to_value(&added.game).unwrap_or(Value::Null);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("added".into(), json!(added.extra.added));
        if let Some(launchable) = added.extra.launchable {
            obj.insert("launchable".into(), json!(launchable));
        }
        if let Some(art) = obj.get_mut("artwork").and_then(Value::as_object_mut) {
            if let Some(hero) = &added.extra.hero {
                art.insert("hero".into(), json!(hero));
            }
            if let Some(logo) = &added.extra.logo {
                art.insert("logo".into(), json!(logo));
            }
            if let Some(landscape) = &added.extra.landscape {
                art.insert("landscape".into(), json!(landscape));
            }
        }
    }
    val
}

/// The update with what the shared rules make of it, so Java decides as desktop does: `offered`
/// (the version to install, or null), `installing_now` (no Install now to offer), `in_progress`,
/// `failed` with `failure` (the updater's words, or null), and while following an install to
/// `target`, `arrived` (the PC answers on `target`) and `gave_up`.
fn update_json(result: Result<HostUpdate, Error>, target: &str) -> String {
    ok(result.and_then(|update| {
        let mut value = serde_json::to_value(&update)
            .map_err(|e| Error::Malformed(format!("native API reply: {e}")))?;
        value["offered"] = json!(update.offered());
        value["installing_now"] = json!(update.installing_now());
        value["in_progress"] = json!(update.in_progress());
        value["failed"] = json!(update.failure().is_some());
        value["failure"] = json!(update.failure().flatten());
        if !target.is_empty() {
            value["arrived"] = json!(update_arrived(&update.current_version, target));
            value["gave_up"] = json!(update.gave_up(target));
        }
        Ok(value)
    }))
}

fn argument_error(message: String) -> String {
    error_envelope(&Error::InvalidArgument(message))
}

fn execute_workstation_post<Q, R>(
    host: &dyn Host,
    argument: &str,
    call: impl FnOnce(&Q) -> Result<R, Error>,
) -> String
where
    Q: serde::de::DeserializeOwned,
    R: Serialize,
{
    // Validate strictly before touching the network. Never echo parse errors,
    // which could contain the caller's opaque attachment token.
    let Some(request) = (argument.len() <= workstation::MAX_REQUEST_BYTES)
        .then(|| serde_json::from_str::<Q>(argument).ok())
        .flatten()
    else {
        return argument_error("Invalid workstation request.".into());
    };
    match host.capabilities_with_files() {
        Ok(caps) if caps.offers_workstation_control() => ok(call(&request)),
        Ok(_) => error_envelope(&Error::workspace_access_lost()),
        Err(error) => ok::<Value>(Err(error)),
    }
}

fn power_json(reply: &PowerReply) -> Value {
    json!({
        "status": reply.status,
        "message": reply.message,
        "version": reply.version,
        "sleep_supported": reply.sleep_supported,
        "sleep_allowed": reply.sleep_allowed,
        "sleep_available": reply.sleep_available,
        "active_session_policy": reply.active_session_policy,
        "token": reply.token,
        "token_lifetime_seconds": reply.token_lifetime_seconds,
        "accepted": reply.accepted,
    })
}

/// `{"ok": <reply>}`; a documented refusal is `{"error": {"kind": "power_refused", "message",
/// "http_status", "refusal", "power": <reply>}}`, anything else the usual error.
fn power(result: Result<PowerReply, PowerError>) -> String {
    match result {
        Ok(reply) => json!({ "ok": power_json(&reply) }).to_string(),
        Err(PowerError::Refused { refusal, reply }) => {
            let refusal = match refusal {
                Refusal::BadRequest => "bad_request",
                Refusal::Unauthorized => "unauthorized",
                Refusal::Forbidden => "forbidden",
                Refusal::MethodNotAllowed => "method_not_allowed",
                Refusal::Conflict => "conflict",
                Refusal::NotImplemented => "not_implemented",
                Refusal::Unavailable => "unavailable",
            };
            json!({ "error": {
                "kind": "power_refused",
                "message": reply.message,
                "http_status": reply.status,
                "refusal": refusal,
                "power": power_json(&reply),
            } })
            .to_string()
        }
        Err(PowerError::Host(error)) => error_envelope(&error),
    }
}

/// Runs one operation: `capabilities` and `files.capabilities` (both with the file, USB and
/// shared folder permissions: Java's `NativeCapabilities` reads `usb` from either), `library`,
/// `session`, `session_action` (argument `disconnect`, `end` or `close_game`), `couch_menu`
/// (argument: the `CouchMenuRequest` JSON), `radeon`, `radeon_write` (argument: the
/// `SettingsWrite` JSON), `radeon_restore`, `wake`, `power.capabilities` and `power.sleep`
/// (argument: the token from `power.capabilities`), `pc_power`, `pc_power.restart` and
/// `pc_power.shutdown` (argument: the token from `pc_power`; `{}` once the PC took it), `usb_setup`
/// and `usb_setup.start` (the `UsbSetup` JSON; only with `usb` in the capabilities), `update`
/// (argument: the version an install follows, or empty) and `update.install` (both as
/// [`update_json`]), `coop` and `coop.join` (argument: the session id), `audio` and
/// `audio_write` (argument: the `AudioWrite` JSON). Gate Sleep on `Feature::Sleep`, Restart and
/// Shut down on the capabilities' `power.restart` and `power.shutdown`, the update ones on
/// `update`, the co-op ones on `Feature::Coop` and the audio ones on the capabilities'
/// `audio.night_mode` and `audio.headphone_surround`. A refused restart, shutdown or update is
/// the usual API error, its `message` in the host's words.
pub fn execute(host: &dyn Host, op: &str, argument: &str) -> String {
    match op {
        // The pinned `Capabilities` drops `permissions.usb`, so the stream menu never offered USB.
        "capabilities" | "files.capabilities" => {
            capabilities_with_files(host.capabilities_with_files())
        }
        "library" => ok(host.library_with_unadded(argument.trim() == "include=unadded")),
        "library_add" => {
            let game_id = serde_json::from_str::<Value>(argument)
                .ok()
                .and_then(|v| v.get("game_id").and_then(Value::as_str).map(str::to_owned));
            let Some(game_id) = game_id.filter(|s| !s.trim().is_empty()) else {
                return argument_error("library_add: missing game_id".to_owned());
            };
            match host.add_to_library(&game_id) {
                Ok(Some(added)) => ok(Ok(added_game_json(&added))),
                Ok(None) => ok::<Value>(Ok(Value::Null)),
                Err(e) => ok::<Value>(Err(e)),
            }
        }
        "library_update" => match serde_json::from_str::<UpdateRequest>(argument) {
            Ok(request) => ok(host.update_game(&request.install_id)),
            Err(e) => argument_error(format!("game update: {e}")),
        },
        "workstation.workspaces" => {
            // Validate before touching the network. A parse error may include private values.
            let Some(request) = (argument.len() <= workspaces::MAX_REQUEST_BYTES)
                .then(|| serde_json::from_str::<workspaces::Request>(argument).ok())
                .flatten()
            else {
                return argument_error("Invalid workspace request.".into());
            };
            match host.capabilities_with_files() {
                Ok(caps) if caps.offers_workstation_workspaces() => {
                    ok(host.workstation_workspaces(&request))
                }
                Ok(_) => error_envelope(&Error::workspace_access_lost()),
                Err(error) => ok::<Value>(Err(error)),
            }
        }
        "workstation.status" => {
            if !argument.trim().is_empty() {
                return argument_error("Invalid workstation status request.".into());
            }
            match host.capabilities_with_files() {
                Ok(caps) if caps.offers_workstation_control() => ok(host.workstation_status()),
                Ok(_) => error_envelope(&Error::workspace_access_lost()),
                Err(error) => ok::<Value>(Err(error)),
            }
        }
        "workstation.session" => {
            execute_workstation_post(host, argument, |r| host.workstation_session(r))
        }
        "workstation.viewers" => {
            execute_workstation_post(host, argument, |r| host.workstation_viewers(r))
        }
        "workstation.displays" => {
            execute_workstation_post(host, argument, |r| host.workstation_displays(r))
        }
        "workstation.apps" => {
            execute_workstation_post(host, argument, |r| host.workstation_apps(r))
        }
        "workstation.manage" => {
            execute_workstation_post(host, argument, |r| host.workstation_manage(r))
        }
        "workstation.browser" => {
            execute_workstation_post(host, argument, |r| host.workstation_browser(r))
        }
        "workstation.files" => {
            execute_workstation_post(host, argument, |r| host.workstation_files(r))
        }
        "session" => ok(host.session()),
        "session_move" => ok(host.stream_move()),
        "session_continue_here" => ok(host.continue_here()),
        "session_action" => {
            let action = match argument {
                "disconnect" => ActionId::Disconnect,
                "end" => ActionId::End,
                "close_game" => ActionId::CloseGame,
                other => return argument_error(format!("unknown session action: {other:?}")),
            };
            ok(host.session_action(action, None))
        }
        "close_game_target" | "restore_pc_target" => match GameTarget::parse(argument) {
            Some(target) if op == "close_game_target" => {
                ok(host.session_action(ActionId::CloseGame, Some(&target)))
            }
            Some(target) if !target.separate => {
                ok(host.session_action(ActionId::End, Some(&target)))
            }
            _ => argument_error("Invalid game target".into()),
        },
        "couch_menu" => match serde_json::from_str::<CouchMenuRequest>(argument) {
            Ok(request) => ok(host.couch_menu(request.open)),
            Err(e) => argument_error(format!("couch menu: {e}")),
        },
        "radeon" => ok(host.radeon()),
        "radeon_write" => match serde_json::from_str::<SettingsWrite>(argument) {
            Ok(write) => ok(host.write_radeon(&write)),
            Err(e) => argument_error(format!("Radeon write: {e}")),
        },
        "radeon_restore" => ok(host.restore_radeon()),
        "power.capabilities" => power(host.power_capabilities()),
        "power.sleep" => power(host.sleep(argument)),
        "pc_power" => ok(host.pc_power()),
        "pc_power.restart" | "pc_power.shutdown" | "pc_power.hibernate" => {
            let action = match op {
                "pc_power.restart" => PcPower::Restart,
                "pc_power.shutdown" => PcPower::ShutDown,
                _ => PcPower::Hibernate,
            };
            ok(host.power_pc(action, argument).map(|()| json!({})))
        }
        "usb_setup" => ok(host.usb_setup()),
        "usb_setup.start" => ok(host.set_up_usb()),
        "update" => update_json(host.host_update(), argument),
        "update.install" => update_json(host.install_host_update(), ""),
        "pairing.requests" => ok(host.pairing_requests()),
        "pairing.approve" => match serde_json::from_str::<PairingApprove>(argument) {
            Ok(approve) if nightjar_policy::http::valid_any_pairing_approval(&approve.pin) => {
                ok(host.approve_pairing(&approve.id, &approve.pin))
            }
            Ok(_) => argument_error(
                "pairing approval: enter four digits for a PIN or six digits for an invite code"
                    .to_owned(),
            ),
            Err(e) => argument_error(format!("pairing approval: {e}")),
        },
        "pairing.deny" => ok(host.deny_pairing(argument)),
        "guests" => ok(host.session_guests()),
        "guests.action" => match GuestAction::from_json(argument) {
            Ok(action) => ok(host.guest_action(&action)),
            Err(e) => argument_error(e),
        },
        "guests.invite" if argument.trim().is_empty() => {
            ok(host.create_invite(&InviteCreate::default()))
        }
        "guests.invite" => match serde_json::from_str::<InviteCreate>(argument) {
            Ok(create) => ok(host.create_invite(&create)),
            Err(e) => argument_error(format!("invite: {e}")),
        },
        "wake" => ok(host.wake()),
        "coop" => ok(host.coop()),
        "coop.join" => match argument.trim().parse::<u32>() {
            Ok(session) => ok(host.join_coop(session)),
            Err(_) => argument_error(format!("co-op session id: {argument:?}")),
        },
        "audio" => ok(host.audio()),
        "audio_write" => match serde_json::from_str::<AudioWrite>(argument) {
            Ok(write) => ok(host.write_audio(&write)),
            Err(e) => argument_error(format!("audio write: {e}")),
        },
        other => argument_error(format!("unknown native API operation: {other:?}")),
    }
}

/// Builds or borrows a pooled client and runs the operation.
pub fn request(endpoint: &Endpoint, op: &str, argument: &str) -> String {
    match pooled_client(endpoint) {
        // This device's away wake keys (`crate::wake_relay`); the app keeps them out of logs.
        Ok(client) if op == crate::wake_relay::KEYS_OP => ok(client.wake_relay()),
        // Show PC screen on the launch curtain (`LaunchCurtainController`).
        Ok(client) if op == "session.curtain.dismiss" => ok(client.dismiss_launch_curtain()),
        Ok(client) => quick_suspend::execute(client.client(), op)
            .or_else(|| stream_doctor::execute(client.client(), op, argument))
            .or_else(|| party_audio::execute(client.client(), op, argument))
            .or_else(|| privacy_curtain::execute(client.client(), op, argument))
            .or_else(|| frame_generation::execute(client.client(), op, argument))
            .or_else(|| displays::execute(client.client(), op, argument))
            .or_else(|| dvr::execute(client.client(), op, argument))
            .or_else(|| workstation_agent::execute(client.client(), op, argument))
            .or_else(|| crate::hub_sync::execute(client.client(), op, argument))
            .unwrap_or_else(|| execute(client.client(), op, argument)),
        Err(error) => error_envelope(&error),
    }
}

pub(crate) fn string(env: &mut JNIEnv, value: &JString) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let res = env.get_string(value);
    crate::bridge::clear_err(env, res).map(Into::into)
}

pub(crate) fn bytes(env: &mut JNIEnv, value: &JByteArray) -> Option<Vec<u8>> {
    crate::bridge::byte_array_vec(env, value)
}

/// The endpoint from the arguments every bridge call carries; `None` when one is missing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn endpoint(
    env: &mut JNIEnv,
    address: &JString,
    http_port: jint,
    https_port: jint,
    server_certificate_pem: &JString,
    unique_id: &JString,
    client_certificate_der: &JByteArray,
    client_private_key_pkcs8: &JByteArray,
) -> Option<Endpoint> {
    Some(Endpoint {
        address: string(env, address)?,
        http_port: u16::try_from(http_port).ok()?,
        https_port: u16::try_from(https_port).unwrap_or(0),
        server_certificate_pem: string(env, server_certificate_pem)?,
        unique_id: string(env, unique_id)?,
        client_certificate_der: bytes(env, client_certificate_der)?,
        client_private_key_pkcs8: bytes(env, client_private_key_pkcs8)?,
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeApiSetSecondScreen(
    _: JNIEnv,
    _: JClass,
    second_screen: jboolean,
) {
    SECOND_SCREEN.store(second_screen != JNI_FALSE, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeApiRequest(
    mut env: JNIEnv,
    _: JClass,
    op: JString,
    address: JString,
    http_port: jint,
    https_port: jint,
    server_certificate_pem: JString,
    unique_id: JString,
    client_certificate_der: JByteArray,
    client_private_key_pkcs8: JByteArray,
    argument: JString,
) -> jstring {
    let reply = (|| {
        let op = string(&mut env, &op)?;
        let endpoint = endpoint(
            &mut env,
            &address,
            http_port,
            https_port,
            &server_certificate_pem,
            &unique_id,
            &client_certificate_der,
            &client_private_key_pkcs8,
        )?;
        let argument = string(&mut env, &argument).unwrap_or_default();
        Some(request(&endpoint, &op, &argument))
    })()
    .unwrap_or_else(|| {
        error_envelope(&Error::InvalidArgument(
            "missing or invalid native API request".into(),
        ))
    });
    match env.new_string(reply) {
        Ok(reply) => reply.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

mod displays;
mod dvr;
mod frame_generation;
mod party_audio;
mod privacy_curtain;
mod quick_suspend;
mod stream_doctor;
mod workstation_agent;
mod workstation_session;

#[cfg(test)]
mod tests;
