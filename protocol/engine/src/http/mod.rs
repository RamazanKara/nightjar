//! Host HTTP: serverinfo, PIN pairing, the app list and box art, launch, resume and cancel.
//!
//! Ported from moonlight-android's NvHTTP, PairingManager, NvApp and Nightjar's
//! HostCapabilities (GPL-3.0, Cameron Gutman and contributors, extended for Nightjar by
//! RamazanKara). Plain HTTP serves serverinfo and pairing; everything else is HTTPS with the
//! client certificate, trusting only the host certificate pinned at pairing. The API is
//! blocking; call it from a worker thread.

pub mod bitrate_trial;
mod client_ops;
mod clipboard_image;
mod coop;
#[doc(hidden)]
pub mod crypto;
#[doc(hidden)]
pub mod der;
mod device_approval;
mod files;
mod folders;
pub mod foundation;
mod hardware_metrics;
pub mod hub;
#[doc(hidden)]
pub mod identity;
mod internet_play;
mod native;
mod native_curtain;
mod native_doctor;
mod native_party_audio;
mod native_suspend;
mod native_workstation;
mod native_workstation_workspaces;
mod network_path;
pub mod pace;
mod pc_power;
mod power;
mod probe;
#[doc(hidden)]
pub mod rate_check;
mod remote_check;
mod session_guests;
pub mod transfers;
#[doc(hidden)]
pub mod transport;
mod upgrade;
pub mod usb;
#[doc(hidden)]
pub mod wire;

#[doc(hidden)]
pub mod pairing;
mod protocol;
#[doc(hidden)]
pub use protocol::{LaunchVerb, Protocol};
pub use clipboard_image::{
    ImageClipboardError, MAX_CLIPBOARD_IMAGE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE,
    PNG_SIGNATURE, png_size,
};
pub use coop::{
    Coop, CoopEnd, CoopEndReason, CoopGame, CoopJoined, CoopPhase, CoopPlayer, CoopProblem,
    CoopSession,
};
pub use der::{
    certificate_sha256_der, certificate_sha256_pem, pem_decode_certificate, pem_encode_certificate,
};
pub use device_approval::{
    FEATURE_PAIRING_APPROVE, PairingApprove, PairingApproved, PairingDeny, PairingRequest,
    PairingRequests, valid_pairing_pin,
};
pub use files::{FileError, FileList, FileRefusal, RemoteFile, TransferCancel, Uploaded};
pub use folders::{
    EntryKind, FolderAccess, FolderEntries, FolderEntry, MAX_FOLDER_DEPTH, PART_SUFFIX,
    SharedFolder, child_path, collision_name, file_name, has_part_suffix, parent_path,
};
pub use hardware_metrics::{
    CPU_METRICS, GPU_METRICS, GpuMetrics, HardwareMetrics, MAX_HARDWARE_METRICS_BYTES, Readings,
};
pub use hub::{HubCoverResult, HubDeleteResult, HubPutResult, HubSnapshotResult};
pub use identity::ClientIdentity;
pub use internet_play::{InternetPlay, MAX_INTERNET_PLAY_BYTES, merge_pending_networks};
pub use native::{
    AddedGame, FilePermissions, GameExtra, MovedTo, NativeCapabilities, NativeLibrary, PlayingOn,
    StreamMove,
};
pub use network_path::{MAX_NETWORK_PATH_BYTES, NetworkPath};
pub use pairing::{PairFailure, PairResult, PairStep};
pub use pc_power::{
    FEATURE_RESTART, FEATURE_SHUTDOWN, FEATURE_UPDATE, HostUpdate, LateRefusal,
    POWER_TOKEN_REFRESH, PcPower, PcPowerOffer, PowerAvailability, host_words, update_arrived,
};
pub use power::{PowerError, PowerReply, Refusal};
pub use probe::{
    Bandwidth, JUMBO_PROBE_FPS, JUMBO_PROBE_KBPS, LINK_PROBE_BYTES, PROBE_FLOOR_KBPS,
    PROBE_START_SHARE, Untested, jumbo_probe_passes, jumbo_probe_size, probe_start_kbps,
};
pub use remote_check::{ConnectionTestStats, REMOTE_CHECK_PROBES, RemoteCheck, RemoteOutcome};
pub use session_guests::{
    FEATURE_GUEST_INVITES, FEATURE_SESSION_GUESTS, GUEST_CONTROLLER, GUEST_KEYBOARD_MOUSE,
    GUEST_PERMISSIONS, GUEST_VIEW, GUESTS_POLL_MS, GuestAction, GuestNotice, GuestReader,
    GuestRequest, GuestsAnswer, INVITED_JOINS_ONLY, InviteCreate, InviteCreated, SessionGuest,
    SessionGuests, guest_ended, guest_notice,
};
#[doc(hidden)]
pub use transport::pinned_tls_config;
pub use transport::{HostClientCanceller, set_app_version};
pub use usb::{
    TOKEN_HEADER as USB_TOKEN_HEADER, TUNNEL_PATH as USB_TUNNEL_PATH, UPGRADE as USB_UPGRADE,
    UsbTunnel,
};

