//! HTTP/1.1, pinned mutual-TLS HTTPS (`rustls`), Moonlight PIN pairing,
//! `/serverinfo`, `/applist`, `/launch`, and encrypted RTSP (`Handshake`)
//! running over [`TizenSockets`] (`tizentvwasm.SocketsManager`).

use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use nightjar_engine::http::der;
use nightjar_engine::http::pairing::{PairFailure, PairResult, PairingTransport};
use nightjar_engine::http::{ClientIdentity, Error as HttpError, pinned_tls_config};
use nightjar_gamestream::pairing::pair as gamestream_pair;
use nightjar_gamestream::rtsp::{Handshake, HandshakeParams, RtspOutcome};
use nightjar_gamestream::sdp::{
    AudioConfiguration, COLOR_RANGE_LIMITED, COLORSPACE_REC_709, COLORSPACE_REC_2020, ENCFLG_NONE,
    SCM_H264, SCM_HEVC, SCM_HEVC_MAIN10, StreamConfig, VIDEO_FORMAT_AV1_MAIN8,
    VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
};
use nightjar_policy::http::{App, ServerInfo, parse_app_list, xml};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde::{Deserialize, Serialize};

use crate::platform::{SocketFamily, SocketHandle, SocketKind, TizenSockets};

const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_RTSP_RESPONSE_BYTES: usize = 1024 * 1024;

/// Blocking TCP stream implemented over [`TizenSockets`].
pub struct TizenTcpStream<'a, S: TizenSockets> {
    sockets: &'a mut S,
    handle: SocketHandle,
}

impl<'a, S: TizenSockets> TizenTcpStream<'a, S> {
    pub fn connect(sockets: &'a mut S, addr: SocketAddr) -> io::Result<Self> {
        let family = match addr {
            SocketAddr::V4(_) => SocketFamily::Ipv4,
            SocketAddr::V6(_) => SocketFamily::Ipv6,
        };
        let handle = sockets.create(family, SocketKind::Tcp, false)?;
        if let Err(err) = sockets.connect(handle, addr) {
            let _ = sockets.close(handle);
            return Err(err);
        }
        Ok(Self { sockets, handle })
    }
}

impl<S: TizenSockets> Read for TizenTcpStream<'_, S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.sockets.recv(self.handle, buf) {
                Ok(n) => return Ok(n),
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    if !self.sockets.poll_readable(self.handle, 1000)? {
                        return Err(ErrorKind::TimedOut.into());
                    }
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl<S: TizenSockets> Write for TizenTcpStream<'_, S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.sockets.send(self.handle, buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<S: TizenSockets> Drop for TizenTcpStream<'_, S> {
    fn drop(&mut self) {
        let _ = self.sockets.close(self.handle);
    }
}

/// Decoded HTTP/1.1 response.
#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub body: Vec<u8>,
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Reads one HTTP/1.1 response from `stream` (Content-Length, chunked, or EOF).
pub fn read_http_response<R: Read>(stream: &mut R, max_body: usize) -> Result<HttpResponse, HttpError> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];

    let head_end = loop {
        if let Some(at) = find_bytes(&buf, b"\r\n\r\n") {
            break at;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err(HttpError::Malformed("HTTP header too large".into()));
        }
        match stream.read(&mut tmp) {
            Ok(0) => {
                return Err(HttpError::Malformed(
                    "connection closed before HTTP header ended".into(),
                ));
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(err) => return Err(HttpError::Io(err)),
        }
    };

    let head_text = String::from_utf8_lossy(&buf[..head_end]);
    let mut lines = head_text.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|_| version.starts_with("HTTP/1."))
        .ok_or_else(|| HttpError::Malformed(format!("invalid HTTP status line: {status_line}")))?;
    let reason = parts.next().unwrap_or_default().to_owned();

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("Content-Length") {
                content_length = Some(
                    v.parse::<usize>()
                        .map_err(|_| HttpError::Malformed("invalid Content-Length".into()))?,
                );
            } else if k.eq_ignore_ascii_case("Transfer-Encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            }
        }
    }

    let mut body_buf = buf.split_off(head_end + 4);

    let body = if chunked {
        decode_chunked(stream, &mut body_buf, max_body)?
    } else if let Some(expected) = content_length {
        if expected > max_body {
            return Err(HttpError::Malformed("HTTP response exceeds limit".into()));
        }
        while body_buf.len() < expected {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => body_buf.extend_from_slice(&tmp[..n]),
                Err(err) if err.kind() == ErrorKind::UnexpectedEof => break,
                Err(err) => return Err(HttpError::Io(err)),
            }
        }
        body_buf.truncate(expected);
        body_buf
    } else {
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    if body_buf.len() + n > max_body {
                        return Err(HttpError::Malformed("HTTP response exceeds limit".into()));
                    }
                    body_buf.extend_from_slice(&tmp[..n]);
                }
                Err(err) if err.kind() == ErrorKind::UnexpectedEof => break,
                Err(err) => return Err(HttpError::Io(err)),
            }
        }
        body_buf
    };

    Ok(HttpResponse {
        status,
        reason,
        body,
    })
}

