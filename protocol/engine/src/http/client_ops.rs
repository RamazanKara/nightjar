//! Endpoint operations on [`crate::http::Client`]: serverinfo, pairing, app list, cancel, clipboard, and bitrate.

use super::*;

impl<P> Client<P> {
    /// Serverinfo: over pinned HTTPS when paired, falling back to HTTP when the host does not
    /// know this client (401) or shows another certificate, so the client can pair again.
    pub fn server_info(&self, likely_online: bool) -> Result<ServerInfo, Error> {
        self.server_info_with_cert_check(likely_online)
            .map(|(info, _)| info)
    }

    /// Serverinfo like [`crate::http::Client::server_info`], also reporting [`InfoPath::CertificateMismatch`]
    /// when it fell back to HTTP after another certificate answered at the pinned HTTPS port.
    pub fn server_info_with_cert_check(
        &self,
        likely_online: bool,
    ) -> Result<(ServerInfo, InfoPath), Error> {
        match self.server_info_checked(likely_online) {
            Ok((info, path)) => Ok((info, path)),
            Err(Error::CertificateMismatch) => self
                .server_info_http(likely_online)
                .map(|info| (info, InfoPath::CertificateMismatch)),
            Err(e) => Err(e),
        }
    }

    /// Serverinfo and how it was reached ([`InfoPath`]), which says what its `PairStatus` is
    /// worth. Over pinned HTTPS when paired, over HTTP after the pinned host refused this client
    /// (401) or when nothing is pinned. Another certificate at this address is
    /// [`Error::CertificateMismatch`], with no HTTP fallback: that answer would be another
    /// host's, not this one's.
    pub fn server_info_checked(
        &self,
        likely_online: bool,
    ) -> Result<(ServerInfo, InfoPath), Error> {
        let connect = if likely_online {
            LONG_CONNECT_TIMEOUT
        } else {
            SHORT_CONNECT_TIMEOUT
        };
        let paired = self.state.lock().unwrap().server_certificate.is_some();
        if paired {
            let raw = self.pinned_status_reply(connect);
            let refused = if raw.is_ok() {
                InfoPath::Refused
            } else {
                InfoPath::Unauthorized
            };
            match raw.and_then(|(raw, peer)| self.parse_pinned_status(&raw, peer)) {
                Ok(info) => return Ok((info, InfoPath::Pinned)),
                Err(Error::Status { code: 401, .. }) => {
                    return self
                        .server_info_http(likely_online)
                        .map(|info| (info, refused));
                }
                Err(e) => return Err(e),
            }
        }
        self.server_info_http(likely_online)
            .map(|info| (info, InfoPath::Plain))
    }

    /// [`crate::http::Client::server_info_checked`] for a poll. A bare 401 is not the PC's GameStream
    /// service, so the address failed: it must neither end the pairing nor become the PC's.
    pub fn server_info_polled(&self, likely_online: bool) -> Result<(ServerInfo, InfoPath), Error> {
        match self.server_info_checked(likely_online)? {
            (_, InfoPath::Unauthorized) => Err(Error::Status {
                code: 401,
                message: "Unauthorized".into(),
            }),
            answer => Ok(answer),
        }
    }

    /// Serverinfo over plain HTTP; hosts report `PairStatus` 0 there.
    pub fn server_info_http(&self, likely_online: bool) -> Result<ServerInfo, Error> {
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
        let info = ServerInfo::parse(&raw, self.http_port)?;
        let mut state = self.state.lock().unwrap();
        if state.https_port == 0 {
            state.https_port = info.https_port;
        }
        Ok(info)
    }

    /// Serverinfo over pinned HTTPS only, without fallback (verifies the paired host).
    pub fn server_info_https(&self) -> Result<ServerInfo, Error> {
        let (raw, peer) = self.pinned_status_reply(SHORT_CONNECT_TIMEOUT)?;
        self.parse_pinned_status(&raw, peer)
    }