/// Re-exported pure HTTP DTOs and parsers from `nightjar_policy::http`.
pub use nightjar_policy::http::{
    App, AppControl, AppRole, Availability, DEFAULT_HTTP_PORT, DEFAULT_HTTPS_PORT,
    DisplayLuminance, Error, Evidence, Family, Feature, GameStreamHost, HostApiError,
    HostCapabilities, HostPlatform, HostProtocol, HostStatus, LaunchUnanswered,
    PERMISSION_CLIPBOARD_READ, PERMISSION_CLIPBOARD_SET, PERMISSION_CONTROLLER, PERMISSION_INPUT,
    PERMISSION_LAUNCH, PERMISSION_LIST, PERMISSION_SERVER_COMMAND, PERMISSION_VIEW,
    PYROWAVE_CODEC_BITS, Reason, SECOND_SCREEN_PARAMETER, ServerInfo, app_control, parse_app_list,
    parse_rubylight_version, xml,
};
pub use rubylight_native_api as native_api;

#[doc(hidden)]
pub mod capabilities {
    #[cfg(any(test, feature = "test-support"))]
    pub use nightjar_policy::http::{
        Availability, Evidence, Family, HostCapabilities, Reason, parse_rubylight_version,
    };
    pub use nightjar_policy::http::{Feature, PYROWAVE_BANDWIDTH_PROBE_BYTES};
}
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod apps {
    pub use nightjar_policy::http::parse_app_list;
}
#[doc(hidden)]
pub mod serverinfo {
    #[cfg(any(test, feature = "test-support"))]
    pub use nightjar_policy::http::{ServerInfo, parse_version_quad};
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub mod tests {
        #[doc(hidden)]
        pub const RUBYLIGHT: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><NetworkPathVersion>1</NetworkPathVersion><HardwareMetricsVersion>0</HardwareMetricsVersion><hostname>Gaming PC</hostname><appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion><uniqueid>0123-ABCD</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>5</currentgame><currentgameuuid>uuid-5</currentgameuuid><state>SUNSHINE_SERVER_BUSY</state><LocalIP>192.168.1.20</LocalIP><mac>AA:BB:CC:DD:EE:FF</mac><MaxLumaPixelsHEVC>1869449984</MaxLumaPixelsHEVC><ServerCodecModeSupport>8457985</ServerCodecModeSupport><RustHostVersion>2.2.21</RustHostVersion><RustHostEncoderBitrateKbps>40000</RustHostEncoderBitrateKbps><RustHostInitialEncoderBitrateKbps>50000</RustHostInitialEncoderBitrateKbps><RustHostSessionCount></RustHostSessionCount><PyroWaveHostLinkMbps>2500</PyroWaveHostLinkMbps><PyroWaveBandwidthProbeBytes>33554432</PyroWaveBandwidthProbeBytes><PyroWaveUdpProbeVersion>1</PyroWaveUdpProbeVersion><PyroWaveUdpHandshakeVersion>1</PyroWaveUdpHandshakeVersion><PyroWaveUdpProbeBurstVersion>1</PyroWaveUdpProbeBurstVersion><PyroWaveWireBudgetVersion>1</PyroWaveWireBudgetVersion><PyroWaveCriticalFecPercentage>20</PyroWaveCriticalFecPercentage><PyroWaveMinParityShards>2</PyroWaveMinParityShards><Permission>119480064</Permission><FrameLimiterSupported>1</FrameLimiterSupported><FrameLimiterEnabled>1</FrameLimiterEnabled><VirtualDisplayFrameLimiterEnabled>0</VirtualDisplayFrameLimiterEnabled><FrameLimiterFpsLimitMilliHz>119880</FrameLimiterFpsLimitMilliHz><VirtualDisplayCapable>true</VirtualDisplayCapable><VirtualDisplayDriverReady>false</VirtualDisplayDriverReady><ControllerPreparation>1</ControllerPreparation><VirtualDisplayHDRCapable>true</VirtualDisplayHDRCapable><ServerCommand>Sleep</ServerCommand><ServerCommand></ServerCommand></root>";
    }
}