fn decode_chunked<R: Read>(
    stream: &mut R,
    buf: &mut Vec<u8>,
    max_body: usize,
) -> Result<Vec<u8>, HttpError> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let crlf = loop {
            if let Some(at) = find_bytes(buf, b"\r\n") {
                break at;
            }
            match stream.read(&mut tmp) {
                Ok(0) => return Err(HttpError::Malformed("truncated chunk header".into())),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(err) => return Err(HttpError::Io(err)),
            }
        };
        let line = String::from_utf8_lossy(&buf[..crlf]);
        let size_str = line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_str, 16)
            .map_err(|_| HttpError::Malformed(format!("invalid chunk size: {size_str}")))?;
        buf.drain(..crlf + 2);
        if size == 0 {
            break;
        }
        if out.len() + size > max_body {
            return Err(HttpError::Malformed("chunked body exceeds limit".into()));
        }
        while buf.len() < size + 2 {
            match stream.read(&mut tmp) {
                Ok(0) => return Err(HttpError::Malformed("truncated chunk body".into())),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(err) => return Err(HttpError::Io(err)),
            }
        }
        out.extend_from_slice(&buf[..size]);
        buf.drain(..size + 2);
    }
    Ok(out)
}

fn format_host_header(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    }
}

fn http_get_plain<S: TizenSockets>(
    sockets: &mut S,
    ip: IpAddr,
    port: u16,
    target: &str,
) -> Result<String, HttpError> {
    let mut tcp = TizenTcpStream::connect(sockets, SocketAddr::new(ip, port))
        .map_err(HttpError::Io)?;
    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Nightjar\r\nConnection: close\r\n\r\n",
        format_host_header(ip, port)
    );
    tcp.write_all(req.as_bytes()).map_err(HttpError::Io)?;
    tcp.flush().map_err(HttpError::Io)?;
    let resp = read_http_response(&mut tcp, MAX_HTTP_BODY_BYTES)?;
    if !(200..=299).contains(&resp.status) {
        return Err(HttpError::Status {
            code: i32::from(resp.status),
            message: resp.reason,
        });
    }
    String::from_utf8(resp.body)
        .map_err(|_| HttpError::Malformed("host HTTP reply is not UTF-8".into()))
}

fn http_get_tls_bytes<S: TizenSockets>(
    sockets: &mut S,
    ip: IpAddr,
    port: u16,
    tls: &Arc<ClientConfig>,
    target: &str,
) -> Result<Vec<u8>, HttpError> {
    let tcp = TizenTcpStream::connect(sockets, SocketAddr::new(ip, port))
        .map_err(HttpError::Io)?;
    let conn = ClientConnection::new(tls.clone(), ServerName::from(ip))
        .map_err(|e| HttpError::Tls(e.to_string()))?;
    let mut stream = StreamOwned::new(conn, tcp);
    let req = format!(
        "GET {target} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Nightjar\r\nConnection: close\r\n\r\n",
        format_host_header(ip, port)
    );
    stream.write_all(req.as_bytes()).map_err(HttpError::Io)?;
    stream.flush().map_err(HttpError::Io)?;
    let resp = read_http_response(&mut stream, MAX_HTTP_BODY_BYTES)?;
    if !(200..=299).contains(&resp.status) {
        return Err(HttpError::Status {
            code: i32::from(resp.status),
            message: resp.reason,
        });
    }
    Ok(resp.body)
}

