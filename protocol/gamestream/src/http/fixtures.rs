//! A paired loopback PC used by HTTP and protocol tests.
use std::sync::Arc;
use super::*;
use std::io::{Read, Write};

/// Call `send` with each request head and the connection on which to send the answer.
pub fn https_host_that_sends(
    bind: std::net::Ipv4Addr,
    requests: usize,
    send: impl Fn(&str, &mut dyn std::io::Write) -> std::io::Result<()> + Send + 'static,
) -> (HostClient, std::thread::JoinHandle<()>) {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let identity = Arc::new(identity::tests::fixture());
    let certificate = identity.certificate_der().to_vec();
    let key = PrivatePkcs8KeyDer::from(identity.private_key_pkcs8().to_vec());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.clone())],
            PrivateKeyDer::Pkcs8(key),
        )
        .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind((bind, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for _ in 0..requests {
            let (socket, source) = listener.accept().unwrap();
            if !bind.is_loopback() {
                let peer = rubylight_traverse::host::pairing_peer(source);
                assert!(rubylight_traverse::peers::is_tunnelled(peer));
            }
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket);
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                tls.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            // A client that gave up has closed: its own result says so.
            let _ = send(&String::from_utf8_lossy(&head), &mut tls);
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    let client = HostClient::new(&bind.to_string(), 47989, identity)
        .unwrap()
        .with_https_port(port);
    client.pin_server_certificate_der(Some(certificate));
    (client, server)
}