use std::sync::{Arc, Mutex};
use std::time::Duration;
use transport::{After, Cancel, Host, Kept, Request, Timeouts};

const SHORT_CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);
#[doc(hidden)]
pub const LONG_CONNECT_TIMEOUT: Duration = Duration::from_millis(5000);
#[doc(hidden)]
pub const READ_TIMEOUT: Duration = Duration::from_millis(7000);
/// The longest a PC may take to answer a launch or resume: it prepares the session first (its
/// preparation commands, a display, the game), which can take a while, but a PC that never
/// answers must not hold the start for good. Android's `NvHTTP.LAUNCH_READ_TIMEOUT_SECONDS`.
pub const LAUNCH_READ_TIMEOUT: Duration = Duration::from_secs(120);
#[doc(hidden)]
pub const MAX_XML_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_APP_LIST_BYTES: usize = 4 * 1024 * 1024;
const MAX_BOX_ART_BYTES: usize = 16 * 1024 * 1024;
const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;

/// The SHA-256 of a stored host certificate's DER: what a QR pairing link's `fp` names.
pub fn certificate_sha256(pem: &str) -> Result<[u8; 32], Error> {
    let mut hash = [0; 32];
    hash.copy_from_slice(&crypto::sha256(&der::pem_decode(pem, "CERTIFICATE")?));
    Ok(hash)
}

