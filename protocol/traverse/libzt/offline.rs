//! Exercise the real SDK in an isolated, offline environment. See README.md.

use super::*;
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "linux")]
fn require_offline() {
    let interfaces = std::fs::read_to_string("/proc/net/dev").unwrap();
    let mut names = interfaces.lines().skip(2);
    assert!(names.next().unwrap().trim_start().starts_with("lo:"));
    assert!(names.next().is_none());
}

#[cfg(target_os = "windows")]
fn require_offline() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetACP() -> u32;
    }
    // SAFETY: GetACP takes no arguments and returns a code page identifier.
    println!("Windows ANSI code page {} (65001 uses UTF-8)", unsafe {
        GetACP()
    });
}

#[cfg(target_os = "windows")]
pub(super) unsafe fn disable_tcp_relay(api: &Api) -> io::Result<()> {
    // SAFETY: the pinned DLL exposes this C API for use before node startup.
    unsafe {
        let disable = api
            ._library
            .get::<unsafe extern "C" fn(i32) -> i32>(b"zts_init_allow_tcp_relay")
            .map_err(Error::other)?;
        check("disable TCP relay", disable(0))?;
    }
    Ok(())
}

#[test]
#[ignore = "requires the pinned libzt and an isolated offline runner"]
fn isolated_libzt() {
    require_offline();
    let root = PathBuf::from(std::env::var_os("LIBZT_TEST_STATE").unwrap());
    assert!(root.is_absolute() && root.read_dir().unwrap().next().is_none());
    let state = root.join("René-東京");
    std::fs::create_dir(&state).unwrap();
    let config = Config {
        library: std::env::var_os("LIBZT_TEST_SDK").unwrap().into(),
        state,
        network: "1234567890abcdef".to_owned(),
        #[cfg(target_os = "windows")]
        planet: Some(std::env::var_os("LIBZT_TEST_PLANET").unwrap().into()),
        #[cfg(target_os = "linux")]
        planet: None,
        accept_routes: Default::default(),
        hostname: "nightjar".into(),
        stop: Arc::new(AtomicBool::new(false)),
        port: 0,
        refresh_login: Default::default(),
        login_seq: Default::default(),
    };
    #[cfg(target_os = "windows")]
    check_socket_abi(&config.library).unwrap();
    let (mut node, id) = start(&config).unwrap();

    assert!(config.state.join("identity.secret").is_file());
    assert!(acquire(&config.library).is_err());
    node.join(network_id(&config.network).unwrap()).unwrap();
    let assignment = Assignment {
        ip: Ipv4Addr::new(192, 0, 2, 1),
        prefix: 24,
    };
    let second = Config {
        network: "1234567890abcdee".to_owned(),
        state: root.join("second"),
        ..config.clone()
    };
    std::fs::create_dir(&second.state).unwrap();
    let (mut other, other_id) = start(&second).unwrap();
    assert_eq!(id, other_id);
    other.join(network_id(&second.network).unwrap()).unwrap();
    assert!(node.assignment().unwrap().is_none());
    drop(other);
    std::fs::remove_dir_all(&second.state).unwrap();
    let socket = Socket::bind(node, assignment, 0, Default::default(), None).unwrap();
    assert!(!socket.healthy(), "offline join cannot authorize a socket");
    let bound = socket.local_addr().unwrap();
    assert_eq!(bound.ip(), assignment.ip);
    assert_ne!(bound.port(), 0);
    // No v6 carrier, even with an advertised ::/0 default.
    assert_eq!(
        socket
            .send_to(b"probe", "[2001:db8::1]:1234".parse().unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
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
    std::fs::remove_dir_all(&config.state).unwrap();
    assert!(
        root.read_dir().unwrap().next().is_none(),
        "unexpected alternate state directory"
    );
}
