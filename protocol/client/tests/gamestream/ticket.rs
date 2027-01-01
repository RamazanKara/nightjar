//! A successful page measurement is private state. Seed only that state, then
//! observe the public launch method through the existing TLS test listener.
use super::{read_head_only, tls_host};
use crate::http::{HostClient, LaunchRequest, ServerInfo, identity, rate_check};
use nightjar_policy::rate_check::AutoRate;
use std::{io::Write, sync::Arc};

#[path = "request.rs"]
mod request;
#[path = "check.rs"]
mod snapshot;

#[test]
fn gamestream_rate_ticket() {
    let (port, _, server) = tls_host(|mut socket| {
        let request = read_head_only(&mut socket);
        let xml = r#"<root status_code="200"><gamesession>1</gamesession></root>"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
            xml.len()
        ).unwrap();
        socket.flush().unwrap();
        request
    });
    let id = Arc::new(identity::tests::fixture());
    let pc = HostClient::new("127.0.0.1", 1, id.clone())
        .unwrap()
        .with_https_port(port)
        .with_server_certificate_pem(id.certificate_pem())
        .unwrap();
    let info = ServerInfo::parse(
        r#"<root status_code="200"><hostname>PC</hostname><uniqueid>PC-42</uniqueid><appversion>7.1.431.-1</appversion><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state><currentgame>0</currentgame><AutoRateCheckVersion>1</AutoRateCheckVersion></root>"#, 47989
    ).unwrap();
    let plan = AutoRate {
        wanted_kbps: 28284,
        path: "fixture".into(),
        link_mbps: 1000,
        ..Default::default()
    };
    rate_check::measured_for_test(&pc, &plan, "00112233445566778899aabbccddeeff");
    pc.launch(
        &LaunchRequest {
            app_id: 42,
            auto_rate: Some(plan),
            ..Default::default()
        },
        &info,
    )
    .unwrap();
    let head = request::head(&server.join().unwrap(), port);
    assert!(head.contains("&rlAutoRateTicket="));
    snapshot::check("launch/ticket", head.split_inclusive('\n').next().unwrap());
}
