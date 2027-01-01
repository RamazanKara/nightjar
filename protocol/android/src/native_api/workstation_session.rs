//! Cancellable `POST /api/native/v1/workstation/session` calls for Android so a slow first
//! start or local PC approval wait (up to 120 s) can be aborted immediately without affecting
//! unrelated pooled requests. Mirrors `native_api/dvr.rs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jint, jlong, jstring};

use super::{Host, argument_error, error_envelope, execute_workstation_post};
use nightjar_core::http::native_api::workstation;
use nightjar_core::http::{Error, HostClient, HostClientCanceller};

struct SessionSlot {
    cancelled: Arc<AtomicBool>,
    canceller: Option<HostClientCanceller>,
    started: bool,
}

static NEXT_REQUEST_ID: AtomicI64 = AtomicI64::new(1);
static SESSIONS: LazyLock<Mutex<HashMap<i64, SessionSlot>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Allocates a per-call cancellation slot for one `workstation.session` request.
pub fn create() -> i64 {
    let id = NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    let mut map = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
    map.insert(
        id,
        SessionSlot {
            cancelled: Arc::new(AtomicBool::new(false)),
            canceller: None,
            started: false,
        },
    );
    id
}

/// Cancels a pending or in-flight `workstation.session` request immediately.
pub fn cancel(request_id: i64) -> bool {
    let canceller = {
        let mut map = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = map.get(&request_id) else {
            return false;
        };
        slot.cancelled.store(true, Ordering::SeqCst);
        let canceller = slot.canceller.clone();
        if !slot.started {
            map.remove(&request_id);
        }
        canceller
    };
    if let Some(canceller) = canceller {
        canceller.cancel();
    }
    true
}

struct CleanupGuard(i64);

impl Drop for CleanupGuard {
    fn drop(&mut self) {
        let mut map = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&self.0);
    }
}

/// Seam exposing an optional [`HostClientCanceller`] so unit tests can verify cancel races.
pub trait SessionHost: Host {
    fn canceller(&self) -> Option<HostClientCanceller> {
        None
    }
}

impl SessionHost for HostClient {
    fn canceller(&self) -> Option<HostClientCanceller> {
        Some(HostClient::canceller(self))
    }
}

