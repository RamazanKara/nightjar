//! Exercise the real SDK in an empty Linux network namespace. See README.md.

use super::*;
use std::sync::atomic::AtomicBool;

#[test]
#[ignore = "requires the pinned libzt and an isolated network namespace"]
fn isolated_libzt() {
    let interfaces = std::fs::read_to_string("/proc/net/dev").unwrap();
    let mut names = interfaces.lines().skip(2);
    assert!(names.next().unwrap().trim_start().starts_with("lo:"));
    assert!(names.next().is_none());
    let config = Config {
        library: std::env::var_os("LIBZT_TEST_SDK").unwrap().into(),
        state: std::env::var_os("LIBZT_TEST_STATE").unwrap().into(),
        network: "1234567890abcdef".to_owned(),
        planet: None,
        accept_routes: false,
        stop: Arc::new(AtomicBool::new(false)),
        port: 0,
    };
    let (mut node, id) = start(&config).unwrap();
    assert!(acquire(&config.library).is_err());
    node.join(network_id(&config.network).unwrap()).unwrap();
    let assignment = Assignment {
        ip: Ipv4Addr::new(192, 0, 2, 1),
        prefix: 24,
    };
    let socket = Socket::bind(node, assignment, 0, false).unwrap();
    assert!(!socket.healthy(), "offline join cannot authorize a socket");
    let bound = socket.local_addr().unwrap();
    assert_eq!(bound.ip(), assignment.ip);
    assert_ne!(bound.port(), 0);
    let remote = SocketAddr::from(([198, 51, 100, 1], 1234));
    assert_eq!(
        socket.send_to(b"probe", remote).unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        socket.recv_from(&mut [0; 32]).unwrap_err().kind(),
        ErrorKind::TimedOut
    );
    drop(socket);

    let result = open(&config, &|status| {
        let Status::Approve(value) = status else {
            panic!("expected approval status")
        };
        assert_eq!(value, format!("{id:010x}"));
        config.stop.store(true, Ordering::Release);
    });
    assert!(matches!(result, Err(e) if e.kind() == ErrorKind::Interrupted));
    assert!(config.state.join("identity.secret").is_file());
    assert!(matches!(start(&config), Err(e) if e.kind() == ErrorKind::Interrupted));
    assert!(acquire(&config.library).is_ok());
}
