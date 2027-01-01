//! Nightjar's private, paired Work channel loop. Keep it with the window
//! controller and call sync after local consent, focus or presentation changes.
//! The caller owns the event loop and all platform I/O.

use crate::http::{self, ClientIdentity};
use crate::{
    work_audio as audio, work_clipboard as clipboard, work_files as files, work_input as input,
    work_webauthn as webauthn,
};
use clipboard::{Format, Item, Revision};
use nightjar_policy::workstation::{
    FrameStamp, InputId, Role,
    windows::{SurfaceKey, WindowController},
};
use rubylight_native_api::workstation::WorkstationCapabilities;
pub use rubylight_wire::work_bind::{
    ALPN, Error, Route, Service,
    transport::{ClientTransport, Event, MAX_RECORD_TIME, ServerTransport},
};
use rubylight_wire::work_bind::{
    Client,
    transport::{ClipboardSend, Delivery},
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, HandshakeKind, ProtocolVersion,
    SignatureScheme, StreamOwned,
};
use std::{
    collections::BTreeMap,
    fmt,
    io::ErrorKind,
    net::TcpStream,
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// Default TCP + TLS 1.3 handshake connect timeout for the private Work channel.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Default per-record I/O deadline for framed Work traffic on the TLS 1.3 stream.
pub const DEFAULT_RECORD_TIMEOUT: Duration = Duration::from_secs(5);

/// Parameters for dialing a paired host's dedicated mutual-TLS 1.3 ALPN
/// `rubylight-work/1` endpoint.
///
/// Session resumption and 0-RTT early data are always disabled, and `Debug`
/// redacts the attachment token and certificate/key material.
#[derive(Clone)]
pub struct WorkTlsConfig {
    pub host_addr: String,
    pub work_port: u16,
    pub pinned_host_cert_der: Vec<u8>,
    pub identity: ClientIdentity,
    attachment_token: Zeroizing<String>,
    pub generation: u64,
    pub role: Role,
    pub connect_timeout: Duration,
    pub record_timeout: Duration,
}

impl WorkTlsConfig {
    /// Builds a Work TLS 1.3 dialer configuration with default timeouts.
    pub fn new(
        host_addr: impl Into<String>,
        work_port: u16,
        pinned_host_cert_der: Vec<u8>,
        identity: ClientIdentity,
        attachment_token: impl Into<String>,
        generation: u64,
        role: Role,
    ) -> Self {
        Self {
            host_addr: host_addr.into(),
            work_port,
            pinned_host_cert_der,
            identity,
            attachment_token: Zeroizing::new(attachment_token.into()),
            generation,
            role,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            record_timeout: DEFAULT_RECORD_TIMEOUT,
        }
    }

    pub fn attachment_token(&self) -> &str {
        self.attachment_token.as_str()
    }
}

impl fmt::Debug for WorkTlsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkTlsConfig")
            .field("host_addr", &self.host_addr)
            .field("work_port", &self.work_port)
            .field("generation", &self.generation)
            .field("role", &self.role)
            .field("connect_timeout", &self.connect_timeout)
            .field("record_timeout", &self.record_timeout)
            .finish_non_exhaustive()
    }
}

/// Errors returned when dialing and binding a private Work TLS 1.3 connection.
/// Never carries the attachment token or private key material.
#[derive(Debug)]
pub enum ConnectError {
    InvalidConfig(&'static str),
    Io(std::io::Error),
    CertificateMismatch,
    AlpnMismatch,
    Tls(String),
    Bind(Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid Work TLS configuration: {msg}"),
            Self::Io(err) => write!(f, "Work TCP/TLS I/O failed: {err}"),
            Self::CertificateMismatch => {
                f.write_str("host certificate did not match the paired pin")
            }
            Self::AlpnMismatch => {
                f.write_str("host did not negotiate the rubylight-work/1 ALPN protocol")
            }
            Self::Tls(msg) => write!(f, "Work TLS 1.3 handshake failed: {msg}"),
            Self::Bind(err) => write!(f, "Work transport binding failed: {err:?}"),
        }
    }
}

impl std::error::Error for ConnectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

/// Accepts strictly the pinned host leaf certificate DER and TLS 1.3 signatures only.
#[derive(Debug)]
struct PinnedHostVerifier {
    pinned_der: Vec<u8>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinnedHostVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.pinned_der.as_slice() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General(
            "Work transport requires TLS 1.3".into(),
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn map_rustls_error(error: rustls::Error) -> ConnectError {
    match error {
        rustls::Error::InvalidCertificate(_) => ConnectError::CertificateMismatch,
        rustls::Error::AlertReceived(rustls::AlertDescription::NoApplicationProtocol) => {
            ConnectError::AlpnMismatch
        }
        other => ConnectError::Tls(other.to_string()),
    }
}

fn map_io_tls_error(error: std::io::Error) -> ConnectError {
    let inner = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<rustls::Error>())
        .cloned();
    match inner {
        Some(err) => map_rustls_error(err),
        None => ConnectError::Io(error),
    }
}

fn validate_config(config: &WorkTlsConfig) -> Result<(), ConnectError> {
    if config.host_addr.trim().is_empty() {
        return Err(ConnectError::InvalidConfig("host address is empty"));
    }
    if config.work_port == 0 {
        return Err(ConnectError::InvalidConfig("work port must be nonzero"));
    }
    if config.pinned_host_cert_der.is_empty() {
        return Err(ConnectError::InvalidConfig(
            "pinned host certificate DER is empty",
        ));
    }
    let token = config.attachment_token();
    if token.is_empty()
        || token.len() > 128
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(ConnectError::InvalidConfig("invalid attachment token"));
    }
    if config.generation == 0 {
        return Err(ConnectError::InvalidConfig("generation must be nonzero"));
    }
    if config.connect_timeout.is_zero() {
        return Err(ConnectError::InvalidConfig(
            "connect timeout must be nonzero",
        ));
    }
    if config.record_timeout.is_zero() || config.record_timeout > MAX_RECORD_TIME {
        return Err(ConnectError::InvalidConfig(
            "record timeout must be positive and at most MAX_RECORD_TIME",
        ));
    }
    Ok(())
}

fn build_client_tls_config(
    pinned_host_cert_der: &[u8],
    identity: &ClientIdentity,
) -> Result<Arc<ClientConfig>, ConnectError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = PinnedHostVerifier {
        pinned_der: pinned_host_cert_der.to_vec(),
        provider: Arc::clone(&provider),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(map_rustls_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(
            vec![CertificateDer::from(identity.certificate_der().to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                identity.private_key_pkcs8().to_vec(),
            )),
        )
        .map_err(map_rustls_error)?;
    config.alpn_protocols = vec![ALPN.to_vec()];
    config.resumption = rustls::client::Resumption::disabled();
    config.enable_early_data = false;
    Ok(Arc::new(config))
}

fn map_host_connect_error(error: http::Error) -> ConnectError {
    match error {
        http::Error::Io(err) => ConnectError::Io(err),
        http::Error::InvalidArgument(_) => ConnectError::InvalidConfig("invalid Work host address"),
        other => ConnectError::Io(std::io::Error::other(other.to_string())),
    }
}

/// Connects TCP with `TCP_NODELAY`, performs a strict mutual-TLS 1.3 handshake
/// with ALPN `rubylight-work/1` and pinned host certificate verification
/// (resumption and 0-RTT early data disabled), and returns a bound
/// [`ClientTransport`].
pub fn connect_transport(config: &WorkTlsConfig) -> Result<ClientTransport, ConnectError> {
    validate_config(config)?;
    let tls_config = build_client_tls_config(&config.pinned_host_cert_der, &config.identity)?;
    let host = http::transport::Host::parse(&config.host_addr).map_err(map_host_connect_error)?;
    let mut tcp = http::transport::connect(&host, config.work_port, config.connect_timeout, None)
        .map_err(map_host_connect_error)?;
    tcp.set_nodelay(true).map_err(ConnectError::Io)?;
    let peer = tcp.peer_addr().map_err(ConnectError::Io)?;
    let server_name =
        ServerName::try_from(host.name.clone()).unwrap_or_else(|_| ServerName::from(peer.ip()));

    let mut conn = ClientConnection::new(tls_config, server_name).map_err(map_rustls_error)?;
    let deadline = Instant::now() + config.connect_timeout;
    while conn.is_handshaking() || conn.wants_write() {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| ConnectError::Io(ErrorKind::TimedOut.into()))?;
        let _ = tcp.set_read_timeout(Some(remaining));
        let _ = tcp.set_write_timeout(Some(remaining));
        match conn.complete_io(&mut tcp) {
            Ok((0, 0)) => {
                return Err(ConnectError::Io(ErrorKind::UnexpectedEof.into()));
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(map_io_tls_error(err)),
        }
    }

    if conn.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
        return Err(ConnectError::Tls(
            "negotiated TLS protocol version was not TLS 1.3".into(),
        ));
    }
    if !matches!(
        conn.handshake_kind(),
        Some(HandshakeKind::Full | HandshakeKind::FullWithHelloRetryRequest)
    ) {
        return Err(ConnectError::Tls(
            "Work transport requires a full TLS 1.3 handshake".into(),
        ));
    }
    if conn.alpn_protocol() != Some(ALPN) {
        return Err(ConnectError::AlpnMismatch);
    }

    let stream: StreamOwned<ClientConnection, TcpStream> = StreamOwned::new(conn, tcp);
    ClientTransport::new(
        stream,
        &config.pinned_host_cert_der,
        config.attachment_token(),
        config.generation,
        config.record_timeout,
    )
    .map_err(ConnectError::Bind)
}

/// Dials a paired host's mutual-TLS 1.3 ALPN `rubylight-work/1` endpoint and
/// binds the resulting [`ClientTransport`] into [`Channels`] pinned to
/// `(windows, stamp)` for the configured attachment token, generation, and role.
pub fn connect(
    config: &WorkTlsConfig,
    windows: &WindowController,
    stamp: FrameStamp,
) -> Result<Channels, ConnectError> {
    validate_config(config)?;
    if config.generation != stamp.generation {
        return Err(ConnectError::Bind(Error::Stale));
    }
    if !windows
        .session()
        .scope()
        .is_some_and(|scope| scope.role == config.role)
    {
        return Err(ConnectError::Bind(Error::Denied));
    }
    let transport = connect_transport(config)?;
    Channels::attach(transport, windows, stamp).map_err(ConnectError::Bind)
}