    fn pinned_status_reply(
        &self,
        connect: Duration,
    ) -> Result<(String, Option<std::net::SocketAddr>), Error> {
        let (body, peer) = self.request(
            Scheme::Https,
            "serverinfo",
            None,
            connect,
            Some(READ_TIMEOUT),
            MAX_XML_RESPONSE_BYTES,
        )?;
        let raw = String::from_utf8(body)
            .map_err(|_| Error::Malformed("host reply is not UTF-8".into()))?;
        Ok((raw, peer))
    }

    fn parse_pinned_status(
        &self,
        raw: &str,
        peer: Option<std::net::SocketAddr>,
    ) -> Result<ServerInfo, Error> {
        let mut info = ServerInfo::parse(raw, self.http_port)?;
        info.connected_peer = peer;
        Ok(info)
    }
}

impl<P: Protocol> Client<P> {
    /// Pairs with the PIN the user types on the host. Blocks until the host answers, up to
    /// minutes; [`crate::http::Client::cancel_pending_requests`] ends the wait. On success the host
    /// certificate is pinned; store it with the identity.
    pub fn pair(&self, server_info: &ServerInfo, pin: &str) -> Result<PairResult, Error> {
        self.pair_with(server_info, pin, None)
    }

    /// One-time PIN pairing (Apollo, Vibepollo, Rubylight): the host already knows the PIN
    /// and passphrase, so no one types anything.
    pub fn pair_with_passphrase(
        &self,
        server_info: &ServerInfo,
        pin: &str,
        passphrase: &str,
    ) -> Result<PairResult, Error> {
        self.pair_with(server_info, pin, Some(passphrase))
    }

    /// Pairs with a host's QR pairing link (Experimental): one-time PIN pairing, refused with
    /// [`Error::CertificateMismatch`] before anything is sent back when the host's certificate
    /// does not hash to the link's fingerprint. The client must already point at the link's
    /// host and port.
    pub fn pair_with_link(
        &self,
        server_info: &ServerInfo,
        link: &rubylight_protocol::pairing_uri::PairingUri,
    ) -> Result<PairResult, Error> {
        self.pair_checked(
            server_info,
            &link.otp,
            Some(&link.passphrase),
            Some(link.cert_sha256),
        )
    }

    /// Pairs with an Invite v2 link strictly over SPAKE2 (`Feature::PakePairing`, never legacy
    /// `/pair`). Once `PAKE_START` returns `host_nonce_hex` over `fp`-pinned TLS, invokes
    /// `on_host_nonce(host_fp, client_fp, host_nonce)` so the caller can display the 6-digit
    /// confirmation code immediately while `PAKE_FINISH` awaits owner approval (up to 5 minutes).
    pub fn pair_invite_v2(
        &self,
        server_info: &ServerInfo,
        pin: &str,
        passphrase: &str,
        fingerprint: [u8; 32],
        on_host_nonce: impl FnOnce([u8; 32], [u8; 32], [u8; 16]),
    ) -> Result<PairResult, Error> {
        let _route = self.host.pin_route();
        self.take_pairing_refusal();
        if !server_info
            .capabilities
            .has(nightjar_policy::http::Feature::PakePairing)
        {
            return Err(Error::NotFound(
                rubylight_protocol::session_cipher::PAKE_START_PATH.into(),
            ));
        }
        let previous = {
            let mut state = self.state.lock().unwrap();
            if state.https_port == 0 {
                state.https_port = server_info.https_port;
            }
            state.server_certificate.clone()
        };
        let identity = self
            .identity
            .as_deref()
            .ok_or_else(|| Error::InvalidIdentity("missing client certificate".into()))?;
        match self.pair_pake_inner(
            server_info,
            identity,
            pin,
            Some(passphrase),
            Some(fingerprint),
            Some(Box::new(on_host_nonce)),
            Some(Duration::from_secs(305)),
        ) {
            Ok(result) => {
                if !matches!(result, PairResult::Paired { .. }) {
                    self.pin(previous);
                }
                Ok(result)
            }
            Err(err) => {
                self.pin(previous);
                Err(err)
            }
        }
    }