fn http_get_tls<S: TizenSockets>(
    sockets: &mut S,
    ip: IpAddr,
    port: u16,
    tls: &Arc<ClientConfig>,
    target: &str,
) -> Result<String, HttpError> {
    let body = http_get_tls_bytes(sockets, ip, port, tls, target)?;
    String::from_utf8(body)
        .map_err(|_| HttpError::Malformed("host HTTPS reply is not UTF-8".into()))
}

/// [`PairingTransport`] backed by [`TizenSockets`] + pinned `rustls` HTTPS.
struct TizenPairingTransport<'a, S: TizenSockets> {
    sockets: &'a mut S,
    ip: IpAddr,
    http_port: u16,
    https_port: u16,
    identity: &'a ClientIdentity,
    uuid_seq: u32,
    pinned_tls: Option<Arc<ClientConfig>>,
}

impl<'a, S: TizenSockets> TizenPairingTransport<'a, S> {
    fn next_uuid(&mut self) -> String {
        self.uuid_seq = self.uuid_seq.wrapping_add(1);
        format!(
            "00000000-0000-4000-8000-{:012x}",
            u64::from(self.uuid_seq) ^ 0x4e4a_545a_0000
        )
    }

    fn url(&mut self, path: &str, query: Option<&str>) -> String {
        let uuid = self.next_uuid();
        let base = format!(
            "/{path}?uniqueid={}&uuid={uuid}",
            self.identity.unique_id()
        );
        match query {
            Some(q) if !q.is_empty() => format!("{base}&{q}"),
            _ => base,
        }
    }
}

impl<S: TizenSockets> PairingTransport for TizenPairingTransport<'_, S> {
    fn pair_command(&mut self, query: &str, _read_timeout: bool) -> Result<String, HttpError> {
        let target = self.url("pair", Some(&format!("devicename=roth&updateState=1&{query}")));
        http_get_plain(self.sockets, self.ip, self.http_port, &target)
    }

    fn pair_challenge(&mut self) -> Result<String, HttpError> {
        let tls = self
            .pinned_tls
            .clone()
            .ok_or_else(|| HttpError::Malformed("server certificate not pinned".into()))?;
        let target = self.url("pair", Some("devicename=roth&updateState=1&phrase=pairchallenge"));
        http_get_tls(self.sockets, self.ip, self.https_port, &tls, &target)
    }

    fn pin_server_certificate(&mut self, der_bytes: &[u8]) -> Result<(), HttpError> {
        let tls = pinned_tls_config(
            der_bytes,
            self.identity.certificate_der(),
            self.identity.private_key_pkcs8(),
        )?;
        self.pinned_tls = Some(tls);
        Ok(())
    }

    fn unpair(&mut self) -> Result<(), HttpError> {
        let Some(tls) = self.pinned_tls.clone() else {
            return Ok(());
        };
        let target = self.url("unpair", None);
        let _ = http_get_tls(self.sockets, self.ip, self.https_port, &tls, &target);
        Ok(())
    }

    fn cancel_pairing(&mut self) -> Result<(), HttpError> {
        let target = self.url("unpair", None);
        let _ = http_get_plain(self.sockets, self.ip, self.http_port, &target);
        Ok(())
    }
}

/// Request payload for `nj_host_pair`.
#[derive(Debug, Deserialize)]
pub struct PairRequest {
    pub host_ip: String,
    pub http_port: u16,
    pub https_port: Option<u16>,
    pub pin: String,
    pub passphrase: Option<String>,
    pub unique_id: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
}

/// Response payload for `nj_host_pair`.
#[derive(Debug, Serialize)]
pub struct PairResponse {
    pub status: String,
    pub server_certificate_pem: Option<String>,
    pub server_cert_sha256: Option<String>,
    pub detail: Option<String>,
}