enum Pending {
    Audio(audio::Negotiation),
    Clipboard(clipboard::Negotiation, Revision),
    Input(input::Negotiation),
    WebAuthn(webauthn::Negotiation),
}

enum Active {
    Audio(audio::Audio),
    Clipboard(clipboard::Clipboard),
    Input(input::Input),
    WebAuthn(webauthn::WebAuthn),
}

impl Pending {
    fn cancel(self, windows: &mut WindowController) {
        match self {
            Self::Audio(p) => p.cancel(windows),
            Self::Clipboard(p, _) => p.cancel(windows),
            Self::Input(p) => p.cancel(windows),
            Self::WebAuthn(p) => p.cancel(windows),
        }
    }

    fn accept(
        self,
        windows: &mut WindowController,
        tls: &mut Client,
        reply: &[u8],
    ) -> Option<Active> {
        match self {
            Self::Audio(p) if p.current(windows) => p
                .accept(windows.session(), tls, reply)
                .ok()
                .map(Active::Audio),
            Self::Clipboard(p, revision) if p.current(windows) => p
                .accept(windows.session(), tls, reply, revision)
                .ok()
                .map(Active::Clipboard),
            Self::Input(p) if p.current(windows) => {
                p.accept(windows, tls, reply).ok().map(Active::Input)
            }
            Self::WebAuthn(p) if p.current(windows) => p
                .accept(windows.session(), tls, reply)
                .ok()
                .map(Active::WebAuthn),
            stale => {
                stale.cancel(windows);
                None
            }
        }
    }
}

impl Active {
    fn current(&self, windows: &WindowController) -> bool {
        match self {
            Self::Audio(a) => a.current(windows),
            Self::Clipboard(c) => c.current(windows),
            Self::Input(i) => i.current(windows),
            Self::WebAuthn(w) => w.current(windows),
        }
    }

    fn retire(self, windows: &mut WindowController) {
        match self {
            Self::Audio(a) => a.retire(windows),
            Self::Clipboard(c) => c.retire(windows),
            Self::Input(i) => i.retire(windows),
            Self::WebAuthn(w) => w.retire(windows),
        }
    }
}

/// Outstanding direct shared-folder (`RWBN` kind `11`) or resumed (`RWBN` kind
/// `8`) file transfer negotiation bound to a typed [`files::Negotiation`].
/// Consumed once by [`Channels::finish_direct_file`] /
/// [`Channels::finish_resume_file`] when the matching `Event::Other` reply
/// arrives, yielding a paired [`files::Transfer`] (`tls_paired == true`).
pub struct PendingDirectFile {
    negotiation: files::Negotiation,
    request: files::Request,
    policy_revision: u64,
}

impl PendingDirectFile {
    pub fn into_negotiation(self) -> files::Negotiation {
        self.negotiation
    }

    pub fn request(&self) -> files::Request {
        self.request
    }

    pub fn policy_revision(&self) -> u64 {
        self.policy_revision
    }
}

/// Active paired Work service routes tracked by a client session.
#[derive(Default)]
pub struct ActiveRoutes {
    pub playback: Option<Route>,
    pub microphone: Option<Route>,
    pub clipboard: Option<Route>,
    pub input: Option<Route>,
    pub input_surface: Option<SurfaceKey>,
    pub webauthn: Option<Route>,
}

impl ActiveRoutes {
    pub fn clear(&mut self) {
        self.playback = None;
        self.microphone = None;
        self.clipboard = None;
        self.input = None;
        self.input_surface = None;
        self.webauthn = None;
    }

    pub fn set(&mut self, route: Route, input_surface: Option<SurfaceKey>) {
        match route.service() {
            Service::Playback => self.playback = Some(route),
            Service::Microphone => self.microphone = Some(route),
            Service::Clipboard => self.clipboard = Some(route),
            Service::Input => {
                self.input = Some(route);
                self.input_surface = input_surface;
            }
            Service::WebAuthn => self.webauthn = Some(route),
        }
    }

    pub fn clear_matching(&mut self, route: &Route) {
        let slot = match route.service() {
            Service::Playback => &mut self.playback,
            Service::Microphone => &mut self.microphone,
            Service::Clipboard => &mut self.clipboard,
            Service::Input => {
                if self.input.as_ref() == Some(route) {
                    self.input = None;
                    self.input_surface = None;
                }
                return;
            }
            Service::WebAuthn => &mut self.webauthn,
        };
        if slot.as_ref() == Some(route) {
            *slot = None;
        }
    }
}

pub struct Channels {
    socket: ClientTransport,
    stamp: FrameStamp,
    capabilities: WorkstationCapabilities,
    pending: Option<Pending>,
    copy: Option<ClipboardSend>,
    active: BTreeMap<Service, (Route, Active)>,
}