    fn pair_with(
        &self,
        server_info: &ServerInfo,
        pin: &str,
        passphrase: Option<&str>,
    ) -> Result<PairResult, Error> {
        self.pair_checked(server_info, pin, passphrase, None)
    }

    /// Whether pairing may use PAKE only, for a PC that offered it before; else a PC without it
    /// is paired by the classic handshake.
    pub fn pair_only_by_pake(&self, only: bool) {
        self.state.lock().unwrap().only_pake = only;
    }

    pub fn pair_checked(
        &self,
        server_info: &ServerInfo,
        pin: &str,
        passphrase: Option<&str>,
        fingerprint: Option<[u8; 32]>,
    ) -> Result<PairResult, Error> {
        let _route = self.host.pin_route();
        self.take_pairing_refusal();
        let major = server_info.major_version()?;
        if major < 7 {
            return Err(Error::InvalidArgument(format!(
                "Unsupported server generation {major} (GeForce Experience 3.x or later required)"
            )));
        }
        let (previous, only_pake) = {
            let mut state = self.state.lock().unwrap();
            if state.https_port == 0 {
                state.https_port = server_info.https_port;
            }
            (state.server_certificate.clone(), state.only_pake)
        };
        let identity = self
            .identity
            .as_deref()
            .ok_or_else(|| Error::InvalidIdentity("missing client certificate".into()))?;
        if server_info
            .capabilities
            .has(nightjar_policy::http::Feature::PakePairing)
        {
            match self.pair_pake(server_info, identity, pin, passphrase, fingerprint) {
                Ok(result) => {
                    if !matches!(result, PairResult::Paired { .. }) {
                        self.pin(previous);
                    }
                    return Ok(result);
                }
                Err(Error::NotFound(_)) if !only_pake => {
                    // Host advertised PakeVersion but did not mount `/access/v1/pake/*`; fall back.
                    self.pin(previous.clone());
                }
                Err(err) => {
                    self.pin(previous);
                    return Err(err);
                }
            }
        }
        if only_pake {
            return Err(Error::NotFound(
                rubylight_protocol::session_cipher::PAKE_START_PATH.into(),
            ));
        }
        // A failed attempt keeps the previous pin (the Java client left the new one set).
        let mut transport = PairingClient {
            client: self,
            fingerprint,
        };
        let result = P::pair(&mut transport, identity, pin, passphrase);
        if !matches!(result, Ok(PairResult::Paired { .. })) {
            let paired_before = previous.is_some();
            self.pin(previous);
            if let Err(Error::Status { code, message }) = &result
                && refuses_pairing(*code)
                && (!paired_before || self.confirms_refusal(message))
            {
                self.state.lock().unwrap().pairing_refusal = Some(message.clone());
            }
        }
        result
    }
}

impl<P> Client<P> {
    /// The PC's own words for refusing the last pairing, once. From a PC that was paired before,
    /// only words that came over a connection that proved its certificate: anything can answer at
    /// its address. From a new PC they are only the answer to this pairing, so quote them.
    /// `nightjar_policy::hosts::pc_pairing_reason` cleans them and says how to show them.
    pub fn take_pairing_refusal(&self) -> Option<String> {
        self.state.lock().unwrap().pairing_refusal.take()
    }

    /// Whether the pinned PC gives `reason` itself when asked over HTTPS: the classic handshake
    /// runs over plain HTTP. Without a certificate to pair, the question starts no pairing.
    fn confirms_refusal(&self, reason: &str) -> bool {
        self.request_text(
            Scheme::Https,
            "pair",
            Some("updateState=1&phrase=getservercert"),
            SHORT_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )
        .and_then(|reply| xml::parse_reply(&reply))
        .is_err_and(|e| matches!(e, Error::Status { code, message } if refuses_pairing(code) && message == reason))
    }

