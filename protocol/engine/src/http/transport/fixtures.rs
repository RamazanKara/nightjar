//! Loopback HTTP and TLS servers for client tests.
use super::*;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// A plain-TCP host that hands its one connection to `serve`, which returns what it got.
#[doc(hidden)]
pub fn host<T: Send + 'static>(
    serve: impl FnOnce(std::net::TcpStream) -> T + Send + 'static,
) -> (u16, std::thread::JoinHandle<T>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (
        port,
        std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            serve(socket)
        }),
    )
}

#[doc(hidden)]
pub fn read_head_only(socket: &mut impl Read) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

/// A TLS host with the test identity's certificate, and the client config that pins it.
#[doc(hidden)]
pub fn tls_host<T: Send + 'static>(
    serve: impl FnOnce(StreamOwned<rustls::ServerConnection, std::net::TcpStream>) -> T + Send + 'static,
) -> (u16, Arc<ClientConfig>, std::thread::JoinHandle<T>) {
    let identity = crate::http::identity::tests::fixture();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(identity.certificate_der().to_vec())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            identity.private_key_pkcs8().to_vec(),
        )),
    )
    .unwrap();
    let client = tls_config(
        identity.certificate_der(),
        identity.certificate_der(),
        identity.private_key_pkcs8(),
    )
    .unwrap();
    let (port, server) = host(move |socket| {
        let mut tls = StreamOwned::new(
            rustls::ServerConnection::new(Arc::new(config)).unwrap(),
            socket,
        );
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).unwrap();
        }
        serve(tls)
    });
    (port, client, server)
}