impl Channels {
    /// Start after the controller has presented its first picture over the
    /// paired connection. This does not grant consent for any service.
    pub fn new(
        mut socket: ClientTransport,
        windows: &WindowController,
        stamp: FrameStamp,
    ) -> Result<Self, Error> {
        let tls = socket.binding()?;
        if tls.generation() != stamp.generation {
            return Err(Error::Stale);
        }
        windows
            .session()
            .pin_controller(stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .map_err(|_| Error::Denied)?;
        Ok(Self {
            socket,
            stamp,
            capabilities: WorkstationCapabilities::default(),
            pending: None,
            copy: None,
            active: BTreeMap::new(),
        })
    }

    /// Attach a live paired [`ClientTransport`] to an admitted Work attachment
    /// before the first frame is presented (for both controllers and viewers).
    /// Service bindings (`begin_audio`, `begin_clipboard`, `begin_input`) still
    /// require presented owner consent on `windows`.
    pub fn attach(
        mut socket: ClientTransport,
        windows: &WindowController,
        stamp: FrameStamp,
    ) -> Result<Self, Error> {
        let tls = socket.binding()?;
        if tls.generation() != stamp.generation {
            return Err(Error::Stale);
        }
        windows
            .session()
            .pin_video_transport(stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .map_err(|_| Error::Denied)?;
        Ok(Self {
            socket,
            stamp,
            capabilities: WorkstationCapabilities::default(),
            pending: None,
            copy: None,
            active: BTreeMap::new(),
        })
    }

    /// Update the host-advertised [`WorkstationCapabilities`] used to gate
    /// additive Work channel operations (`send_wheel`, `send_pen`, direct
    /// downloads). Defaults to all-`false` until populated from host discovery.
    pub fn set_capabilities(&mut self, capabilities: WorkstationCapabilities) {
        self.capabilities = capabilities;
    }

    /// Currently configured host [`WorkstationCapabilities`].
    pub fn capabilities(&self) -> WorkstationCapabilities {
        self.capabilities
    }

    /// Borrow this connection for the existing file or video adapter.
    pub fn transport(&mut self) -> &mut ClientTransport {
        &mut self.socket
    }

    /// A successful write can still be lost before the host processes it.
    /// Only transfer these targets across a verified same-owner reattach.
    pub fn into_unconfirmed_file_cancels(self) -> Vec<[u8; 16]> {
        self.socket.into_unconfirmed_file_cancels()
    }

    pub fn close(&mut self, windows: &mut WindowController) {
        if !self.socket.clipboard_write_pending()
            && let Some((_, Active::Input(input))) = self.active.get_mut(&Service::Input)
            && input.pen_held()
        {
            if let Ok(Some(lift)) = input.release_pen(windows) {
                let _ = self.socket.send(&lift);
            }
            if let Ok(rel) = input.release(windows) {
                let _ = self.socket.send(&rel);
            }
        }
        let id = self.socket.connection_id();
        self.socket.close();
        windows.controller_lost(&id);
        self.pending = None;
        self.copy = None;
        self.active.clear();
    }

    fn checked_io<T>(
        &mut self,
        windows: &mut WindowController,
        result: Result<T, Error>,
    ) -> Result<T, Error> {
        if self.socket.connection_id().strong_count() == 0 {
            self.close(windows);
            return Err(Error::Unavailable);
        }
        result
    }

    fn send(&mut self, windows: &mut WindowController, bytes: &[u8]) -> Result<(), Error> {
        let result = self.socket.send(bytes);
        self.checked_io(windows, result)
    }

    fn check(&mut self, windows: &mut WindowController) -> Result<(), Error> {
        let tls = match self.socket.binding() {
            Ok(tls) => tls,
            Err(_) => {
                self.close(windows);
                return Err(Error::Unavailable);
            }
        };
        if tls.owner_lost() {
            self.close(windows);
            return Err(Error::Stale);
        }
        windows
            .session()
            .pin_video_transport(self.stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .map_err(|_| Error::Stale)
    }

    fn available(&mut self, windows: &mut WindowController, service: Service) -> Result<(), Error> {
        self.check(windows)?;
        if self.socket.clipboard_write_pending()
            || self.pending.is_some()
            || self.socket.awaiting_reply()
            || self.active.contains_key(&service)
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub fn begin_audio(
        &mut self,
        windows: &mut WindowController,
        direction: audio::Direction,
    ) -> Result<(), audio::Error> {
        self.available(
            windows,
            match direction {
                audio::Direction::Playback => Service::Playback,
                audio::Direction::Microphone => Service::Microphone,
            },
        )?;
        let (p, bytes) = audio::Pending::for_windows(windows, self.stamp, direction)?
            .negotiate(windows.session(), self.socket.binding()?)?;
        self.pending = Some(Pending::Audio(p));
        Ok(self.send(windows, &bytes)?)
    }

    pub fn begin_clipboard(
        &mut self,
        windows: &mut WindowController,
        access: clipboard::Access,
        baseline: Revision,
    ) -> Result<(), clipboard::Error> {
        self.clipboard_mode(windows, access, baseline, false)
    }

    /// Request interleaving explicitly. An unavailable mode never falls back
    /// to sending the entire clipboard in one write.
    pub fn begin_interleaved_clipboard(
        &mut self,
        windows: &mut WindowController,
        access: clipboard::Access,
        baseline: Revision,
    ) -> Result<(), clipboard::Error> {
        self.clipboard_mode(windows, access, baseline, true)
    }

    fn clipboard_mode(
        &mut self,
        windows: &mut WindowController,
        access: clipboard::Access,
        baseline: Revision,
        interleaved: bool,
    ) -> Result<(), clipboard::Error> {
        self.available(windows, Service::Clipboard)?;
        let binding = windows
            .begin_clipboard(self.stamp)
            .map_err(|_| Error::Denied)?;
        let (p, bytes) = clipboard::Pending::new(windows.session(), binding, access)?
            .negotiate_mode(windows.session(), self.socket.binding()?, interleaved)?;
        self.pending = Some(Pending::Clipboard(p, baseline));
        Ok(self.send(windows, &bytes)?)
    }

    pub fn begin_input(
        &mut self,
        windows: &mut WindowController,
        surface: SurfaceKey,
    ) -> Result<(), input::Error> {
        self.available(windows, Service::Input)?;
        let (p, bytes) =
            input::Pending::new(windows, surface)?.negotiate(windows, self.socket.binding()?)?;
        self.pending = Some(Pending::Input(p));
        Ok(self.send(windows, &bytes)?)
    }

    /// Negotiate a controller-only `Service::WebAuthn` (`RWWA` v1) channel on
    /// this paired `rubylight-work/1` connection. Viewers are always refused.
    pub fn begin_webauthn(
        &mut self,
        windows: &mut WindowController,
    ) -> Result<(), webauthn::Error> {
        self.available(windows, Service::WebAuthn)?;
        let (p, bytes) = webauthn::Pending::for_windows(windows, self.stamp)?
            .negotiate(windows.session(), self.socket.binding()?)?;
        self.pending = Some(Pending::WebAuthn(p));
        Ok(self.send(windows, &bytes)?)
    }

    fn active(&mut self, route: &Route) -> Result<&mut Active, Error> {
        self.active
            .get_mut(&route.service())
            .filter(|(r, _)| r == route)
            .map(|(_, active)| active)
            .ok_or(Error::Stale)
    }

    fn retire(&mut self, windows: &mut WindowController, route: &Route) -> Result<(), Error> {
        self.active(route)?;
        if route.service() == Service::Clipboard {
            self.copy = None;
        }
        if let Some((_, active)) = self.active.remove(&route.service()) {
            active.retire(windows);
        }
        Ok(())
    }

    pub fn stop(&mut self, windows: &mut WindowController, route: &Route) -> Result<(), Error> {
        self.check(windows)?;
        if route.service() == Service::Input
            && !self.socket.clipboard_write_pending()
            && let Ok(Active::Input(input)) = self.active(route)
            && input.pen_held()
            && let Ok(Some(lift)) = input.release_pen(windows)
        {
            self.send(windows, &lift)?;
        }
        self.retire(windows, route)?;
        let result = self.socket.stop(route);
        self.checked_io(windows, result)
    }

    /// Call immediately when the local platform withdraws access. An
    /// in-flight negotiation is drained by receive before another can start.
    pub fn sync(&mut self, windows: &mut WindowController) -> Result<(), Error> {
        self.check(windows)?;
        if !self.capabilities.pen_input
            && !self.socket.clipboard_write_pending()
            && let Some((_, Active::Input(input))) = self.active.get_mut(&Service::Input)
            && input.pen_held()
            && input.current(windows)
            && let Ok(Some(lift)) = input.release_pen(windows)
        {
            self.send(windows, &lift)?;
        }
        let retired: Vec<_> = self
            .active
            .values()
            .filter(|(_, active)| !active.current(windows))
            .map(|(route, _)| route.clone())
            .collect();
        for route in retired {
            self.stop(windows, &route)?;
        }
        Ok(())
    }

    /// Supply the receiver's clipboard revision and a compare-and-set callback
    /// only when local policy allows a paste. No clipboard access on other records.
    pub fn receive(
        &mut self,
        windows: &mut WindowController,
        expected: Option<Revision>,
        apply: impl FnOnce(Revision, Item) -> Result<Revision, clipboard::Error>,
        wait: bool,
    ) -> Result<Option<Event>, Error> {
        let mut wait = wait;
        loop {
            self.sync(windows)?;
            let result = self.socket.delivery_at(wait, expected);
            let Some(record) = self.checked_io(windows, result)? else {
                return Ok(None);
            };
            // A late playback record is authenticated and discarded without
            // reporting a delivery or draining another queued block. Keep
            // reading already-buffered records without blocking again.
            wait = false;
            let clipboard_expected = record.clipboard;
            let started = record.started;
            let event = match record.data {
                Delivery::Binding(service, reply) => {
                    let pending = self.pending.take().ok_or(Error::Stale)?;
                    if let Some(route) = self.socket.route(service).cloned() {
                        if let Some(active) =
                            pending.accept(windows, self.socket.binding()?, &reply)
                        {
                            self.active.insert(service, (route.clone(), active));
                            Event::Bound(route)
                        } else {
                            // The peer already opened a route. Local consent can
                            // disappear before its authenticated answer arrives.
                            let result = self.socket.stop(&route);
                            self.checked_io(windows, result)?;
                            Event::Stopped(route)
                        }
                    } else {
                        pending.cancel(windows);
                        Event::Refused(service)
                    }
                }
                Delivery::Stopped(route) => {
                    self.retire(windows, &route)?;
                    Event::Stopped(route)
                }
                Delivery::Data(route, record) => {
                    let delivered = match self.active(&route)? {
                        Active::Audio(a) => match a.receive_playback_since(
                            windows.session(),
                            &record,
                            started,
                            Instant::now(),
                        ) {
                            Ok(audio::PlaybackReceipt::Queued) => true,
                            Ok(audio::PlaybackReceipt::Expired) => continue,
                            Err(_) => false,
                        },
                        Active::Clipboard(c) => clipboard_expected.is_some_and(|revision| {
                            c.paste(windows.session(), revision, &record, apply).is_ok()
                        }),
                        Active::Input(_) => false,
                        Active::WebAuthn(w) => w.receive(windows.session(), &record).is_ok(),
                    };
                    if delivered {
                        Event::Received(route)
                    } else {
                        self.stop(windows, &route)?;
                        Event::Stopped(route)
                    }
                }
                Delivery::Superseded => Event::Superseded,
                Delivery::Other(bytes) => Event::Other(bytes),
            };
            return Ok(Some(event));
        }
    }

    pub fn play(
        &mut self,
        windows: &WindowController,
        route: &Route,
        deliver: impl FnOnce(&[i16]) -> Result<(), audio::Error>,
    ) -> Result<(), audio::Error> {
        self.play_with_started(windows, route, |samples, _started| deliver(samples))
    }

    /// Deliver one fresh playback block together with its local first-byte
    /// observation time so callers can propagate freshness to their sink.
    pub fn play_with_started(
        &mut self,
        windows: &WindowController,
        route: &Route,
        deliver: impl FnOnce(&[i16], Instant) -> Result<(), audio::Error>,
    ) -> Result<(), audio::Error> {
        self.socket.check_deadline()?;
        let Active::Audio(audio) = self.active(route)? else {
            return Err(audio::Error::Invalid);
        };
        audio.play_with_started(windows.session(), Instant::now(), deliver)
    }

    pub fn microphone(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        capture: impl FnOnce() -> Result<audio::Block, audio::Error>,
    ) -> Result<(), audio::Error> {
        self.check(windows)?;
        if self.socket.clipboard_write_pending() {
            return Err(audio::Error::Conflict);
        }
        let Active::Audio(audio) = self.active(route)? else {
            return Err(audio::Error::Invalid);
        };
        let record = audio.microphone(windows.session(), capture)?;
        Ok(self.send(windows, &record)?)
    }

    /// Seal one local selection. Each subsequent tick needs the matching
    /// live route and the original local consent to advance this copy.
    pub fn queue_copy(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        revision: Revision,
        format: Format,
        read: impl FnOnce(Revision, Format) -> Result<Item, clipboard::Error>,
    ) -> Result<(), clipboard::Error> {
        self.check(windows)?;
        let ready = self.socket.can_queue_clipboard(route);
        self.checked_io(windows, ready)?;
        let Active::Clipboard(clip) = self.active(route)? else {
            return Err(clipboard::Error::Invalid);
        };
        let record = clip.copy(windows.session(), revision, format, read)?;
        let ticket = self.socket.queue_clipboard(route, record);
        self.copy = Some(self.checked_io(windows, ticket)?);
        Ok(())
    }

    /// True while an earlier copy is still on its way, so a new one has to wait.
    pub fn clipboard_copy_pending(&mut self, route: &Route) -> bool {
        matches!(
            self.socket.can_queue_clipboard(route),
            Err(Error::Conflict)
        )
    }

    pub fn flush_clipboard(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
    ) -> Result<bool, Error> {
        if !route.interleaved() || self.copy.is_none() {
            return Err(Error::Stale);
        }
        self.active(route)?;
        self.sync(windows)?;
        let ticket = self.copy.as_ref().ok_or(Error::Stale)?;
        let result = self.socket.flush_clipboard(route, ticket);
        let done = self.checked_io(windows, result)?;
        if done {
            self.copy = None;
        }
        Ok(done)
    }

    pub fn copy(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        revision: Revision,
        format: Format,
        read: impl FnOnce(Revision, Format) -> Result<Item, clipboard::Error>,
    ) -> Result<(), clipboard::Error> {
        if route.interleaved() {
            return Err(clipboard::Error::Denied);
        }
        self.check(windows)?;
        let Active::Clipboard(clip) = self.active(route)? else {
            return Err(clipboard::Error::Invalid);
        };
        let record = clip.copy(windows.session(), revision, format, read)?;
        Ok(self.send(windows, &record)?)
    }

    pub fn file_offer(
        &mut self,
        windows: &WindowController,
        route: &Route,
        revision: Revision,
    ) -> Result<clipboard::OfferId, clipboard::Error> {
        self.socket.check_deadline()?;
        let Active::Clipboard(clip) = self.active(route)? else {
            return Err(clipboard::Error::Invalid);
        };
        clip.file_offer(windows.session(), revision)
    }

    pub fn dispatch(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        id: InputId,
    ) -> Result<(), input::Error> {
        self.check(windows)?;
        let Active::Input(input) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        let record = input.dispatch(windows, id)?;
        Ok(self.send(windows, &record)?)
    }

    /// Send a native scroll wheel event (`RWIP` v1 kind `7`) over the active
    /// input channel. Refuses cleanly with [`input::Error::Denied`] without
    /// retiring the channel when the host has not advertised `wheel_input`.
    pub fn send_wheel(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        x: u32,
        y: u32,
        dx: i16,
        dy: i16,
    ) -> Result<(), input::Error> {
        self.check(windows)?;
        let Active::Input(_) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        if !self.capabilities.wheel_input {
            return Err(input::Error::Denied);
        }
        let Active::Input(input) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        let record = input.send_wheel(windows, x, y, dx, dy)?;
        Ok(self.send(windows, &record)?)
    }

    /// Send a native stylus/pen event (`RWIP` v1 kind `8`) over the active
    /// input channel. Refuses cleanly with [`input::Error::Denied`] without
    /// retiring the channel when the host has not advertised `pen_input`.
    pub fn send_pen(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        sample: input::PenSample,
    ) -> Result<(), input::Error> {
        self.check(windows)?;
        let Active::Input(_) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        if !self.capabilities.pen_input {
            return Err(input::Error::Denied);
        }
        let Active::Input(input) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        let record = input.send_pen(windows, sample)?;
        Ok(self.send(windows, &record)?)
    }

    /// Emit a clean zero-pressure pen-lift on the active input route if pen
    /// contact is currently held locally. Returns `Ok(true)` if a pen-lift
    /// record was sent, `Ok(false)` if no pen state was held.
    pub fn release_pen(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
    ) -> Result<bool, input::Error> {
        self.check(windows)?;
        let Active::Input(input) = self.active(route)? else {
            return Err(input::Error::Invalid);
        };
        let Some(record) = input.release_pen(windows)? else {
            return Ok(false);
        };
        self.send(windows, &record)?;
        Ok(true)
    }

    /// True if `route` is the currently active `Service::Input` route and
    /// locally tracks a held stylus/pen contact.
    pub fn pen_held(&self, route: &Route) -> bool {
        self.active
            .get(&Service::Input)
            .filter(|(r, _)| r == route)
            .is_some_and(|(_, active)| matches!(active, Active::Input(input) if input.pen_held()))
    }

    fn check_controller(&mut self, windows: &mut WindowController) -> Result<(), Error> {
        self.check(windows)?;
        let tls = self.socket.binding()?;
        windows
            .session()
            .pin_controller(self.stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .map_err(|_| Error::Denied)
    }

    /// Retire an exact paused or active binding. The host checks ownership,
    /// current directional grants and continuity before releasing storage.
    pub fn cancel_file(
        &mut self,
        windows: &mut WindowController,
        transfer: &files::Transfer,
    ) -> Result<(), Error> {
        self.cancel_file_stream(windows, transfer.paired_stream().ok_or(Error::Stale)?)
    }

    /// Releasing storage needs the exact attached controller and TLS pin, but
    /// no presented frame. It can precede the first picture after reattach.
    fn check_file_owner(&mut self, windows: &mut WindowController) -> Result<(), Error> {
        self.check(windows)?;
        if !windows.session().scope().is_some_and(|s| s.owns_input()) {
            return Err(Error::Denied);
        }
        Ok(())
    }

    /// Retire the last authenticated stream of a discarded file. The id
    /// alone grants no access. The host checks ownership and continuity.
    pub fn cancel_file_stream(
        &mut self,
        windows: &mut WindowController,
        stream: [u8; 16],
    ) -> Result<(), Error> {
        if !self.capabilities.file_cancel {
            return Err(Error::Denied);
        }
        self.check_file_owner(windows)?;
        let result = self.socket.cancel_file(stream);
        self.checked_io(windows, result)
    }

    /// A locally cancelled file may still receive a successful bind reply.
    /// Consume that reply and release the new pin before advancing the queue.
    pub fn cancel_pending_file(
        &mut self,
        windows: &mut WindowController,
        negotiation: files::Negotiation,
        reply: &[u8],
    ) -> Result<(), Error> {
        if !self.capabilities.file_cancel {
            return Err(Error::Denied);
        }
        self.check_file_owner(windows)?;
        let stream = match negotiation.cancelled_stream(self.socket.binding()?, reply) {
            Ok(Some(stream)) => stream,
            Ok(None) => return Ok(()),
            Err(error) => {
                self.close(windows);
                return Err(error);
            }
        };
        let result = self.socket.cancel_file(stream);
        self.checked_io(windows, result)
    }

    /// Start a direct shared-folder `RWFT` file transfer without a prior
    /// clipboard offer using `RWBN` kind `11` (`DIRECT_FILE_KIND`), committing
    /// `(share_id, source_id, version, destination_id, size, sha256, direction,
    /// policy_revision, offset == 0, challenge)` through the typed
    /// [`files::Pending`] / [`files::Negotiation`] state machine so accepted
    /// transfers record `tls_paired = true` and support `RWBN` kind `8` resume.
    ///
    /// Controller-only; refuses downloads when the host has not advertised
    /// `files_download`. Consume the host's `Event::Other(reply)` via
    /// [`Self::finish_direct_file`].
    pub fn begin_direct_file(
        &mut self,
        windows: &mut WindowController,
        pending: files::Pending,
        policy_revision: u64,
    ) -> Result<PendingDirectFile, files::Error> {
        self.check_controller(windows)?;
        if self.socket.clipboard_write_pending()
            || self.pending.is_some()
            || self.socket.awaiting_reply()
        {
            return Err(files::Error::Conflict);
        }
        let request = pending.request();
        if request.file.direction == files::Direction::Download && !self.capabilities.files_download
        {
            return Err(files::Error::Denied);
        }
        let (negotiation, bytes) =
            pending.negotiate_direct(windows.session(), self.socket.binding()?, policy_revision)?;
        self.send(windows, &bytes)?;
        Ok(PendingDirectFile {
            negotiation,
            request,
            policy_revision,
        })
    }

    /// Complete a [`PendingDirectFile`] negotiation with the authenticated
    /// `Event::Other(reply)` bytes received from the host, returning a live
    /// paired [`files::Transfer`] (`tls_paired = true`) ready for `RWFT`
    /// traffic and subsequent `RWBN` kind `8` resume.
    pub fn finish_direct_file(
        &mut self,
        windows: &mut WindowController,
        pending: PendingDirectFile,
        reply: &[u8],
    ) -> Result<files::Transfer, files::Error> {
        self.finish_file(windows, pending.negotiation, reply)
    }

    /// Complete a clipboard offer with the same local publication and
    /// cancellation guarantees as a direct or resumed transfer.
    pub fn finish_clipboard_file(
        &mut self,
        windows: &mut WindowController,
        negotiation: files::Negotiation,
        reply: &[u8],
    ) -> Result<files::Transfer, files::Error> {
        self.finish_file(windows, negotiation, reply)
    }

    fn finish_file(
        &mut self,
        windows: &mut WindowController,
        negotiation: files::Negotiation,
        reply: &[u8],
    ) -> Result<files::Transfer, files::Error> {
        if let Err(error) = self.check_file_owner(windows) {
            self.close(windows);
            return Err(error.into());
        }
        let (pending, invitation) = match negotiation.authenticate(self.socket.binding()?, reply) {
            Ok(bound) => bound,
            Err(Error::Denied) => return Err(files::Error::Denied),
            Err(error) => {
                self.close(windows);
                return Err(error.into());
            }
        };
        let stream = invitation.stream_id();
        // The host can have approved the request while local staging, consent
        // or the presented frame changed. Never install a stale channel.
        let installed =
            pending.install_paired(windows.session(), self.socket.binding()?, invitation);
        if installed.is_err() && self.cancel_file_stream(windows, stream).is_err() {
            self.close(windows);
        }
        installed
    }

    /// Resume a previously paired [`files::Transfer`] (started via clipboard
    /// kind `7` or direct kind `11`) over `RWBN` kind `8` on a fresh controller
    /// attachment. Consume the host's `Event::Other(reply)` via
    /// [`Self::finish_resume_file`].
    pub fn begin_resume_file(
        &mut self,
        windows: &mut WindowController,
        pending: files::Pending,
    ) -> Result<PendingDirectFile, files::Error> {
        self.check_controller(windows)?;
        if self.socket.clipboard_write_pending()
            || self.pending.is_some()
            || self.socket.awaiting_reply()
        {
            return Err(files::Error::Conflict);
        }
        if !pending.is_resume() {
            return Err(files::Error::Invalid);
        }
        let request = pending.request();
        if request.file.direction == files::Direction::Download && !self.capabilities.files_download
        {
            return Err(files::Error::Denied);
        }
        let (negotiation, bytes) = pending.negotiate(windows.session(), self.socket.binding()?)?;
        self.send(windows, &bytes)?;
        Ok(PendingDirectFile {
            negotiation,
            request,
            policy_revision: 0,
        })
    }

    /// Complete a resumed file transfer (`RWBN` kind `8`) negotiation with the
    /// authenticated `Event::Other(reply)` bytes received from the host.
    pub fn finish_resume_file(
        &mut self,
        windows: &mut WindowController,
        pending: PendingDirectFile,
        reply: &[u8],
    ) -> Result<files::Transfer, files::Error> {
        self.finish_file(windows, pending.negotiation, reply)
    }

    /// Pop the next authenticated incoming host `RWWA` record for this route.
    pub fn take_webauthn(
        &mut self,
        windows: &WindowController,
        route: &Route,
    ) -> Result<Option<webauthn::Record>, webauthn::Error> {
        self.socket.check_deadline()?;
        let Active::WebAuthn(wa) = self.active(route)? else {
            return Err(webauthn::Error::Invalid);
        };
        wa.take_record(windows.session())
    }

    /// Seal and send a signed WebAuthn response (or HRESULT error) over `RWWA`.
    pub fn send_webauthn_response(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        ceremony_id: [u8; 16],
        status: u32,
        cbor: &[u8],
    ) -> Result<(), webauthn::Error> {
        self.check(windows)?;
        let Active::WebAuthn(wa) = self.active(route)? else {
            return Err(webauthn::Error::Invalid);
        };
        let record = wa.seal_response(windows.session(), ceremony_id, status, cbor)?;
        Ok(self.send(windows, &record)?)
    }

    /// Seal and send an explicit WebAuthn cancellation over `RWWA`.
    pub fn send_webauthn_cancel(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        ceremony_id: [u8; 16],
        reason: webauthn::CancelReason,
    ) -> Result<(), webauthn::Error> {
        self.check(windows)?;
        let Active::WebAuthn(wa) = self.active(route)? else {
            return Err(webauthn::Error::Invalid);
        };
        let record = wa.seal_cancel(windows.session(), ceremony_id, reason)?;
        Ok(self.send(windows, &record)?)
    }

    /// Seal and send a WebAuthn version negotiation record over `RWWA`.
    pub fn send_webauthn_version(
        &mut self,
        windows: &mut WindowController,
        route: &Route,
        api_version: u32,
    ) -> Result<(), webauthn::Error> {
        self.check(windows)?;
        let Active::WebAuthn(wa) = self.active(route)? else {
            return Err(webauthn::Error::Invalid);
        };
        let record = wa.seal_version(windows.session(), api_version)?;
        Ok(self.send(windows, &record)?)
    }
}

/// Loopback-only (`127.0.0.1`) mutual-TLS 1.3 `rubylight-work/1` server fixture
/// for cross-crate client integration tests (`nightjar-core`, `nightjar-desktop`,
/// `nightjar-android`). Never binds outside `127.0.0.1`.
#[doc(hidden)]
pub mod loopback {
    use super::*;
    use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
    use rustls::{DistinguishedName, ServerConfig, ServerConnection};
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};

    #[derive(Debug)]
    struct PinnedClientVerifier {
        pinned_der: Vec<u8>,
        provider: Arc<rustls::crypto::CryptoProvider>,
    }

    impl ClientCertVerifier for PinnedClientVerifier {
        fn root_hint_subjects(&self) -> &[DistinguishedName] {
            &[]
        }

        fn verify_client_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _now: UnixTime,
        ) -> Result<ClientCertVerified, rustls::Error> {
            if end_entity.as_ref() == self.pinned_der.as_slice() {
                Ok(ClientCertVerified::assertion())
            } else {
                Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::ApplicationVerificationFailure,
                ))
            }
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            Err(rustls::Error::General(
                "Work loopback server requires TLS 1.3".into(),
            ))
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &self.provider.signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.provider
                .signature_verification_algorithms
                .supported_schemes()
        }

        fn client_auth_mandatory(&self) -> bool {
            true
        }
    }

    /// Loopback (`127.0.0.1:0`) TLS 1.3 Work server listener for integration tests.
    pub struct LoopbackWorkServer {
        listener: TcpListener,
        config: Arc<ServerConfig>,
        pinned_client_der: Vec<u8>,
    }

    impl LoopbackWorkServer {
        pub fn bind(
            server_identity: &ClientIdentity,
            pinned_client_der: Vec<u8>,
            alpn_protocols: Vec<Vec<u8>>,
        ) -> Result<Self, String> {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let verifier = PinnedClientVerifier {
                pinned_der: pinned_client_der.clone(),
                provider: Arc::clone(&provider),
            };
            let mut config = ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|e| format!("server TLS 1.3 config failed: {e}"))?
                .with_client_cert_verifier(Arc::new(verifier))
                .with_single_cert(
                    vec![CertificateDer::from(
                        server_identity.certificate_der().to_vec(),
                    )],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                        server_identity.private_key_pkcs8().to_vec(),
                    )),
                )
                .map_err(|e| format!("server cert config failed: {e}"))?;
            config.alpn_protocols = alpn_protocols;
            let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
                .map_err(|e| format!("loopback bind failed: {e}"))?;
            Ok(Self {
                listener,
                config: Arc::new(config),
                pinned_client_der,
            })
        }

        pub fn port(&self) -> u16 {
            self.listener.local_addr().expect("local addr").port()
        }

        /// Accepts one client connection, completes the TLS 1.3 handshake, and
        /// binds a [`ServerTransport`] for `(token, generation)`.
        pub fn accept_transport(
            self,
            token: &str,
            generation: u64,
            timeout: Duration,
        ) -> Result<ServerTransport, String> {
            let (mut tcp, _) = self
                .listener
                .accept()
                .map_err(|e| format!("accept failed: {e}"))?;
            tcp.set_nodelay(true)
                .map_err(|e| format!("nodelay failed: {e}"))?;
            let mut conn = ServerConnection::new(self.config)
                .map_err(|e| format!("server conn failed: {e}"))?;
            let deadline = Instant::now() + timeout;
            while conn.is_handshaking() || conn.wants_write() {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .filter(|d| !d.is_zero())
                    .ok_or_else(|| "server handshake timed out".to_owned())?;
                let _ = tcp.set_read_timeout(Some(remaining));
                let _ = tcp.set_write_timeout(Some(remaining));
                match conn.complete_io(&mut tcp) {
                    Ok((0, 0)) => return Err("server handshake EOF".to_owned()),
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("server handshake failed: {e}")),
                }
            }
            let stream = StreamOwned::new(conn, tcp);
            ServerTransport::new(stream, &self.pinned_client_der, token, generation, timeout)
                .map_err(|e| format!("ServerTransport::new failed: {e:?}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::loopback::LoopbackWorkServer;
    use super::*;
    use crate::work_consent::fixtures::{attach_windows, attached_windows, show_window};
    use nightjar_policy::workstation::{
        Phase,
        windows::{
            Incarnation, Rect, Surface, SurfaceFrame, SurfaceKind, SurfaceSnapshot, WindowId,
        },
    };
    use rubylight_wire::work_bind::transport::Delivery as ServerDelivery;

    fn attached_controller(
        generation: u64,
        role: Role,
        present: bool,
    ) -> (WindowController, FrameStamp) {
        let (mut windows, stamp) = attached_windows(1, role, generation);
        if present {
            show_window(&mut windows, stamp, 10, 1);
        }
        (windows, stamp)
    }

    #[test]
    fn loopback_mtls13_handshake_binds_transports_and_runs_controller_lost_on_close() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token = "secret_loopback_work_token_1";
        let generation = 42;

        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();

        let server_token = token.to_owned();
        let server_thread = std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(&server_token, generation, Duration::from_secs(5))
                .expect("server mTLS 1.3 handshake + ServerTransport bind");
            assert!(transport.matches(&server_token, generation));

            // Receive one input binding request from the client and accept it.
            let delivery = transport.delivery(true).unwrap().expect("bind delivery");
            assert!(matches!(
                delivery,
                ServerDelivery::Binding(Service::Input, _)
            ));
            let mut host_input = transport
                .respond(
                    |srv, raw, send| -> Result<rubylight_wire::work_input::Channel, Error> {
                        let verified = srv.receive(&server_token, generation, raw)?;
                        let (channel, reply) = verified.input([0xAB; 16])?;
                        if !send(&reply) {
                            return Err(Error::Unavailable);
                        }
                        Ok(channel)
                    },
                )
                .expect("server responds to input bind");

            // Receive one key-down record over the live TLS 1.3 channel.
            let data_delivery = transport.delivery(true).unwrap().expect("input data");
            let ServerDelivery::Data(_, bytes) = data_delivery else {
                panic!("expected input data record");
            };
            let (pic, event) = host_input.open(&bytes).unwrap();
            assert_eq!(pic, 1);
            assert!(
                event
                    == rubylight_wire::work_input::Event::Key {
                        code: 0x04,
                        down: true,
                    }
            );

            // Close server side to trigger client disconnect & controller_lost.
            transport.close();
        });

        let (mut windows, stamp) = attached_controller(generation, Role::Control, true);
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );

        let mut channels = connect(&config, &windows, stamp).expect("client connect");
        let focused = windows.focused().unwrap();
        channels.begin_input(&mut windows, focused).unwrap();
        let bound = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("input bound event");
        let Event::Bound(route) = bound else {
            panic!("expected Bound(Input) event");
        };
        assert_eq!(route.service(), Service::Input);

        // Send a real key event over the bound TLS 1.3 route.
        let key_id = windows.queue_key(0x04, true).unwrap();
        channels.dispatch(&mut windows, &route, key_id).unwrap();
        assert_eq!(windows.held_inputs().len(), 1);

        server_thread.join().unwrap();

        // Observing socket close triggers Channels::close -> WindowController::controller_lost.
        let err = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .err();
        assert_eq!(err, Some(Error::Unavailable));
        assert_eq!(windows.session().phase(), Phase::Detached);
        assert!(windows.held_inputs().is_empty());
    }

    #[test]
    fn loopback_rejects_wrong_server_certificate_pin_mismatch() {
        let server_id = crate::http::identity::tests::fixture_host();
        let wrong_pinned_id = crate::http::identity::tests::fixture_other();
        let client_id = crate::http::identity::tests::fixture();
        let token = "secret_pin_mismatch_token";

        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();

        let server_thread = std::thread::spawn(move || {
            let _ = server.accept_transport(token, 7, Duration::from_secs(3));
        });

        let (windows, stamp) = attached_controller(7, Role::Control, false);
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            wrong_pinned_id.certificate_der().to_vec(),
            client_id,
            token,
            7,
            Role::Control,
        );
        let err = connect(&config, &windows, stamp)
            .err()
            .expect("pin mismatch");
        assert!(
            matches!(err, ConnectError::CertificateMismatch),
            "expected CertificateMismatch, got {err:?}"
        );
        assert!(!format!("{err:?}").contains(token));
        assert!(!err.to_string().contains(token));

        server_thread.join().unwrap();
    }

    #[test]
    fn loopback_rejects_missing_and_wrong_alpn() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token = "secret_alpn_token";

        for server_alpns in [vec![], vec![b"h2".to_vec()]] {
            let server = LoopbackWorkServer::bind(
                &server_id,
                client_id.certificate_der().to_vec(),
                server_alpns,
            )
            .unwrap();
            let port = server.port();
            let server_thread = std::thread::spawn(move || {
                let _ = server.accept_transport(token, 9, Duration::from_secs(3));
            });

            let (windows, stamp) = attached_controller(9, Role::Control, false);
            let config = WorkTlsConfig::new(
                "127.0.0.1",
                port,
                server_id.certificate_der().to_vec(),
                client_id.clone(),
                token,
                9,
                Role::Control,
            );
            let err = connect(&config, &windows, stamp)
                .err()
                .expect("alpn mismatch");
            assert!(
                matches!(err, ConnectError::AlpnMismatch),
                "expected AlpnMismatch, got {err:?}"
            );
            assert!(!format!("{err:?}").contains(token));
            assert!(!err.to_string().contains(token));

            server_thread.join().unwrap();
        }
    }

    #[test]
    fn config_debug_and_validation_errors_never_leak_attachment_token() {
        let client_id = crate::http::identity::tests::fixture();
        let secret = "super_secret_attachment_tok_9876";
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            47991,
            client_id.certificate_der().to_vec(),
            client_id.clone(),
            secret,
            1,
            Role::Control,
        );
        assert!(!format!("{config:?}").contains(secret));

        let bad_token = format!("{secret}!invalid");
        let bad_cfg = WorkTlsConfig::new(
            "127.0.0.1",
            47991,
            client_id.certificate_der().to_vec(),
            client_id,
            &bad_token,
            1,
            Role::Control,
        );
        let err = connect_transport(&bad_cfg).err().expect("invalid token");
        assert!(matches!(err, ConnectError::InvalidConfig(_)));
        assert!(!format!("{err:?}").contains(secret));
        assert!(!err.to_string().contains(secret));
    }

    #[test]
    fn loopback_webauthn_bind_request_response_cancel_and_stop() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token = "work_webauthn_loopback_tok_1";
        let generation = 19u64;
        let ceremony_id = [0x6b; 16];

        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();

        let server_thread = std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(token, generation, Duration::from_secs(5))
                .expect("server accept");
            let delivery = transport.delivery(true).unwrap().expect("binding request");
            assert!(matches!(
                delivery,
                ServerDelivery::Binding(Service::WebAuthn, _)
            ));
            let mut host_channel = transport
                .respond(|server_bind, req_bytes, send| -> Result<_, Error> {
                    let verified = server_bind.receive(token, generation, req_bytes)?;
                    let (ch, reply) = verified.webauthn([0x4d; 16])?;
                    assert!(send(&reply));
                    Ok(ch)
                })
                .expect("respond webauthn");

            // Host sends an RWWA Request to Nightjar.
            let req = webauthn::Record::request(ceremony_id, "github.com", 30_000, &[0xa1, 0x05])
                .unwrap();
            let wire_req = host_channel.seal(&req).unwrap();
            transport.send(&wire_req).unwrap();

            // Host receives signed RWWA Response from Nightjar.
            let data = transport.delivery(true).unwrap().expect("response data");
            let ServerDelivery::Data(route, bytes) = data else {
                panic!("expected Data(WebAuthn)");
            };
            assert_eq!(route.service(), Service::WebAuthn);
            let opened = host_channel.open(&bytes).unwrap();
            assert_eq!(
                opened,
                webauthn::Record::response(ceremony_id, 0, &[0xa2, 0x09]).unwrap()
            );

            // Host receives RWWA Cancel from Nightjar.
            let cancel_data = transport.delivery(true).unwrap().expect("cancel data");
            let ServerDelivery::Data(_, cancel_bytes) = cancel_data else {
                panic!("expected Cancel Data(WebAuthn)");
            };
            assert_eq!(
                host_channel.open(&cancel_bytes).unwrap(),
                webauthn::Record::cancel(ceremony_id, webauthn::CancelReason::UserCancelled)
                    .unwrap()
            );

            // Host observes RWST stop cleanly.
            let stopped = transport.delivery(true).unwrap().expect("stop");
            assert!(matches!(
                stopped,
                ServerDelivery::Stopped(r) if r.service() == Service::WebAuthn
            ));
        });

        let (mut windows, stamp) = attached_controller(generation, Role::Control, true);
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );
        let mut channels = connect(&config, &windows, stamp).expect("connect");
        channels.begin_webauthn(&mut windows).unwrap();
        let Event::Bound(route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("bound")
        else {
            panic!("expected Bound(WebAuthn)");
        };
        assert_eq!(route.service(), Service::WebAuthn);

        // Receive incoming Request from host.
        let Event::Received(recv_route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("received")
        else {
            panic!("expected Received(WebAuthn)");
        };
        assert!(recv_route == route);
        let record = channels
            .take_webauthn(&windows, &route)
            .unwrap()
            .expect("queued request");
        assert_eq!(
            record,
            webauthn::Record::request(ceremony_id, "github.com", 30_000, &[0xa1, 0x05]).unwrap()
        );

        // Send Response, Cancel, then Stop cleanly.
        channels
            .send_webauthn_response(&mut windows, &route, ceremony_id, 0, &[0xa2, 0x09])
            .unwrap();
        channels
            .send_webauthn_cancel(
                &mut windows,
                &route,
                ceremony_id,
                webauthn::CancelReason::UserCancelled,
            )
            .unwrap();
        channels.stop(&mut windows, &route).unwrap();

        server_thread.join().unwrap();
    }

    #[test]
    fn loopback_channels_wheel_and_pen_gate_capabilities_and_emit_pen_lift_on_focus_loss() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token = "work_wheel_pen_loopback_tok_1";
        let generation = 23u64;

        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();

        let server_thread = std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(token, generation, Duration::from_secs(5))
                .expect("server accept");
            let delivery = transport.delivery(true).unwrap().expect("input bind");
            assert!(matches!(
                delivery,
                ServerDelivery::Binding(Service::Input, _)
            ));
            let mut host_input = transport
                .respond(|srv, raw, send| -> Result<_, Error> {
                    let verified = srv.receive(token, generation, raw)?;
                    let (ch, reply) = verified.input([0x55; 16])?;
                    assert!(send(&reply));
                    Ok(ch)
                })
                .expect("accept input bind");

            let mut received_events = Vec::new();
            for _ in 0..4 {
                let ServerDelivery::Data(_, bytes) =
                    transport.delivery(true).unwrap().expect("input data")
                else {
                    panic!("expected input data record");
                };
                let (_pic, ev) = host_input.open(&bytes).unwrap();
                received_events.push(ev);
            }
            // Expected sequence: Key(down), Wheel, Pen(tip down), automatic Pen(lift) on focus loss!
            assert!(
                received_events[0]
                    == rubylight_wire::work_input::Event::Key {
                        code: 0x04,
                        down: true,
                    }
            );
            assert!(
                received_events[1]
                    == rubylight_wire::work_input::Event::Wheel {
                        x: 200,
                        y: 150,
                        dx: -30,
                        dy: 120,
                    }
            );
            assert!(
                received_events[2]
                    == rubylight_wire::work_input::Event::Pen {
                        x: 300,
                        y: 250,
                        pressure: 640,
                        tilt_x: 10,
                        tilt_y: -12,
                        buttons: input::PEN_BUTTON_TIP,
                        flags: input::PEN_FLAG_IN_RANGE,
                    }
            );
            assert!(
                received_events[3]
                    == rubylight_wire::work_input::Event::Pen {
                        x: 300,
                        y: 250,
                        pressure: 0,
                        tilt_x: 0,
                        tilt_y: 0,
                        buttons: 0,
                        flags: 0,
                    }
            );

            // Followed cleanly by RWST stop triggered by Channels::sync after focus change.
            let stop = transport.delivery(true).unwrap().expect("stop");
            assert!(matches!(
                stop,
                ServerDelivery::Stopped(r) if r.service() == Service::Input
            ));
        });

        let (mut windows, stamp) = attached_controller(generation, Role::Control, false);
        let win_a = SurfaceKey::new(WindowId::new(10), Incarnation::new(1));
        let win_b = SurfaceKey::new(WindowId::new(11), Incarnation::new(1));
        windows
            .apply_snapshot(SurfaceSnapshot {
                stamp,
                revision: 1,
                surfaces: vec![
                    Surface {
                        key: win_a,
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
                    },
                    Surface {
                        key: win_b,
                        kind: SurfaceKind::Application,
                        parent: None,
                        modal: false,
                        bounds: Rect {
                            x: 100,
                            y: 100,
                            width: 1280,
                            height: 720,
                        },
                        scale_pct: 100,
                    },
                ],
                focused: Some(win_a),
            })
            .unwrap();
        windows
            .accept_surface_frame(SurfaceFrame {
                stamp,
                snapshot_revision: 1,
                surface: win_a,
                revision: 1,
            })
            .unwrap();

        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );
        let mut channels = connect(&config, &windows, stamp).expect("connect");
        channels.begin_input(&mut windows, win_a).unwrap();
        let Event::Bound(route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("bound")
        else {
            panic!("expected Bound(Input)");
        };

        let sample = input::PenSample {
            x: 300,
            y: 250,
            pressure: 640,
            tilt_x: 10,
            tilt_y: -12,
            buttons: input::PEN_BUTTON_TIP,
            flags: input::PEN_FLAG_IN_RANGE,
        };

        // Unsupported host (default capabilities): wheel & pen are refused WITHOUT retiring channel!
        assert_eq!(
            channels.send_wheel(&mut windows, &route, 200, 150, -30, 120),
            Err(input::Error::Denied)
        );
        assert_eq!(
            channels.send_pen(&mut windows, &route, sample),
            Err(input::Error::Denied)
        );
        assert!(!channels.pen_held(&route));

        // Channel is still alive: keyboard dispatch works!
        let key_id = windows.queue_key(0x04, true).unwrap();
        channels.dispatch(&mut windows, &route, key_id).unwrap();

        // Enable negotiated host capabilities and send wheel + pen.
        channels.set_capabilities(WorkstationCapabilities {
            wheel_input: true,
            pen_input: true,
            ..Default::default()
        });
        channels
            .send_wheel(&mut windows, &route, 200, 150, -30, 120)
            .unwrap();
        channels.send_pen(&mut windows, &route, sample).unwrap();
        assert!(channels.pen_held(&route));

        // Focus shifts to win_b -> sync() automatically sends clean pen-lift + RWST stop!
        windows.focus_surface(win_b).unwrap();
        channels.sync(&mut windows).unwrap();
        assert!(!channels.pen_held(&route));

        server_thread.join().unwrap();
    }

    #[test]
    fn loopback_channels_close_emits_pen_lift_and_release_when_pen_held() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token = "work_pen_teardown_tok_1";
        let generation = 25u64;

        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();

        let server_thread = std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(token, generation, Duration::from_secs(5))
                .expect("server accept");
            let _ = transport.delivery(true).unwrap().expect("bind");
            let mut host_input = transport
                .respond(|srv, raw, send| -> Result<_, Error> {
                    let verified = srv.receive(token, generation, raw)?;
                    let (ch, reply) = verified.input([0x66; 16])?;
                    assert!(send(&reply));
                    Ok(ch)
                })
                .expect("accept input");

            let mut events = Vec::new();
            for _ in 0..3 {
                let ServerDelivery::Data(_, bytes) =
                    transport.delivery(true).unwrap().expect("input data")
                else {
                    panic!("expected input data");
                };
                events.push(host_input.open(&bytes).unwrap().1);
            }
            assert!(matches!(
                events[0],
                rubylight_wire::work_input::Event::Pen { buttons, .. } if buttons == input::PEN_BUTTON_TIP
            ));
            assert!(
                events[1]
                    == rubylight_wire::work_input::Event::Pen {
                        x: 150,
                        y: 160,
                        pressure: 0,
                        tilt_x: 0,
                        tilt_y: 0,
                        buttons: 0,
                        flags: 0,
                    }
            );
            assert!(events[2] == rubylight_wire::work_input::Event::Release);
        });

        let (mut windows, stamp) = attached_controller(generation, Role::Control, true);
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );
        let mut channels = connect(&config, &windows, stamp).expect("connect");
        channels.set_capabilities(WorkstationCapabilities {
            pen_input: true,
            ..Default::default()
        });
        let focused = windows.focused().unwrap();
        channels.begin_input(&mut windows, focused).unwrap();
        let Event::Bound(route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("bound")
        else {
            panic!("expected Bound");
        };

        channels
            .send_pen(
                &mut windows,
                &route,
                input::PenSample {
                    x: 150,
                    y: 160,
                    pressure: 500,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: input::PEN_BUTTON_TIP,
                    flags: input::PEN_FLAG_IN_RANGE,
                },
            )
            .unwrap();
        assert!(channels.pen_held(&route));

        // Closing Channels while pen is held flushes clean pen-lift + Release before TCP teardown.
        channels.close(&mut windows);
        server_thread.join().unwrap();
    }

    #[test]
    fn only_a_pinned_controller_can_cancel_a_paused_file_before_its_first_frame() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        for role in [Role::Control, Role::Viewer] {
            let server = LoopbackWorkServer::bind(
                &server_id,
                client_id.certificate_der().to_vec(),
                vec![ALPN.to_vec()],
            )
            .unwrap();
            let token = "work_resume_before_first_frame";
            let generation = 51;
            let port = server.port();
            let peer = std::thread::spawn(move || {
                let mut socket = server
                    .accept_transport(token, generation, Duration::from_secs(5))
                    .unwrap();
                if role == Role::Viewer {
                    assert!(socket.receive().is_err(), "viewer sent a record");
                    return;
                }
                let cancel = socket.receive().unwrap();
                socket
                    .handle_file_cancel(&cancel, |stream| {
                        assert_eq!(stream, [9; 16]);
                        Ok(())
                    })
                    .unwrap();
            });
            let config = WorkTlsConfig::new(
                "127.0.0.1",
                port,
                server_id.certificate_der().to_vec(),
                client_id.clone(),
                token,
                generation,
                role,
            );
            let (mut windows, stamp) = attached_controller(generation, role, false);
            let mut channels = connect(&config, &windows, stamp).unwrap();
            assert!(channels.cancel_file_stream(&mut windows, [9; 16]).is_err());
            channels.set_capabilities(WorkstationCapabilities {
                file_cancel: true,
                ..Default::default()
            });
            assert!(channels.check_controller(&mut windows).is_err());
            let result = channels.cancel_file_stream(&mut windows, [9; 16]);
            if role == Role::Control {
                result.unwrap();
                assert!(matches!(
                    channels
                        .receive(&mut windows, None, |rev, _| Ok(rev), true)
                        .unwrap(),
                    Some(Event::Superseded)
                ));
            } else {
                assert_eq!(result, Err(Error::Denied));
            }
            channels.close(&mut windows);
            assert!(channels.into_unconfirmed_file_cancels().is_empty());
            peer.join().unwrap();
        }
    }

    #[test]
    fn cancellation_during_binding_and_after_acceptance_keeps_other_channels_live() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let token = "work_file_cancel_test";
        let generation = 31;
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            server.port(),
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );
        let file = files::File {
            direction: files::Direction::Download,
            share: 7,
            source: 3,
            version: 1,
            destination: 12,
            size: 5,
            sha256: [0x11; 32],
        };
        let peer = std::thread::spawn(move || {
            let mut socket = server
                .accept_transport(token, generation, Duration::from_secs(5))
                .unwrap();
            for id in [[1; 16], [2; 16], [3; 16]] {
                let request = socket.receive().unwrap();
                assert_eq!(&request[..4], b"RWBN");
                let mut channel = socket
                    .respond(|srv, raw, send| -> Result<_, Error> {
                        let (_, channel, reply) = srv
                            .receive(token, generation, raw)?
                            .direct_file(id, file, 1)?;
                        assert!(send(&reply));
                        Ok(channel)
                    })
                    .unwrap();
                socket
                    .send(
                        &channel
                            .seal(&files::Record::data(0, b"hello").unwrap())
                            .unwrap(),
                    )
                    .unwrap();
                let cancel = socket.receive().unwrap();
                socket
                    .handle_file_cancel(&cancel, |stream| {
                        assert_eq!(stream, id);
                        Ok(())
                    })
                    .unwrap();
            }
        });
        let (mut windows, stamp) = attached_controller(generation, Role::Control, true);
        let mut channels = connect(&config, &windows, stamp).unwrap();
        channels.set_capabilities(WorkstationCapabilities {
            files_download: true,
            file_cancel: true,
            ..Default::default()
        });
        for case in ["cancel_pending", "staging_changed", "cancel_active"] {
            let path = std::env::temp_dir().join(format!(
                "nightjar-cancel-{}-{case}.part",
                std::process::id()
            ));
            let handle = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let observer = handle.try_clone().unwrap();
            let local = files::Pending::new(windows.session(), stamp, file, handle).unwrap();
            let request = channels.begin_direct_file(&mut windows, local, 1).unwrap();
            let Some(Event::Other(reply)) = channels
                .receive(&mut windows, None, |rev, _| Ok(rev), true)
                .unwrap()
            else {
                panic!("expected bind reply")
            };
            if case == "cancel_pending" {
                // A cancelled negotiation must neither install a channel nor
                // inspect the staging file after local ownership is withdrawn.
                observer.set_len(1).unwrap();
                channels
                    .cancel_pending_file(&mut windows, request.into_negotiation(), &reply)
                    .unwrap();
            } else if case == "staging_changed" {
                // The authenticated acceptance still allocated a host job.
                // Refuse the changed file and automatically release that job.
                observer.set_len(1).unwrap();
                assert!(matches!(
                    channels.finish_direct_file(&mut windows, request, &reply),
                    Err(files::Error::Conflict)
                ));
            } else {
                let transfer = channels
                    .finish_direct_file(&mut windows, request, &reply)
                    .unwrap();
                channels.cancel_file(&mut windows, &transfer).unwrap();
            }
            for _ in 0..2 {
                assert!(matches!(
                    channels
                        .receive(&mut windows, None, |rev, _| Ok(rev), true)
                        .unwrap(),
                    Some(Event::Superseded)
                ));
            }
            assert_eq!(
                observer.metadata().unwrap().len(),
                u64::from(case != "cancel_active")
            );
            drop(observer);
            std::fs::remove_file(path).unwrap();
        }
        peer.join().unwrap();
    }

    #[test]
    fn loopback_channels_direct_file_kind_11_binds_policy_revision_and_supports_kind_8_resume() {
        use ring::digest::{SHA256, digest};
        use rubylight_wire::work_files::Record as WireFileRecord;
        use std::io::{Read, Seek};

        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let token1 = "work_direct_file_tok_1";
        let token2 = "work_direct_file_tok_2";
        let generation1 = 31u64;
        let generation2 = 32u64;
        let policy_revision = 7u64;
        let payload: Vec<u8> = (0..(files::MAX_CHUNK + 20))
            .map(|i| (i % 251) as u8)
            .collect();
        let half = files::MAX_CHUNK;
        let sha_bytes: [u8; 32] = digest(&SHA256, &payload).as_ref().try_into().unwrap();
        let file = files::File {
            direction: files::Direction::Download,
            share: 3,
            source: 11,
            version: 2,
            destination: 19,
            size: payload.len() as u64,
            sha256: sha_bytes,
        };

        let server1 = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port1 = server1.port();
        let server2 = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port2 = server2.port();

        let server_payload = payload.clone();
        let server_thread = std::thread::spawn(move || {
            // Connection 1: RWBN kind 11 start, send partial chunk + verify Ack, refuse stale policy_revision.
            let mut t1 = server1
                .accept_transport(token1, generation1, Duration::from_secs(5))
                .expect("server accept 1");
            let ServerDelivery::Other(raw1) = t1.delivery(true).unwrap().expect("df 1") else {
                panic!("expected Delivery::Other for RWBN kind 11");
            };
            assert_eq!(raw1[5], rubylight_wire::work_bind::DIRECT_FILE_KIND);
            let mut host_ch1 = t1
                .respond(|srv, raw, send| -> Result<_, Error> {
                    let verified = srv.receive(token1, generation1, raw)?;
                    assert!(matches!(
                        verified.request(),
                        rubylight_wire::work_bind::Request::DirectFile(_)
                    ));
                    let (_, ch, reply) = verified.direct_file([0x33; 16], file, policy_revision)?;
                    assert!(send(&reply));
                    Ok(ch)
                })
                .expect("accept direct file kind 11");

            let chunk1 = host_ch1
                .seal(&WireFileRecord::data(0, &server_payload[..half]).unwrap())
                .unwrap();
            t1.send(&chunk1).unwrap();
            let ServerDelivery::Other(ack1_raw) = t1.delivery(true).unwrap().expect("ack 1") else {
                panic!("expected Ack 1");
            };
            assert!(matches!(
                host_ch1.open(&ack1_raw).unwrap(),
                WireFileRecord::Ack { offset } if offset == half as u64
            ));

            // Second request with wrong policy_revision: host refuses canonically without tearing down connection.
            let ServerDelivery::Other(raw2) = t1.delivery(true).unwrap().expect("df 2") else {
                panic!("expected Delivery::Other for second RWBN kind 11");
            };
            assert_eq!(raw2[5], rubylight_wire::work_bind::DIRECT_FILE_KIND);
            let refused = t1.respond(|srv, raw, send| -> Result<(), Error> {
                let verified = srv.receive(token1, generation1, raw)?;
                let (_, _, reply) = verified.direct_file([0x44; 16], file, policy_revision + 1)?;
                assert!(send(&reply));
                Ok(())
            });
            assert_eq!(refused, Err(Error::Stale));
            drop(t1);

            // Connection 2: RWBN kind 8 resume at offset == half -> send remainder -> Finish -> Commit.
            let mut t2 = server2
                .accept_transport(token2, generation2, Duration::from_secs(5))
                .expect("server accept 2");
            let ServerDelivery::Other(raw_res) = t2.delivery(true).unwrap().expect("resume") else {
                panic!("expected Delivery::Other for RWBN kind 8 resume");
            };
            assert_eq!(raw_res[5], 8);
            let mut host_ch2 = t2
                .respond(|srv, raw, send| -> Result<_, Error> {
                    let verified = srv.receive(token2, generation2, raw)?;
                    let (req, ch, reply) = verified.file([0x55; 16], file, true)?;
                    assert_eq!(req.offset, half as u64);
                    assert!(send(&reply));
                    Ok(ch)
                })
                .expect("accept kind 8 resume");

            let chunk2 = host_ch2
                .seal(&WireFileRecord::data(half as u64, &server_payload[half..]).unwrap())
                .unwrap();
            t2.send(&chunk2).unwrap();
            let ServerDelivery::Other(ack2_raw) = t2.delivery(true).unwrap().expect("ack 2") else {
                panic!("expected Ack 2");
            };
            assert!(matches!(
                host_ch2.open(&ack2_raw).unwrap(),
                WireFileRecord::Ack { offset } if offset == server_payload.len() as u64
            ));
            let ServerDelivery::Other(fin_raw) = t2.delivery(true).unwrap().expect("finish") else {
                panic!("expected Finish");
            };
            assert!(matches!(
                host_ch2.open(&fin_raw).unwrap(),
                WireFileRecord::Finish { sha256 } if sha256 == sha_bytes
            ));
            let commit = host_ch2
                .seal(&WireFileRecord::Commit { sha256: sha_bytes })
                .unwrap();
            t2.send(&commit).unwrap();
        });

        let tmp_dir = std::env::temp_dir().join(format!(
            "nightjar-direct-file-resume-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let stage_handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(tmp_dir.join("dl.part"))
            .unwrap();

        let (mut windows, stamp1) = attached_controller(generation1, Role::Control, true);
        let config1 = WorkTlsConfig::new(
            "127.0.0.1",
            port1,
            server_id.certificate_der().to_vec(),
            client_id.clone(),
            token1,
            generation1,
            Role::Control,
        );
        let mut ch1 = connect(&config1, &windows, stamp1).expect("connect 1");

        // Download refused before host advertises files_download.
        let denied_handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(tmp_dir.join("denied.part"))
            .unwrap();
        let denied_pending =
            files::Pending::new(windows.session(), stamp1, file, denied_handle).unwrap();
        assert_eq!(
            ch1.begin_direct_file(&mut windows, denied_pending, policy_revision)
                .err(),
            Some(files::Error::Denied)
        );

        ch1.set_capabilities(WorkstationCapabilities {
            files_download: true,
            ..Default::default()
        });
        let pending1 = files::Pending::new(windows.session(), stamp1, file, stage_handle).unwrap();
        let df1 = ch1
            .begin_direct_file(&mut windows, pending1, policy_revision)
            .unwrap();
        let Event::Other(reply1) = ch1
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("df reply 1")
        else {
            panic!("expected Event::Other for RWBN kind 11 reply");
        };
        let mut transfer = ch1.finish_direct_file(&mut windows, df1, &reply1).unwrap();

        // Receive first partial chunk over RWFT and send Ack.
        let Event::Other(chunk1_raw) = ch1
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("chunk 1")
        else {
            panic!("expected chunk 1");
        };
        let ack1 = transfer.download(windows.session(), &chunk1_raw).unwrap();
        assert_eq!(transfer.offset(), half as u64);
        ch1.socket.send(&ack1).unwrap();

        // Second request refused by host for stale policy_revision -> Err(files::Error::Denied), connection intact.
        let stale_handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(tmp_dir.join("stale.part"))
            .unwrap();
        let pending2 = files::Pending::new(windows.session(), stamp1, file, stale_handle).unwrap();
        let df2 = ch1
            .begin_direct_file(&mut windows, pending2, policy_revision)
            .unwrap();
        let Event::Other(reply2) = ch1
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("df reply 2")
        else {
            panic!("expected Event::Other for refusal");
        };
        assert_eq!(
            ch1.finish_direct_file(&mut windows, df2, &reply2).err(),
            Some(files::Error::Denied)
        );

        // Disconnect and reattach on generation2 -> resume paired Transfer via RWBN kind 8!
        ch1.close(&mut windows);
        let _ = windows.disconnect();
        let stamp2 = attach_windows(&mut windows, 1, Role::Control, generation2);
        show_window(&mut windows, stamp2, 10, 2);

        let config2 = WorkTlsConfig::new(
            "127.0.0.1",
            port2,
            server_id.certificate_der().to_vec(),
            client_id,
            token2,
            generation2,
            Role::Control,
        );
        let mut ch2 = connect(&config2, &windows, stamp2).expect("connect 2");
        ch2.set_capabilities(WorkstationCapabilities {
            files_download: true,
            ..Default::default()
        });
        // Fresh non-resume Pending must be rejected by begin_resume_file without transmitting kind 7.
        let fresh_handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(tmp_dir.join("fresh-not-resume.part"))
            .unwrap();
        let fresh_pending =
            files::Pending::new(windows.session(), stamp2, file, fresh_handle).unwrap();
        assert_eq!(
            ch2.begin_resume_file(&mut windows, fresh_pending).err(),
            Some(files::Error::Invalid)
        );

        let resume_pending = transfer.resume(windows.session(), stamp2).unwrap();
        assert_eq!(resume_pending.request().offset, half as u64);
        let pending_res = ch2.begin_resume_file(&mut windows, resume_pending).unwrap();
        let Event::Other(resume_reply) = ch2
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("resume reply")
        else {
            panic!("expected Event::Other for RWBN kind 8 reply");
        };
        let mut resumed = ch2
            .finish_resume_file(&mut windows, pending_res, &resume_reply)
            .unwrap();

        let Event::Other(chunk2_raw) = ch2
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("chunk 2")
        else {
            panic!("expected chunk 2");
        };
        let ack2 = resumed.download(windows.session(), &chunk2_raw).unwrap();
        assert_eq!(resumed.offset(), payload.len() as u64);
        ch2.socket.send(&ack2).unwrap();

        let fin = resumed.finish(windows.session()).unwrap();
        ch2.socket.send(&fin).unwrap();
        let Event::Other(commit_raw) = ch2
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("commit")
        else {
            panic!("expected Commit");
        };
        let mut final_handle = resumed
            .commit(windows.session(), &commit_raw)
            .unwrap()
            .unwrap();
        final_handle.rewind().unwrap();
        let mut contents = Vec::new();
        final_handle.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, payload);

        server_thread.join().unwrap();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn active_routes_set_clear_matching_and_clear() {
        let server_id = crate::http::identity::tests::fixture_host();
        let client_id = crate::http::identity::tests::fixture();
        let server = LoopbackWorkServer::bind(
            &server_id,
            client_id.certificate_der().to_vec(),
            vec![ALPN.to_vec()],
        )
        .unwrap();
        let port = server.port();
        let token = "tok-active-routes-01";
        let generation = 77u64;

        let server_token = token.to_owned();
        let server_thread = std::thread::spawn(move || {
            let mut transport = server
                .accept_transport(&server_token, generation, Duration::from_secs(5))
                .expect("server accept");
            for (stream_byte, is_playback) in [(0x11u8, false), (0x22u8, true)] {
                let _ = transport.delivery(true).unwrap().expect("bind delivery");
                transport
                    .respond(|srv, raw, send| -> Result<(), Error> {
                        let verified = srv.receive(&server_token, generation, raw)?;
                        let reply = if is_playback {
                            verified.audio([stream_byte; 16])?.1
                        } else {
                            verified.input([stream_byte; 16])?.1
                        };
                        if !send(&reply) {
                            return Err(Error::Unavailable);
                        }
                        Ok(())
                    })
                    .expect("server respond");
            }
            transport.close();
        });

        let (mut windows, stamp) = attached_controller(generation, Role::Control, true);
        let focused = windows.focused().unwrap();
        let config = WorkTlsConfig::new(
            "127.0.0.1",
            port,
            server_id.certificate_der().to_vec(),
            client_id,
            token,
            generation,
            Role::Control,
        );
        let mut channels = connect(&config, &windows, stamp).expect("client connect");

        channels.begin_input(&mut windows, focused).unwrap();
        let Event::Bound(input_route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("input bound")
        else {
            panic!("expected Bound(Input)");
        };

        channels
            .begin_audio(&mut windows, audio::Direction::Playback)
            .unwrap();
        let Event::Bound(playback_route) = channels
            .receive(&mut windows, None, |rev, _| Ok(rev), true)
            .unwrap()
            .expect("playback bound")
        else {
            panic!("expected Bound(Playback)");
        };

        let mut routes = ActiveRoutes::default();
        routes.set(input_route.clone(), Some(focused));
        routes.set(playback_route.clone(), None);
        assert!(routes.input.as_ref() == Some(&input_route));
        assert_eq!(routes.input_surface, Some(focused));
        assert!(routes.playback.as_ref() == Some(&playback_route));

        // Clearing a route of another service leaves unrelated slots intact.
        routes.clear_matching(&playback_route);
        assert!(routes.playback.is_none());
        assert!(routes.input.as_ref() == Some(&input_route));
        assert_eq!(routes.input_surface, Some(focused));

        // Re-set playback, clear matching input, ensure input_surface clears too.
        routes.set(playback_route.clone(), None);
        routes.clear_matching(&input_route);
        assert!(routes.input.is_none());
        assert_eq!(routes.input_surface, None);
        assert!(routes.playback.as_ref() == Some(&playback_route));

        // Clearing all drops every remaining slot.
        routes.set(input_route, Some(focused));
        routes.clear();
        assert!(routes.playback.is_none());
        assert!(routes.microphone.is_none());
        assert!(routes.clipboard.is_none());
        assert!(routes.input.is_none());
        assert_eq!(routes.input_surface, None);
        assert!(routes.webauthn.is_none());

        server_thread.join().unwrap();
    }
}