/// True when box art is one of the pictures a PC brings itself (its grey box, its desktop, Steam's
/// mark) rather than the app's own cover: hosts answer `/appasset` with it instead of a 404, and the
/// app's title stands in for it. The list is [`nightjar_policy::game_info::built_in`].
pub fn is_placeholder_box_art(bytes: &[u8]) -> bool {
    nightjar_policy::game_info::built_in::is_built_in(bytes.len() as u64, || {
        ring::digest::digest(&ring::digest::SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

/// How a serverinfo answer was reached ([`crate::http::Client::server_info_checked`]), which says what
/// its `PairStatus` is worth: hosts report 0 over plain HTTP whatever they hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfoPath {
    /// Over HTTPS from the pinned certificate: `PairStatus` is the host's word.
    Pinned,
    /// The pinned certificate's host refused this client (401) and answered over HTTP: it no
    /// longer knows this client.
    Refused,
    /// A 401 under the pinned certificate without the GameStream refusal. Sunshine's web UI has
    /// the same certificate and answers that to everybody, so on its own it neither moves a PC
    /// nor ends its pairing. Only a pairing link for the certificate makes it usable.
    Unauthorized,
    /// Another certificate was presented at this address and the client fell back to HTTP
    /// (`server_info_with_cert_check`); `PairStatus` says nothing about our pairing.
    CertificateMismatch,
    /// Over plain HTTP with nothing pinned: `PairStatus` says nothing of a pairing.
    Plain,
}

/// A launch's failure after `waited`: a timeout that took the whole `limit` is the PC's missing
/// answer; a connect that timed out early stays the usual connection failure.
#[doc(hidden)]
pub fn launch_failure(error: Error, waited: Duration, limit: Duration) -> Error {
    match error {
        Error::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) && waited >= limit =>
        {
            Error::Io(std::io::Error::other(LaunchUnanswered {
                seconds: limit.as_secs().max(1),
            }))
        }
        other => other,
    }
}

#[derive(Default)]
struct State {
    https_port: u16,
    server_certificate: Option<Vec<u8>>,
    tls: Option<Arc<rustls::ClientConfig>>,
    /// [`crate::http::Client::take_pairing_refusal`].
    pairing_refusal: Option<String>,
    /// [`crate::http::Client::pair_only_by_pake`].
    only_pake: bool,
    /// The library this PC sent last, for a request that only asks whether it changed.
    library: Option<native::KeptLibrary>,
}

/// One host, reached at one address. Methods block; the client may be shared across threads.
#[cfg(any(test, feature = "test-support"))]
pub type HostClient = Client<()>;

pub struct Client<P> {
    protocol: std::marker::PhantomData<fn() -> P>,
    #[doc(hidden)]
    pub host: Host,
    #[doc(hidden)]
    pub http_port: u16,
    identity: Option<Arc<ClientIdentity>>,
    unique_id: String,
    device_name: String,
    #[doc(hidden)]
    pub second_screen: bool,
    state: Mutex<State>,
    /// The connection a launch's requests share, with a host that keeps it open.
    kept: Kept,
    /// Guest GETs span separate Android native calls. Keep these apart from a launch.
    guest_connection: std::sync::OnceLock<Box<Kept>>,
    #[doc(hidden)]
    pub cancel: Arc<Cancel>,
}

#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum Scheme {
    Http,
    Https,
}

impl<P> Client<P> {
    /// `address` is an IP literal (IPv6 may carry a scope) or a host name.
    pub fn new(
        address: &str,
        http_port: u16,
        identity: Arc<ClientIdentity>,
    ) -> Result<Self, Error> {
        let unique_id = identity.unique_id().to_owned();
        Ok(Self {
            protocol: std::marker::PhantomData,
            host: Host::parse(address)?,
            http_port,
            identity: Some(identity),
            unique_id,
            device_name: "Nightjar".into(),
            second_screen: false,
            state: Mutex::new(State::default()),
            kept: Kept::default(),
            guest_connection: Default::default(),
            cancel: Arc::new(Cancel::default()),
        })
    }

    /// An unauthenticated client (no client certificate/key) for HTTP-only calls or tests.
    pub fn new_unauthenticated(
        address: &str,
        http_port: u16,
        unique_id: impl Into<String>,
    ) -> Result<Self, Error> {
        Ok(Self {
            protocol: std::marker::PhantomData,
            host: Host::parse(address)?,
            http_port,
            identity: None,
            unique_id: unique_id.into(),
            device_name: "Nightjar".into(),
            second_screen: false,
            state: Mutex::new(State::default()),
            kept: Kept::default(),
            guest_connection: Default::default(),
            cancel: Arc::new(Cancel::default()),
        })
    }

    /// The name the host shows for this client while pairing.
    pub fn with_device_name(mut self, name: impl Into<String>) -> Self {
        self.device_name = name.into();
        self
    }

    /// Every request is the second screen's, with [`SECOND_SCREEN_PARAMETER`]: launch, resume,
    /// bitrate, the PC's bitrate controller, metrics and cancel alike.
    pub fn with_second_screen(mut self) -> Self {
        self.second_screen = true;
        self
    }

    /// Enables or disables the second-screen flag on an existing client instance.
    pub fn set_second_screen(&mut self, second_screen: bool) {
        self.second_screen = second_screen;
    }

    /// The HTTPS port from an earlier serverinfo, to skip asking for it.
    pub fn with_https_port(self, port: u16) -> Self {
        self.set_https_port(port);
        self
    }

    /// Updates the cached HTTPS port in-place (0 forces rediscovery via HTTP `serverinfo`).
    pub fn set_https_port(&self, port: u16) {
        self.state.lock().unwrap().https_port = port;
    }

    /// Currently cached HTTPS port (0 if unknown).
    pub fn https_port_cached(&self) -> u16 {
        self.state.lock().unwrap().https_port
    }

    /// The host certificate stored at pairing (PEM).
    pub fn with_server_certificate_pem(self, pem: &str) -> Result<Self, Error> {
        let der = der::pem_decode(pem, "CERTIFICATE")?;
        self.pin(Some(der));
        Ok(self)
    }

    /// Pins (or clears, with `None`) the host certificate DER bytes in-place.
    pub fn pin_server_certificate_der(&self, der: Option<Vec<u8>>) {
        self.pin(der);
    }

    /// The pinned host certificate DER bytes, if any.
    pub fn server_certificate_der(&self) -> Option<Vec<u8>> {
        self.state.lock().unwrap().server_certificate.clone()
    }

    /// The pinned host certificate as PEM, if any.
    pub fn server_certificate_pem(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        state
            .server_certificate
            .as_deref()
            .map(|d| der::pem_encode(d, "CERTIFICATE"))
    }

    pub fn identity(&self) -> Option<&ClientIdentity> {
        self.identity.as_deref()
    }

    /// Aborts requests in flight, such as a pairing waiting for its PIN, and every later one.
    pub fn cancel_pending_requests(&self) {
        self.cancel.cancel();
    }

    /// Whether [`crate::http::Client::cancel_pending_requests`] has been called on this client.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Returns a cloneable cancellation handle that can abort requests from another thread.
    pub fn canceller(&self) -> HostClientCanceller {
        HostClientCanceller(Arc::clone(&self.cancel))
    }

    /// The same host and pairing, untouched by this client's [`crate::http::Client::cancel_pending_requests`]:
    /// for a request that must still go after the stream ends, such as turning a PC's own bitrate
    /// controller off again.
    pub fn detached(&self) -> Self {
        let state = self.state.lock().unwrap();
        Self {
            protocol: std::marker::PhantomData,
            host: self.host.clone(),
            http_port: self.http_port,
            identity: self.identity.clone(),
            unique_id: self.unique_id.clone(),
            device_name: self.device_name.clone(),
            second_screen: self.second_screen,
            state: Mutex::new(State {
                https_port: state.https_port,
                server_certificate: state.server_certificate.clone(),
                tls: state.tls.clone(),
                pairing_refusal: None,
                only_pake: false,
                library: None,
            }),
            kept: Kept::default(),
            guest_connection: Default::default(),
            cancel: Arc::new(Cancel::default()),
        }
    }

    fn pin(&self, der: Option<Vec<u8>>) {
        let mut state = self.state.lock().unwrap();
        state.server_certificate = der;
        state.tls = None;
        state.library = None;
    }

    #[doc(hidden)]
    pub fn url_target(&self, path: &str, query: Option<&str>) -> String {
        let mut target = format!("{path}?");
        if let Some(query) = query {
            target.push_str(query);
            target.push('&');
        }
        target.push_str(&format!(
            "uniqueid={}&uuid={}",
            transport::encode_query(&self.unique_id),
            transport::random_uuid()
        ));
        if self.second_screen {
            target.push_str(&format!("&{SECOND_SCREEN_PARAMETER}=1"));
        }
        if path == "pair" {
            target.push_str(&format!(
                "&devicename={}",
                transport::encode_query(&self.device_name)
            ));
        }
        target
    }

    fn tls(&self) -> Result<Arc<rustls::ClientConfig>, Error> {
        let mut state = self.state.lock().unwrap();
        if let Some(tls) = &state.tls {
            return Ok(tls.clone());
        }
        let server = state
            .server_certificate
            .as_deref()
            .ok_or(Error::NotPaired)?;
        let identity = self
            .identity
            .as_deref()
            .ok_or_else(|| Error::InvalidIdentity("missing client certificate".into()))?;
        let tls = transport::tls_config(
            server,
            identity.certificate_der(),
            identity.private_key_pkcs8(),
        )?;
        state.tls = Some(tls.clone());
        Ok(tls)
    }

    /// The HTTPS port, asking serverinfo over HTTP the first time.
    fn https_port(&self, likely_online: bool) -> Result<u16, Error> {
        let known = self.state.lock().unwrap().https_port;
        if known != 0 {
            return Ok(known);
        }
        let connect = if likely_online {
            LONG_CONNECT_TIMEOUT
        } else {
            SHORT_CONNECT_TIMEOUT
        };
        let raw = self.request_text(
            Scheme::Http,
            "serverinfo",
            None,
            connect,
            Some(READ_TIMEOUT),
        )?;
        let port = ServerInfo::parse(&raw, self.http_port)?.https_port;
        self.state.lock().unwrap().https_port = port;
        Ok(port)
    }

    #[doc(hidden)]
    pub fn request(
        &self,
        scheme: Scheme,
        path: &str,
        query: Option<&str>,
        connect: Duration,
        read: Option<Duration>,
        body_limit: usize,
    ) -> Result<(Vec<u8>, Option<std::net::SocketAddr>), Error> {
        let (port, tls) = match scheme {
            Scheme::Http => (self.http_port, None),
            Scheme::Https => (self.https_port(true)?, Some(self.tls()?)),
        };
        let target = self.url_target(path, query);
        let timeouts = Timeouts { connect, read };
        #[cfg(any(test, feature = "test-support"))]
        SENT.with_borrow_mut(|sent| sent.push((path.to_owned(), timeouts)));
        let request = Request {
            host: &self.host,
            port,
            target: &target,
            tls: tls.clone(),
            timeouts,
            body_limit,
        };
        let (response, peer) = match tls {
            None => (transport::get(&request, &self.cancel)?, None),
            Some(tls) => {
                let (response, peer) = self.get_kept(&request, &tls, path)?;
                (response, Some(peer))
            }
        };
        match response.status {
            200..=299 => Ok((response.body, peer)),
            // Wolf sends the GameStream refusal with this HTTP status, Sunshine with 200.
            401 if path == "serverinfo" && is_client_refusal(&response.body) => {
                Ok((response.body, peer))
            }
            404 => Err(Error::NotFound(format!("/{path}"))),
            code => Err(Error::Status {
                code: code as i32,
                message: response.reason,
            }),
        }
    }

    /// A GET over the client's kept connection where the host keeps them.
    fn get_kept(
        &self,
        request: &Request<'_>,
        tls: &Arc<rustls::ClientConfig>,
        path: &str,
    ) -> Result<(transport::Response, std::net::SocketAddr), Error> {
        let certificate = self.server_certificate_der().unwrap_or_default();
        // Only requests that read keep it. A launch goes over the same connection, but once,
        // and closes it like every launch did.
        let after = match path {
            "serverinfo" | "applist" => {
                transport::idle_time(request.host, request.port, &certificate)
                    .map_or(After::Close, After::Keep)
            }
            "launch" | "resume" | "launch-paused" => After::Launch,
            _ => After::Close,
        };
        let (response, peer) = self.kept.get(request, tls, &self.cancel, after)?;
        if path == "serverinfo" {
            transport::learn(request.host, request.port, &certificate, &response);
        }
        Ok((response, peer))
    }

    /// Closes the launch connection. A guest read may follow on the same pooled client.
    #[doc(hidden)]
    pub fn close_kept(&self) {
        self.kept.clear();
    }

    #[doc(hidden)]
    pub fn request_text(
        &self,
        scheme: Scheme,
        path: &str,
        query: Option<&str>,
        connect: Duration,
        read: Option<Duration>,
    ) -> Result<String, Error> {
        let limit = if path == "applist" {
            MAX_APP_LIST_BYTES
        } else {
            MAX_XML_RESPONSE_BYTES
        };
        let (body, _) = self.request(scheme, path, query, connect, read, limit)?;
        String::from_utf8(body).map_err(|_| Error::Malformed("host reply is not UTF-8".into()))
    }
}

fn is_client_refusal(body: &[u8]) -> bool {
    std::str::from_utf8(body)
        .is_ok_and(|text| matches!(xml::parse_reply(text), Err(Error::Status { code: 401, .. })))
}


#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// The path and timeouts of every request `HostClient::request` built on this thread.
    pub static SENT: std::cell::RefCell<Vec<(String, Timeouts)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}