    fn pair_pake(
        &self,
        server_info: &ServerInfo,
        identity: &ClientIdentity,
        pin: &str,
        passphrase: Option<&str>,
        fingerprint: Option<[u8; 32]>,
    ) -> Result<PairResult, Error> {
        self.pair_pake_inner(
            server_info,
            identity,
            pin,
            passphrase,
            fingerprint,
            None,
            Some(READ_TIMEOUT),
        )
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn pair_pake_inner(
        &self,
        server_info: &ServerInfo,
        identity: &ClientIdentity,
        pin: &str,
        passphrase: Option<&str>,
        fingerprint: Option<[u8; 32]>,
        on_host_nonce: Option<Box<dyn FnOnce([u8; 32], [u8; 32], [u8; 16]) + '_>>,
        finish_read_timeout: Option<Duration>,
    ) -> Result<PairResult, Error> {
        use rubylight_protocol::session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH};
        use rubylight_wire::spake2::{CONFIRM_LEN, ClientPairing, cert_fingerprint_der};
        let https_port = {
            let mut state = self.state.lock().unwrap();
            if state.https_port == 0 {
                state.https_port = server_info.https_port;
            }
            state.https_port
        };
        let server_der = transport::probe_server_certificate(
            &self.host,
            https_port,
            fingerprint,
            identity.certificate_der(),
            identity.private_key_pkcs8(),
            LONG_CONNECT_TIMEOUT,
            &self.cancel,
        )?;
        let client_fp = cert_fingerprint_der(identity.certificate_der());
        let host_fp = cert_fingerprint_der(&server_der);
        let (pake, client_msg) = ClientPairing::begin(pin, &client_fp, &host_fp)
            .map_err(|e| Error::InvalidArgument(e.to_string()))?;
        let tls = transport::tls_config(
            &server_der,
            identity.certificate_der(),
            identity.private_key_pkcs8(),
        )?;
        let mut start_body = serde_json::json!({
            "unique_id": self.unique_id,
            "name": self.device_name,
            "client_msg_hex": der::hex_encode(&client_msg).to_ascii_lowercase(),
        });
        if let Some(passphrase) = passphrase {
            let salt = crypto::random::<16>();
            start_body["salt_hex"] = serde_json::Value::String(der::hex_encode(&salt));
            start_body["otp_auth"] =
                serde_json::Value::String(pairing::one_time_pin_auth(pin, &salt, passphrase));
        }
        let start_bytes =
            serde_json::to_vec(&start_body).map_err(|e| Error::Malformed(e.to_string()))?;
        let start_target = PAKE_START_PATH.trim_start_matches('/');
        let start_resp = transport::send(
            &Request {
                host: &self.host,
                port: https_port,
                target: start_target,
                tls: Some(tls.clone()),
                timeouts: Timeouts {
                    connect: LONG_CONNECT_TIMEOUT,
                    read: passphrase.map(|_| READ_TIMEOUT),
                },
                body_limit: MAX_XML_RESPONSE_BYTES,
            },
            &self.cancel,
            Some(transport::Body::json(&start_bytes)),
        )?;
        // `tls` accepted only `server_der`, so for a paired PC this is its word or a stranger's.
        if refuses_pairing(start_resp.status.into())
            && !matches!(start_resp.status, 404 | 409)
            && let Some(reason) = refusal_text(&start_resp.body)
        {
            let mut state = self.state.lock().unwrap();
            if state
                .server_certificate
                .as_ref()
                .is_none_or(|pinned| *pinned == server_der)
            {
                state.pairing_refusal = Some(reason);
            }
        }
        match start_resp.status {
            404 => return Err(Error::NotFound(PAKE_START_PATH.into())),
            409 => return Ok(PairResult::AlreadyInProgress),
            // 429: too many attempts, refused before the PIN was looked at.
            403 | 408 | 429 => {
                return Ok(PairResult::Failed(PairFailure::Declined(
                    PairStep::ServerCertificate,
                )));
            }
            200..=299 => {}
            code => {
                return Err(Error::Status {
                    code: code as i32,
                    message: start_resp.reason,
                });
            }
        }
        #[derive(serde::Deserialize)]
        struct StartReply {
            session_id: String,
            host_msg_hex: String,
            host_confirm_hex: String,
            #[serde(default)]
            host_cert_pem: Option<String>,
            #[serde(default)]
            host_nonce_hex: Option<String>,
        }
        let reply: StartReply = serde_json::from_slice(&start_resp.body)
            .map_err(|e| Error::Malformed(format!("invalid SPAKE2 start reply: {e}")))?;
        let server_certificate_pem = match reply.host_cert_pem {
            Some(pem) => {
                let decoded = der::pem_decode(&pem, "CERTIFICATE")?;
                if decoded != server_der {
                    return Err(Error::CertificateMismatch);
                }
                pem
            }
            None => der::pem_encode(&server_der, "CERTIFICATE"),
        };
        let host_msg = der::hex_decode(&reply.host_msg_hex)?;
        let host_confirm_vec = der::hex_decode(&reply.host_confirm_hex)?;
        let host_confirm: [u8; CONFIRM_LEN] = host_confirm_vec
            .try_into()
            .map_err(|_| Error::Malformed("invalid SPAKE2 host confirmation length".into()))?;
        let Ok(client_confirm) = pake.finish(&host_msg, &host_confirm) else {
            return Ok(PairResult::PinWrong);
        };
        if let Some(notify) = on_host_nonce {
            let nonce_hex = reply.host_nonce_hex.as_deref().ok_or_else(|| {
                Error::Malformed("missing host_nonce_hex in SPAKE2 invite reply".into())
            })?;
            let nonce_vec = der::hex_decode(nonce_hex)?;
            let host_nonce: [u8; 16] = nonce_vec
                .try_into()
                .map_err(|_| Error::Malformed("invalid SPAKE2 host_nonce_hex length".into()))?;
            notify(host_fp, client_fp, host_nonce);
        }
        let finish_bytes = serde_json::to_vec(&serde_json::json!({
            "session_id": reply.session_id,
            "client_confirm_hex": der::hex_encode(&client_confirm).to_ascii_lowercase(),
        }))
        .map_err(|e| Error::Malformed(e.to_string()))?;
        let finish_target = PAKE_FINISH_PATH.trim_start_matches('/');
        let finish_resp = transport::send(
            &Request {
                host: &self.host,
                port: https_port,
                target: finish_target,
                tls: Some(tls),
                timeouts: Timeouts {
                    connect: LONG_CONNECT_TIMEOUT,
                    read: finish_read_timeout,
                },
                body_limit: MAX_XML_RESPONSE_BYTES,
            },
            &self.cancel,
            Some(transport::Body::json(&finish_bytes)),
        )?;
        if refuses_pairing(finish_resp.status.into())
            && !matches!(finish_resp.status, 404 | 409)
            && let Some(reason) = refusal_text(&finish_resp.body)
        {
            let mut state = self.state.lock().unwrap();
            if state
                .server_certificate
                .as_ref()
                .is_none_or(|pinned| *pinned == server_der)
            {
                state.pairing_refusal = Some(reason);
            }
        }
        match finish_resp.status {
            408 => {
                return Ok(PairResult::Failed(PairFailure::Declined(
                    PairStep::ClientChallenge,
                )));
            }
            409 => return Ok(PairResult::AlreadyInProgress),
            403 | 429 => return Ok(PairResult::PinWrong),
            200..=299 => {}
            code => {
                return Err(Error::Status {
                    code: code as i32,
                    message: finish_resp.reason,
                });
            }
        }
        #[derive(serde::Deserialize)]
        struct FinishReply {
            paired: bool,
        }
        let finished: FinishReply = serde_json::from_slice(&finish_resp.body)
            .map_err(|e| Error::Malformed(format!("invalid SPAKE2 finish reply: {e}")))?;
        if !finished.paired {
            return Ok(PairResult::PinWrong);
        }
        self.pin(Some(server_der));
        Ok(PairResult::Paired {
            server_certificate_pem,
        })
    }