/// Runs the 5-step Moonlight pairing handshake against a host over [`TizenSockets`].
pub fn pair_with_host<S: TizenSockets>(
    sockets: &mut S,
    req: &PairRequest,
) -> Result<PairResponse, String> {
    let ip: IpAddr = req
        .host_ip
        .parse()
        .map_err(|e| format!("invalid host IP {}: {e}", req.host_ip))?;
    let identity = ClientIdentity::from_pem(
        req.unique_id.clone(),
        &req.certificate_pem,
        &req.private_key_pem,
    )
    .map_err(|e| format!("invalid client identity: {e}"))?;

    // Discover HTTPS port via HTTP /serverinfo when caller omitted https_port.
    let https_port = match req.https_port {
        Some(p) => p,
        None => {
            let target = format!(
                "/serverinfo?uniqueid={}&uuid=00000000-0000-4000-8000-4e4a545a0000",
                identity.unique_id()
            );
            let xml = http_get_plain(sockets, ip, req.http_port, &target)
                .map_err(|e| format!("serverinfo before pair failed: {e}"))?;
            ServerInfo::parse(&xml, req.http_port)
                .map_err(|e| format!("serverinfo parse failed: {e}"))?
                .https_port
        }
    };

    let mut transport = TizenPairingTransport {
        sockets,
        ip,
        http_port: req.http_port,
        https_port,
        identity: &identity,
        uuid_seq: 1,
        pinned_tls: None,
    };

    let outcome = gamestream_pair(
        &mut transport,
        &identity,
        &req.pin,
        req.passphrase.as_deref(),
    )
    .map_err(|e| format!("pairing transport error: {e}"))?;

    Ok(match outcome {
        PairResult::Paired {
            server_certificate_pem,
        } => {
            let sha = der::certificate_sha256_pem(&server_certificate_pem)
                .map(|digest| der::hex_encode(&digest));
            PairResponse {
                status: "paired".into(),
                server_certificate_pem: Some(server_certificate_pem),
                server_cert_sha256: sha,
                detail: None,
            }
        }
        PairResult::PinWrong => PairResponse {
            status: "pin_wrong".into(),
            server_certificate_pem: None,
            server_cert_sha256: None,
            detail: Some("wrong PIN".into()),
        },
        PairResult::AlreadyInProgress => PairResponse {
            status: "already_in_progress".into(),
            server_certificate_pem: None,
            server_cert_sha256: None,
            detail: Some("another pairing is already in progress".into()),
        },
        PairResult::Failed(fail) => PairResponse {
            status: "failed".into(),
            server_certificate_pem: None,
            server_cert_sha256: None,
            detail: Some(match fail {
                PairFailure::Declined(step) => format!("declined at {step:?}"),
                PairFailure::ServerSignature => "server certificate signature invalid".into(),
            }),
        },
    })
}

/// Request payload for `nj_host_connect`.
#[derive(Debug, Deserialize)]
pub struct ConnectRequest {
    pub host_ip: String,
    pub http_port: u16,
    pub https_port: u16,
    pub unique_id: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
    pub server_certificate_pem: String,
    pub launch_app_id: Option<i32>,
    pub resume: Option<bool>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub fps: Option<i32>,
    pub bitrate_kbps: Option<i32>,
    pub hdr: Option<bool>,
    pub codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub run_rtsp: Option<bool>,
}

/// App entry returned to JS after `/applist`.
#[derive(Debug, Serialize)]
pub struct AppSummary {
    pub id: i32,
    pub title: String,
    pub hdr_supported: bool,
}

/// Negotiated RTSP summary returned to JS after `Handshake`.
#[derive(Debug, Serialize)]
pub struct RtspSummary {
    pub session_url: String,
    pub session_id: String,
    pub video_port: u16,
    pub audio_port: u16,
    pub control_port: u16,
    pub negotiated_video_format: u32,
    pub encryption_enabled: u32,
    pub cipher_choice: u8,
    pub feature_flags: u32,
    pub control_connect_data: u32,
    pub audio_packet_duration_ms: u8,
    pub rikey_hex: String,
    pub rikeyid: i32,
    pub video_ping_hex: Option<String>,
    pub audio_ping_hex: Option<String>,
}

/// Response payload for `nj_host_connect`.
#[derive(Debug, Serialize)]
pub struct ConnectResponse {
    pub hostname: String,
    pub app_version: String,
    pub https_port: u16,
    pub paired: bool,
    pub current_game: i32,
    pub server_codec_mode_support: u32,
    pub apps: Vec<AppSummary>,
    pub rtsp: Option<RtspSummary>,
}

/// Request payload for `nj_host_app_asset`.
#[derive(Debug, Deserialize)]
pub struct AppAssetRequest {
    pub host_ip: String,
    pub https_port: u16,
    pub unique_id: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
    pub server_certificate_pem: String,
    pub app_id: i32,
}

/// Request payload for `nj_host_cancel`.
#[derive(Debug, Deserialize)]
pub struct CancelRequest {
    pub host_ip: String,
    pub https_port: u16,
    pub unique_id: String,
    pub certificate_pem: String,
    pub private_key_pem: String,
    pub server_certificate_pem: String,
}

