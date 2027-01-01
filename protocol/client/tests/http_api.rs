//! Loopback HTTPS integration tests for the optional host APIs (`host_api`) and
//! the Rubylight native API v1 (`native_api`), linked as one test binary with
//! shared TLS identities, loopback listener, and request helpers.

use nightjar_core::http::{ClientIdentity, HostClient};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, OnceLock};

fn client_identity() -> Arc<ClientIdentity> {
    static ID: OnceLock<Arc<ClientIdentity>> = OnceLock::new();
    ID.get_or_init(|| {
        Arc::new(
            ClientIdentity::from_pem(
                "0123456789abcdef",
                include_str!("fixtures/tls/client.pem"),
                include_str!("fixtures/tls/client.key"),
            )
            .unwrap(),
        )
    })
    .clone()
}

fn host_identity() -> &'static ClientIdentity {
    static ID: OnceLock<ClientIdentity> = OnceLock::new();
    ID.get_or_init(|| {
        ClientIdentity::from_pem(
            "fedcba9876543210",
            include_str!("fixtures/tls/host.pem"),
            include_str!("fixtures/tls/host.key"),
        )
        .unwrap()
    })
}

fn other_host_identity() -> &'static ClientIdentity {
    static ID: OnceLock<ClientIdentity> = OnceLock::new();
    ID.get_or_init(|| {
        ClientIdentity::from_pem(
            "1122334455667788",
            include_str!("fixtures/tls/other.pem"),
            include_str!("fixtures/tls/other.key"),
        )
        .unwrap()
    })
}

/// A mock HTTP reply written over the loopback TLS connection.
struct Reply {
    status: u16,
    content_type: &'static str,
    cache_control: Option<&'static str>,
    body: Vec<u8>,
}

/// One request captured by [`MockHost`].
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    query: String,
    head: String,
    content_type: Option<String>,
    body: Vec<u8>,
    client_certificate: Option<Vec<u8>>,
    handshake: Option<rustls::HandshakeKind>,
}

/// Per-server options preserving the behavioral differences between host API and
/// native API test harnesses.
struct ServerOptions {
    mandatory_client_cert: bool,
    read_body: bool,
    ignore_write_errors: bool,
}

struct MockHost {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

#[derive(Debug)]
struct AcceptAnyClientCert {
    provider: Arc<rustls::crypto::CryptoProvider>,
    mandatory: bool,
}

impl rustls::server::danger::ClientCertVerifier for AcceptAnyClientCert {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        Ok(rustls::server::danger::ClientCertVerified::assertion())
    }
    fn client_auth_mandatory(&self) -> bool {
        self.mandatory
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

struct ParsedRequest {
    head: String,
    method: String,
    target: String,
    content_type: Option<String>,
    body: Vec<u8>,
}

fn read_head(stream: &mut impl Read) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    String::from_utf8(head).ok()
}

fn header_value(head: &str, prefix: &str) -> Option<String> {
    head.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .map(|v| v.trim().to_owned())
}

fn read_request(stream: &mut impl Read, read_body: bool) -> Option<ParsedRequest> {
    let head = read_head(stream)?;
    let mut words = head.split(' ');
    let method = words.next()?.to_owned();
    let target = words.next()?.to_owned();
    let content_type = header_value(&head, "Content-Type: ");
    let body = if read_body {
        let len = header_value(&head, "Content-Length: ").map_or(0, |n| n.parse().unwrap());
        let mut body = vec![0; len];
        stream.read_exact(&mut body).unwrap();
        body
    } else {
        Vec::new()
    };
    Some(ParsedRequest {
        head,
        method,
        target,
        content_type,
        body,
    })
}

fn tls_server_config(
    identity: &ClientIdentity,
    mandatory_client_cert: bool,
) -> Arc<rustls::ServerConfig> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Arc::new(
        rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(Arc::new(AcceptAnyClientCert {
                provider,
                mandatory: mandatory_client_cert,
            }))
            .with_single_cert(
                vec![
                    CertificateDer::from_pem_slice(identity.certificate_pem().as_bytes()).unwrap(),
                ],
                PrivateKeyDer::from_pem_slice(identity.private_key_pem().as_bytes()).unwrap(),
            )
            .unwrap(),
    )
}

fn serve_tls(
    identity: &ClientIdentity,
    options: ServerOptions,
    handler: impl Fn(&str, &str, &[u8]) -> Reply + Send + 'static,
) -> MockHost {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = tls_server_config(identity, options.mandatory_client_cert);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream.unwrap());
            let Some(request) = read_request(&mut tls, options.read_body) else {
                continue;
            };
            let (path, query) = request
                .target
                .split_once('?')
                .unwrap_or((&request.target, ""));
            let client_certificate = tls
                .conn
                .peer_certificates()
                .and_then(|c| c.first())
                .map(|c| c.to_vec());
            log.lock().unwrap().push(Seen {
                method: request.method.clone(),
                path: path.to_owned(),
                query: query.to_owned(),
                head: request.head,
                content_type: request.content_type,
                body: request.body.clone(),
                client_certificate,
                handshake: tls.conn.handshake_kind(),
            });
            let reply = handler(&request.method, path, &request.body);
            let cache_line = match reply.cache_control {
                Some(value) => format!("Cache-Control: {value}\r\n"),
                None => String::new(),
            };
            let head = format!(
                "HTTP/1.1 {} Status\r\nContent-Type: {}\r\n{cache_line}Content-Length: {}\r\nConnection: close\r\n\r\n",
                reply.status,
                reply.content_type,
                reply.body.len()
            );
            if options.ignore_write_errors {
                let _ = tls.write_all(head.as_bytes());
                let _ = tls.write_all(&reply.body);
            } else {
                tls.write_all(head.as_bytes()).unwrap();
                tls.write_all(&reply.body).unwrap();
            }
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    MockHost { port, seen }
}

fn paired_client(host: &MockHost) -> HostClient {
    HostClient::new("127.0.0.1", 1, client_identity())
        .unwrap()
        .with_https_port(host.port)
        .with_server_certificate_pem(host_identity().certificate_pem())
        .unwrap()
}

#[path = "gamestream/http.rs"]
mod gamestream_http;
#[path = "gamestream/rtsp.rs"]
mod gamestream_rtsp;
#[path = "http_api/host_api.rs"]
mod host_api;
#[path = "http_api/native_api.rs"]
mod native_api;
#[path = "gamestream/request.rs"]
mod request;
#[path = "gamestream/check.rs"]
mod snapshot;