    /// Unpairs this client; over HTTPS when paired, else HTTP.
    pub fn unpair(&self) -> Result<(), Error> {
        let scheme = if self.state.lock().unwrap().server_certificate.is_some() {
            Scheme::Https
        } else {
            Scheme::Http
        };
        self.request_text(
            scheme,
            "unpair",
            None,
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )?;
        Ok(())
    }

    /// The app list; `capabilities` (from serverinfo) decides which entries are control tiles.
    pub fn app_list(&self, capabilities: &HostCapabilities) -> Result<Vec<App>, Error> {
        let raw = self.app_list_raw()?;
        parse_app_list(&raw, capabilities)
    }

    /// The app list reply as received, for callers that cache it.
    pub fn app_list_raw(&self) -> Result<String, Error> {
        self.request_text(
            Scheme::Https,
            "applist",
            None,
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )
    }

    fn box_art_query(app_id: i32) -> String {
        format!("appid={app_id}&AssetType=2&AssetIdx=0")
    }

    fn hero_art_query(app_id: i32) -> String {
        format!("appid={app_id}&AssetType=3&AssetIdx=0")
    }

    /// The box art image (PNG or JPEG bytes as the host sends them).
    pub fn box_art(&self, app_id: i32) -> Result<Vec<u8>, Error> {
        self.request(
            Scheme::Https,
            "appasset",
            Some(&Self::box_art_query(app_id)),
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
            MAX_BOX_ART_BYTES,
        )
        .map(|(body, _)| body)
    }