#[derive(Debug, Serialize)]
pub struct CancelResponse {
    pub cancelled: bool,
}

fn rtsp_exchange_over_tizen<S: TizenSockets>(
    sockets: &mut S,
    addr: SocketAddr,
    request: &[u8],
) -> Result<Vec<u8>, String> {
    let mut tcp = TizenTcpStream::connect(sockets, addr)
        .map_err(|e| format!("RTSP TCP connect to {addr} failed: {e}"))?;
    tcp.write_all(request)
        .map_err(|e| format!("RTSP write failed: {e}"))?;
    tcp.flush().map_err(|e| format!("RTSP flush failed: {e}"))?;

    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match tcp.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                if out.len() + n > MAX_RTSP_RESPONSE_BYTES {
                    return Err("RTSP response exceeded maximum size".into());
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(out),
            Err(e) => return Err(format!("RTSP read failed: {e}")),
        }
    }
}

/// Connects to a paired host over pinned mutual-TLS HTTPS, reads `/serverinfo`
/// and `/applist`, and optionally runs `/launch` + the full RTSP `Handshake`.
pub fn connect_and_handshake<S: TizenSockets>(
    sockets: &mut S,
    req: &ConnectRequest,
) -> Result<ConnectResponse, String> {
    let ip: IpAddr = req
        .host_ip
        .parse()
        .map_err(|e| format!("invalid host IP {}: {e}", req.host_ip))?;
    let identity = ClientIdentity::from_pem(
        req.unique_id.clone(),
        &req.certificate_pem,
        &req.private_key_pem,
    )
    .map_err(|e| format!("invalid client identity: {e}"))?;
    let server_der = der::pem_decode_certificate(&req.server_certificate_pem)
        .map_err(|e| format!("invalid server certificate PEM: {e}"))?;
    let tls = pinned_tls_config(
        &server_der,
        identity.certificate_der(),
        identity.private_key_pkcs8(),
    )
    .map_err(|e| format!("TLS config failed: {e}"))?;

    let uid = identity.unique_id();
    let info_xml = http_get_tls(
        sockets,
        ip,
        req.https_port,
        &tls,
        &format!("/serverinfo?uniqueid={uid}&uuid=00000000-0000-4000-8000-4e4a545a0101"),
    )
    .map_err(|e| format!("HTTPS /serverinfo failed: {e}"))?;
    let info = ServerInfo::parse(&info_xml, req.http_port)
        .map_err(|e| format!("ServerInfo::parse failed: {e}"))?;

    let apps_xml = http_get_tls(
        sockets,
        ip,
        req.https_port,
        &tls,
        &format!("/applist?uniqueid={uid}&uuid=00000000-0000-4000-8000-4e4a545a0102"),
    )
    .map_err(|e| format!("HTTPS /applist failed: {e}"))?;
    let parsed_apps: Vec<App> = parse_app_list(&apps_xml, &info.capabilities)
        .map_err(|e| format!("parse_app_list failed: {e}"))?;
    let apps: Vec<AppSummary> = parsed_apps
        .into_iter()
        .map(|a| AppSummary {
            id: a.id,
            title: a.name,
            hdr_supported: a.hdr_supported,
        })
        .collect();
    let app_version = match &info.protocol {
        nightjar_policy::http::HostProtocol::GameStream(gs) => {
            gs.app_version.as_deref().unwrap_or("7.1.431.-1").to_owned()
        }
    };

    let rtsp = if let Some(app_id) = req.launch_app_id {
        let width = req.width.unwrap_or(1920);
        let height = req.height.unwrap_or(1080);
        let fps = req.fps.unwrap_or(60);
        let bitrate = req.bitrate_kbps.unwrap_or(20_000);
        let rikey: [u8; 16] = *b"nightjar-tizen-1";
        let rikey_hex = der::hex_encode(&rikey);
        let rikeyid: i32 = 17;

        let endpoint = if req.resume.unwrap_or(false) {
            "resume"
        } else {
            "launch"
        };
        let hdr_enabled = req.hdr.unwrap_or(false);
        let audio_ch = req.audio_channels.unwrap_or(2);
        let (surround_info, audio_cfg) = match audio_ch {
            6 => (4128774u32, AudioConfiguration::SURROUND_51),
            8 => (16711688u32, AudioConfiguration::SURROUND_71),
            _ => (196610u32, AudioConfiguration::STEREO),
        };
        let hdr_param = if hdr_enabled { "&hdrMode=1" } else { "" };
        let launch_target = format!(
            "/{endpoint}?uniqueid={uid}&uuid=00000000-0000-4000-8000-4e4a545a0103\
             &appid={app_id}&mode={width}x{height}x{fps}&additionalStates=1&sops=0\
             &rikey={rikey_hex}&rikeyid={rikeyid}&localAudioPlayMode=0\
             &surroundAudioInfo={surround_info}{hdr_param}&remoteControllersBitmap=0&gcmap=0"
        );
        let launch_xml = http_get_tls(sockets, ip, req.https_port, &tls, &launch_target)
            .map_err(|e| format!("HTTPS /{endpoint} failed: {e}"))?;
        let root = xml::parse_reply(&launch_xml)
            .map_err(|e| format!("/{endpoint} XML parse failed: {e}"))?;
        let session_url = root
            .find_text("sessionUrl0")
            .ok_or_else(|| format!("/{endpoint} missing sessionUrl0: {launch_xml}"))?;

        if req.run_rtsp.unwrap_or(true) {
            let formats = match req.codec.as_deref().unwrap_or("Automatic") {
                "H.264" => VIDEO_FORMAT_H264,
                "HEVC" => {
                    if hdr_enabled {
                        VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_H264
                    } else {
                        VIDEO_FORMAT_H265 | VIDEO_FORMAT_H264
                    }
                }
                "AV1" => {
                    if hdr_enabled {
                        VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_AV1_MAIN10 | VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_H264
                    } else {
                        VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_H264
                    }
                }
                _ => {
                    if hdr_enabled {
                        VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_AV1_MAIN10
                    } else {
                        VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8
                    }
                }
            };
            let mut stream_cfg = StreamConfig::default();
            stream_cfg.width = width;
            stream_cfg.height = height;
            stream_cfg.fps = fps;
            stream_cfg.bitrate_kbps = bitrate;
            stream_cfg.packet_size = 1024;
            stream_cfg.supported_video_formats = formats;
            stream_cfg.color_space = if hdr_enabled {
                COLORSPACE_REC_2020
            } else {
                COLORSPACE_REC_709
            };
            stream_cfg.color_range = COLOR_RANGE_LIMITED;
            stream_cfg.encryption_flags = ENCFLG_NONE;
            stream_cfg.audio = audio_cfg;
            stream_cfg.remote_input_aes_key = rikey;
            stream_cfg.remote_input_aes_iv = {
                let mut iv = [0u8; 16];
                iv[..4].copy_from_slice(&rikeyid.to_be_bytes());
                iv
            };

            let scm = if info.server_codec_mode_support != 0 {
                info.server_codec_mode_support
            } else {
                SCM_H264 | SCM_HEVC | SCM_HEVC_MAIN10
            };

            let mut handshake = Handshake::new(HandshakeParams {
                address: ip,
                app_version: app_version.clone(),
                server_codec_mode_support: scm,
                rtsp_session_url: Some(session_url.clone()),
                config: stream_cfg,
            })
            .map_err(|e| format!("Handshake::new failed: {e}"))?;

            let rtsp_addr = SocketAddr::new(ip, handshake.rtsp_port());
            while let Some(raw_req) = handshake
                .next_request()
                .map_err(|e| format!("Handshake::next_request failed: {e}"))?
            {
                let raw_resp = rtsp_exchange_over_tizen(sockets, rtsp_addr, &raw_req)?;
                handshake
                    .handle_response(&raw_resp)
                    .map_err(|e| format!("Handshake::handle_response failed: {e}"))?;
            }
            let outcome: RtspOutcome = handshake
                .finish()
                .map_err(|e| format!("Handshake::finish failed: {e}"))?;

            Some(RtspSummary {
                session_url,
                session_id: outcome.session_id,
                video_port: outcome.video_port,
                audio_port: outcome.audio_port,
                control_port: outcome.control_port,
                negotiated_video_format: outcome.negotiated_video_format,
                encryption_enabled: outcome.encryption_enabled,
                cipher_choice: outcome.cipher_choice,
                feature_flags: outcome.sunshine_feature_flags,
                control_connect_data: outcome.control_connect_data,
                audio_packet_duration_ms: outcome.audio_packet_duration_ms,
                rikey_hex,
                rikeyid,
                video_ping_hex: outcome.video_ping_payload.map(|p| der::hex_encode(&p)),
                audio_ping_hex: outcome.audio_ping_payload.map(|p| der::hex_encode(&p)),
            })
        } else {
            Some(RtspSummary {
                session_url,
                session_id: String::new(),
                video_port: 0,
                audio_port: 0,
                control_port: 0,
                negotiated_video_format: 0,
                encryption_enabled: 0,
                cipher_choice: 0,
                feature_flags: 0,
                control_connect_data: 0,
                audio_packet_duration_ms: 5,
                rikey_hex,
                rikeyid,
                video_ping_hex: None,
                audio_ping_hex: None,
            })
        }
    } else {
        None
    };

    Ok(ConnectResponse {
        hostname: info.hostname,
        app_version,
        https_port: info.https_port,
        paired: info.paired,
        current_game: info.current_game,
        server_codec_mode_support: info.server_codec_mode_support,
        apps,
        rtsp,
    })
}