/// Runs one cancellable `workstation.session` call using its registered slot.
pub fn run<H: SessionHost>(request_id: i64, host: Result<H, Error>, argument: &str) -> String {
    let _cleanup = CleanupGuard(request_id);
    if argument.len() > workstation::MAX_REQUEST_BYTES
        || serde_json::from_str::<workstation::SessionRequest>(argument).is_err()
    {
        return argument_error("Invalid workstation request.".into());
    }
    let Some(cancelled) = ({
        let mut map = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        map.get_mut(&request_id).map(|slot| {
            slot.started = true;
            Arc::clone(&slot.cancelled)
        })
    }) else {
        return error_envelope(&Error::Cancelled);
    };
    if cancelled.load(Ordering::SeqCst) {
        return error_envelope(&Error::Cancelled);
    }
    let host = match host {
        Ok(host) => host,
        Err(error) => return error_envelope(&error),
    };
    if let Some(canceller) = host.canceller() {
        let already_cancelled = {
            let mut map = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = map.get_mut(&request_id) {
                slot.canceller = Some(canceller.clone());
                slot.cancelled.load(Ordering::SeqCst)
            } else {
                true
            }
        };
        if already_cancelled {
            canceller.cancel();
            return error_envelope(&Error::Cancelled);
        }
    }
    let reply = execute_workstation_post(&host, argument, |r| {
        if cancelled.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        host.workstation_session(r)
    });
    if cancelled.load(Ordering::SeqCst) {
        return error_envelope(&Error::Cancelled);
    }
    reply
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_workstationSessionCreate(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    create()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_workstationSessionCancel(
    _: JNIEnv,
    _: JClass,
    request_id: jlong,
) -> jboolean {
    if cancel(request_id) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_workstationSessionRun(
    mut env: JNIEnv,
    _: JClass,
    request_id: jlong,
    address: JString,
    http_port: jint,
    https_port: jint,
    server_certificate_pem: JString,
    unique_id: JString,
    client_certificate_der: JByteArray,
    client_private_key_pkcs8: JByteArray,
    argument: JString,
) -> jstring {
    let endpoint = super::endpoint(
        &mut env,
        &address,
        http_port,
        https_port,
        &server_certificate_pem,
        &unique_id,
        &client_certificate_der,
        &client_private_key_pkcs8,
    );
    let argument = super::string(&mut env, &argument).unwrap_or_default();
    // Unpooled client so cancelling this wait never aborts unrelated pooled calls.
    let host = match endpoint {
        Some(endpoint) => super::client(&endpoint),
        None => Err(Error::InvalidArgument(
            "missing or invalid host endpoint".into(),
        )),
    };
    let reply = run(request_id, host, &argument);
    match env.new_string(reply) {
        Ok(text) => text.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::native_api::audio::{Audio, AudioWrite};
    use nightjar_core::http::native_api::usb::UsbSetup;
    use nightjar_core::http::native_api::wake::Wake;
    use nightjar_core::http::native_api::workstation_workspaces as workspaces;
    use nightjar_core::http::{
        AddedGame, Coop, CoopJoined, GuestAction, HostUpdate, InviteCreate, InviteCreated,
        NativeCapabilities, NativeLibrary, PairingApproved, PairingRequests, PcPower, PcPowerOffer,
        PowerError, PowerReply, SessionGuests, StreamMove,
    };

    struct WaitingHost {
        cancel_at: Option<i64>,
        entered: AtomicBool,
    }

    impl WaitingHost {
        fn new(cancel_at: Option<i64>) -> Self {
            Self {
                cancel_at,
                entered: AtomicBool::new(false),
            }
        }
    }

    impl Host for WaitingHost {
        fn capabilities_with_files(&self) -> Result<NativeCapabilities, Error> {
            let mut caps: serde_json::Value = serde_json::from_str(
                r#"{"api_version":1,"permissions":{"list_apps":true,"launch_apps":true,"host_control":true,"view_streams":true},"features":["workstation.control.v1"]}"#,
            )
            .unwrap();
            let _ = &mut caps;
            serde_json::from_value(caps).map_err(|e| Error::Malformed(e.to_string()))
        }
        fn workstation_workspaces(
            &self,
            _: &workspaces::Request,
        ) -> Result<workspaces::Response, Error> {
            unreachable!()
        }
        fn workstation_status(&self) -> Result<workstation::Status, Error> {
            unreachable!()
        }
        fn workstation_session(
            &self,
            _: &workstation::SessionRequest,
        ) -> Result<workstation::SessionReply, Error> {
            self.entered.store(true, Ordering::SeqCst);
            if let Some(id) = self.cancel_at {
                cancel(id);
            }
            Ok(serde_json::from_str(include_str!(
                "../../../native-api/tests/fixtures/workstation_session_ticket.json"
            ))
            .unwrap())
        }
        fn workstation_viewers(
            &self,
            _: &workstation::ViewersRequest,
        ) -> Result<workstation::Viewers, Error> {
            unreachable!()
        }
        fn workstation_displays(
            &self,
            _: &workstation::DisplaysRequest,
        ) -> Result<workstation::Displays, Error> {
            unreachable!()
        }
        fn workstation_apps(&self, _: &workstation::AppsRequest) -> Result<workstation::Apps, Error> {
            unreachable!()
        }
        fn workstation_manage(
            &self,
            _: &workstation::ManageRequest,
        ) -> Result<workstation::Manage, Error> {
            unreachable!()
        }
        fn workstation_browser(
            &self,
            _: &workstation::BrowserRequest,
        ) -> Result<workstation::Browser, Error> {
            unreachable!()
        }
        fn library(&self) -> Result<NativeLibrary, Error> {
            unreachable!()
        }
        fn library_with_unadded(&self, _: bool) -> Result<NativeLibrary, Error> {
            unreachable!()
        }
        fn add_to_library(&self, _: &str) -> Result<Option<AddedGame>, Error> {
            unreachable!()
        }
        fn update_game(
            &self,
            _: &str,
        ) -> Result<nightjar_core::http::native_api::library::UpdateReply, Error> {
            unreachable!()
        }
        fn session(&self) -> Result<nightjar_core::http::native_api::session::Session, Error> {
            unreachable!()
        }
        fn session_action(
            &self,
            _: nightjar_core::http::native_api::session::ActionId,
            _: Option<&nightjar_core::http::native_api::session::GameTarget>,
        ) -> Result<nightjar_core::http::native_api::session::Session, Error> {
            unreachable!()
        }
        fn stream_move(&self) -> Result<StreamMove, Error> {
            unreachable!()
        }
        fn continue_here(&self) -> Result<nightjar_core::http::native_api::session::Session, Error> {
            unreachable!()
        }
        fn couch_menu(
            &self,
            _: bool,
        ) -> Result<nightjar_core::http::native_api::session::CouchMenu, Error> {
            unreachable!()
        }
        fn radeon(&self) -> Result<nightjar_core::http::native_api::radeon::Radeon, Error> {
            unreachable!()
        }
        fn write_radeon(
            &self,
            _: &nightjar_core::http::native_api::radeon::SettingsWrite,
        ) -> Result<nightjar_core::http::native_api::radeon::Radeon, Error> {
            unreachable!()
        }
        fn restore_radeon(&self) -> Result<nightjar_core::http::native_api::radeon::Radeon, Error> {
            unreachable!()
        }
        fn power_capabilities(&self) -> Result<PowerReply, PowerError> {
            unreachable!()
        }
        fn sleep(&self, _: &str) -> Result<PowerReply, PowerError> {
            unreachable!()
        }
        fn pc_power(&self) -> Result<PcPowerOffer, Error> {
            unreachable!()
        }
        fn power_pc(&self, _: PcPower, _: &str) -> Result<(), Error> {
            unreachable!()
        }
        fn usb_setup(&self) -> Result<UsbSetup, Error> {
            unreachable!()
        }
        fn set_up_usb(&self) -> Result<UsbSetup, Error> {
            unreachable!()
        }
        fn host_update(&self) -> Result<HostUpdate, Error> {
            unreachable!()
        }
        fn install_host_update(&self) -> Result<HostUpdate, Error> {
            unreachable!()
        }
        fn pairing_requests(&self) -> Result<PairingRequests, Error> {
            unreachable!()
        }
        fn approve_pairing(&self, _: &str, _: &str) -> Result<PairingApproved, Error> {
            unreachable!()
        }
        fn deny_pairing(&self, _: &str) -> Result<PairingRequests, Error> {
            unreachable!()
        }
        fn session_guests(&self) -> Result<SessionGuests, Error> {
            unreachable!()
        }
        fn guest_action(&self, _: &GuestAction) -> Result<SessionGuests, Error> {
            unreachable!()
        }
        fn create_invite(&self, _: &InviteCreate) -> Result<InviteCreated, Error> {
            unreachable!()
        }
        fn wake(&self) -> Result<Wake, Error> {
            unreachable!()
        }
        fn coop(&self) -> Result<Coop, Error> {
            unreachable!()
        }
        fn join_coop(&self, _: u32) -> Result<CoopJoined, Error> {
            unreachable!()
        }
        fn audio(&self) -> Result<Audio, Error> {
            unreachable!()
        }
        fn write_audio(&self, _: &AudioWrite) -> Result<Audio, Error> {
            unreachable!()
        }
    }

    impl SessionHost for WaitingHost {}

    const START_ARG: &str = r#"{"attachment":"","generation":1,"request_id":3,"expected_generation":0,"expected_revision":0,"action":{"action":"start"}}"#;

    #[test]
    fn workstation_session_slot_cancels_before_and_during_wait_and_cleans_up() {
        // 1. Pre-cancelled slot never invokes the host and reclaims immediately.
        let pre = create();
        assert!(cancel(pre));
        assert!(!cancel(pre));
        let host = WaitingHost::new(None);
        let reply: serde_json::Value =
            serde_json::from_str(&run(pre, Ok(host), START_ARG)).unwrap();
        assert_eq!(reply["error"]["kind"], "cancelled");

        // 2. Cancelling mid-call turns the result into cancelled and cleans up.
        let mid = create();
        let host = WaitingHost::new(Some(mid));
        let reply: serde_json::Value =
            serde_json::from_str(&run(mid, Ok(host), START_ARG)).unwrap();
        assert_eq!(reply["error"]["kind"], "cancelled");
        assert!(!cancel(mid));

        // 3. Normal success returns the ticket and cleans up.
        let ok_id = create();
        let host = WaitingHost::new(None);
        let reply: serde_json::Value =
            serde_json::from_str(&run(ok_id, Ok(host), START_ARG)).unwrap();
        assert_eq!(reply["ok"]["result"], "ticket");
        assert!(!cancel(ok_id));
    }
}