    /// Wide hero artwork (PNG or JPEG bytes) when the host advertises `artwork.hero`.
    pub fn hero_art(&self, app_id: i32) -> Result<Vec<u8>, Error> {
        self.request(
            Scheme::Https,
            "appasset",
            Some(&Self::hero_art_query(app_id)),
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
            MAX_BOX_ART_BYTES,
        )
        .map(|(body, _)| body)
    }

    /// The box art URL; fetching it needs this client's certificate and the pinned host's.
    pub fn box_art_url(&self, app_id: i32) -> Result<String, Error> {
        let port = self.https_port(true)?;
        Ok(format!(
            "https://{}:{port}/{}",
            self.host.url_host(),
            self.url_target("appasset", Some(&Self::box_art_query(app_id)))
        ))
    }

    /// Quit only the launch the player confirmed. A restored game can already
    /// be running when this returns, so check the acknowledgement itself.
    /// Never retry a targeted request as an unconditional Moonlight cancel.
    pub fn cancel_game(
        &self,
        target: Option<&rubylight_native_api::session::GameTarget>,
    ) -> Result<bool, Error> {
        let Some(target) = target else {
            return self.cancel();
        };
        let value = target.to_string();
        if !target.is_valid() {
            return Err(Error::InvalidArgument("Invalid game to quit".into()));
        }
        let raw = self.request_text(
            Scheme::Https,
            "cancel-game",
            Some(&format!("target={value}")),
            LONG_CONNECT_TIMEOUT,
            None,
        )?;
        let root = xml::parse_reply(&raw)?;
        if root.required_text("cancel")? != "1" {
            return Ok(false);
        }
        if root.required_text("GameQuitTarget")? != value {
            return Err(Error::Malformed(
                "The PC acknowledged a different game".into(),
            ));
        }
        Ok(true)
    }

    /// Quits the running app. Ok(false) when the host declined; a 599 status when the host
    /// still runs a game afterwards (it belongs to another client).
    pub fn cancel(&self) -> Result<bool, Error> {
        let raw = self.request_text(
            Scheme::Https,
            "cancel",
            None,
            LONG_CONNECT_TIMEOUT,
            // The PC answers once the game has closed, which may take a while.
            None,
        )?;
        if xml::parse_reply(&raw)?.required_text("cancel")? == "0" {
            return Ok(false);
        }
        if self.server_info(true)?.current_game != 0 {
            return Err(Error::Status {
                code: 599,
                message: String::new(),
            });
        }
        Ok(true)
    }