/// Fetches an app's cover art bytes (`/appasset`) over pinned mutual-TLS HTTPS.
pub fn fetch_app_asset<S: TizenSockets>(
    sockets: &mut S,
    req: &AppAssetRequest,
) -> Result<Vec<u8>, String> {
    let ip: IpAddr = req
        .host_ip
        .parse()
        .map_err(|e| format!("invalid host IP {}: {e}", req.host_ip))?;
    let identity = ClientIdentity::from_pem(
        req.unique_id.clone(),
        &req.certificate_pem,
        &req.private_key_pem,
    )
    .map_err(|e| format!("invalid client identity: {e}"))?;
    let server_der = der::pem_decode_certificate(&req.server_certificate_pem)
        .map_err(|e| format!("invalid server certificate PEM: {e}"))?;
    let tls = pinned_tls_config(
        &server_der,
        identity.certificate_der(),
        identity.private_key_pkcs8(),
    )
    .map_err(|e| format!("TLS config failed: {e}"))?;
    let target = format!(
        "/appasset?uniqueid={}&uuid=00000000-0000-4000-8000-4e4a545a0104&appid={}&AssetType=2&AssetIdx=0",
        identity.unique_id(),
        req.app_id
    );
    http_get_tls_bytes(sockets, ip, req.https_port, &tls, &target)
        .map_err(|e| format!("HTTPS /appasset failed: {e}"))
}

/// Quits the currently running game on the host (`/cancel`) over pinned mutual-TLS HTTPS.
pub fn cancel_game<S: TizenSockets>(
    sockets: &mut S,
    req: &CancelRequest,
) -> Result<CancelResponse, String> {
    let ip: IpAddr = req
        .host_ip
        .parse()
        .map_err(|e| format!("invalid host IP {}: {e}", req.host_ip))?;
    let identity = ClientIdentity::from_pem(
        req.unique_id.clone(),
        &req.certificate_pem,
        &req.private_key_pem,
    )
    .map_err(|e| format!("invalid client identity: {e}"))?;
    let server_der = der::pem_decode_certificate(&req.server_certificate_pem)
        .map_err(|e| format!("invalid server certificate PEM: {e}"))?;
    let tls = pinned_tls_config(
        &server_der,
        identity.certificate_der(),
        identity.private_key_pkcs8(),
    )
    .map_err(|e| format!("TLS config failed: {e}"))?;
    let target = format!(
        "/cancel?uniqueid={}&uuid=00000000-0000-4000-8000-4e4a545a0105",
        identity.unique_id()
    );
    let body = http_get_tls(sockets, ip, req.https_port, &tls, &target)
        .map_err(|e| format!("HTTPS /cancel failed: {e}"))?;
    let cancelled = xml::parse_reply(&body)
        .ok()
        .and_then(|r| r.find_text("cancel"))
        .is_some_and(|v| v == "1");
    Ok(CancelResponse { cancelled })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_content_length_and_chunked_http_responses() {
        let mut plain = Cursor::new(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
        );
        let resp = read_http_response(&mut plain, 1024).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"hello");

        let mut chunked = Cursor::new(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"
                .to_vec(),
        );
        let resp2 = read_http_response(&mut chunked, 1024).unwrap();
        assert_eq!(resp2.status, 200);
        assert_eq!(resp2.body, b"hello world");
    }
}