    fn clipboard_request(&self, text: Option<&str>) -> Result<transport::Response, Error> {
        if text.is_some_and(|text| text.len() > MAX_CLIPBOARD_BYTES) {
            return Err(Error::InvalidArgument(
                "Clipboard text exceeds 1 MiB".into(),
            ));
        }
        let response = transport::send(
            &Request {
                host: &self.host,
                port: self.https_port(true)?,
                target: &self.url_target("actions/clipboard", Some("type=text")),
                tls: Some(self.tls()?),
                timeouts: Timeouts {
                    connect: LONG_CONNECT_TIMEOUT,
                    read: Some(READ_TIMEOUT),
                },
                body_limit: MAX_CLIPBOARD_BYTES,
            },
            &self.cancel,
            text.map(|text| transport::Body::text(text.as_bytes())),
        )?;
        if !(200..=299).contains(&response.status) {
            return Err(Error::Status {
                code: i32::from(response.status),
                message: response.reason,
            });
        }
        Ok(response)
    }

    pub fn clipboard(&self) -> Result<String, Error> {
        let response = self.clipboard_request(None)?;
        if !response.content_type.as_deref().is_some_and(|mime| {
            mime.split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .eq_ignore_ascii_case("text/plain")
        }) {
            return Err(Error::Malformed(
                "The PC does not support text clipboard transfer".into(),
            ));
        }
        String::from_utf8(response.body)
            .map_err(|_| Error::Malformed("Clipboard text is not UTF-8".into()))
    }

    pub fn send_clipboard(&self, text: &str) -> Result<(), Error> {
        if !self.clipboard_request(Some(text))?.body.is_empty() {
            return Err(Error::Malformed(
                "The PC did not accept the clipboard text".into(),
            ));
        }
        Ok(())
    }

    pub fn set_bitrate(&self, kbps: u32) -> Result<u32, Error> {
        let max_kbps = nightjar_policy::pyrowave::MAX_RUNTIME_KBPS;
        if !(1..=max_kbps).contains(&kbps) {
            return Err(Error::InvalidArgument(format!(
                "Bitrate must be between 1 and {max_kbps} kbps"
            )));
        }
        let raw = self.request_text(
            Scheme::Https,
            "bitrate",
            Some(&format!("bitrate={kbps}")),
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )?;
        xml::parse_reply(&raw)?
            .required_text("bitrate")?
            .parse::<u32>()
            .ok()
            .filter(|applied| (1..=max_kbps).contains(applied))
            .ok_or_else(|| Error::Malformed("The PC did not apply the bitrate".into()))
    }
}

fn refuses_pairing(code: i32) -> bool {
    u16::try_from(code).is_ok_and(nightjar_policy::hosts::pairing_refused_status)
}

/// The `error` of a refused `/access/v1/pake/*` request.
fn refusal_text(body: &[u8]) -> Option<String> {
    let body: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(body.get("error")?.as_str()?.to_owned())
}

struct PairingClient<'a, P> {
    client: &'a Client<P>,
    /// The SHA-256 the host certificate must have (a QR pairing link's `fp`).
    fingerprint: Option<[u8; 32]>,
}

impl<P> pairing::PairingTransport for PairingClient<'_, P> {
    fn pair_command(&mut self, query: &str, read_timeout: bool) -> Result<String, Error> {
        self.client.request_text(
            Scheme::Http,
            "pair",
            Some(&format!("updateState=1&{query}")),
            LONG_CONNECT_TIMEOUT,
            read_timeout.then_some(READ_TIMEOUT),
        )
    }

    fn pair_challenge(&mut self) -> Result<String, Error> {
        self.client.request_text(
            Scheme::Https,
            "pair",
            Some("updateState=1&phrase=pairchallenge"),
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )
    }

    fn pin_server_certificate(&mut self, der: &[u8]) -> Result<(), Error> {
        if let Some(expected) = self.fingerprint
            && crypto::sha256(der) != expected
        {
            return Err(Error::CertificateMismatch);
        }
        self.client.pin(Some(der.to_vec()));
        Ok(())
    }

    fn unpair(&mut self) -> Result<(), Error> {
        self.client.unpair()
    }

    fn cancel_pairing(&mut self) -> Result<(), Error> {
        self.client.request_text(
            Scheme::Http,
            "unpair",
            None,
            LONG_CONNECT_TIMEOUT,
            Some(READ_TIMEOUT),
        )?;
        Ok(())
    }
}
