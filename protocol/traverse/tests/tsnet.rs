//! Paired Internet Play across two isolated tsnet processes. Run via TestPairedInternetPlay.
#![cfg(target_os = "linux")]

use rubylight_traverse::{
    client::{ClientConfig, ClientTunnel, Status},
    host::{Device, HostConfig, HostService},
    overlay::{self, Destination},
    path::Path,
    record::Ports,
    tunnel::{Protocol, local_end},
};
use std::{
    env,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const SECRET: [u8; 32] = [0x56; 32];
const PORTS: Ports = Ports {
    http: 47989,
    https: 47984,
    rtsp: 48010,
    video: 47998,
    audio: 48000,
    control: 47999,
    mic: 48002,
};
const FRAMES: u8 = 120;

fn socket(port: u16) -> UdpSocket {
    let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    udp
}

fn online() {
    let until = Instant::now() + Duration::from_secs(35);
    while overlay::destinations()[0].is_null() {
        assert!(Instant::now() < until, "tsnet failed to come online");
        thread::sleep(Duration::from_millis(100));
    }
}

fn host() {
    let video = socket(PORTS.video);
    let input = socket(PORTS.control);
    let service = HostService::start(HostConfig {
        ports: PORTS,
        service: Ipv4Addr::LOCALHOST.into(),
        per_device_source: true,
        bind: (Ipv4Addr::LOCALHOST, 0).into(),
        local_ipv6: vec![],
        stun_servers: vec![],
        bootstrap: vec![],
    })
    .unwrap();
    let device = Device {
        id: "client".into(),
        name: "test".into(),
        secret: SECRET,
    };
    service.set_devices_with_networks(vec![device], &["client".into()]);
    service.listen_on_networks();
    video
        .set_read_timeout(Some(Duration::from_secs(50)))
        .unwrap();
    for round in 1..=2 {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "paired", "--nocapture"])
            .env("TSNET_ROUND", round.to_string())
            .env("TSNET_DESTINATIONS", overlay::destinations().to_string())
            .spawn()
            .unwrap();
        let mut buf = [0; 32];
        let (n, to) = video.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], &[round]);
        assert!(service.status().paths.iter().any(|p| p.connected
            && p.peer.and_then(overlay::provider) == Some(Path::Tailscale)));
        for frame in 0..FRAMES {
            for part in 0..4 {
                let mut packet = [part; 1160];
                packet[..2].copy_from_slice(&[round, frame]);
                video.send_to(&packet, to).unwrap();
            }
            let n = input.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], &[round, frame]);
            thread::sleep(Duration::from_millis(16));
        }
        // Confirm the last input reached the host before the client closes its tunnel.
        video.send_to(b"done", to).unwrap();
        assert!(child.wait().unwrap().success());
        println!(
            "round {round}: {} video datagrams, {FRAMES} input replies",
            u16::from(FRAMES) * 4
        );
    }
    service.stop();
}

fn client(round: u8) {
    let targets = Destination::parse(
        &serde_json::from_str(&env::var("TSNET_DESTINATIONS").unwrap()).unwrap(),
    );
    let (tunnel, launch) = ClientTunnel::prepare_with_networks(targets);
    launch(ClientConfig {
        host_id: "host".into(),
        secret: SECRET,
        known: None,
        stun_servers: vec![],
        bootstrap: vec![],
        head_start: Duration::ZERO,
    });
    let until = Instant::now() + Duration::from_secs(10);
    let address = loop {
        match tunnel.status() {
            Status::Connected {
                address,
                peer,
                ports,
            } => {
                assert_eq!(overlay::provider(peer), Some(Path::Tailscale));
                assert_eq!(ports, PORTS);
                break address;
            }
            Status::Failed(reason) => panic!("{reason}"),
            _ => assert!(Instant::now() < until, "tunnel timeout"),
        }
        thread::sleep(Duration::from_millis(20));
    };
    let video = socket(0);
    let input = socket(0);
    let target = |port| local_end(SocketAddr::new(address, port), Protocol::Udp);
    video.send_to(&[round], target(PORTS.video)).unwrap();
    for frame in 0..FRAMES {
        for part in 0..4 {
            let mut packet = [0; 1200];
            assert_eq!(video.recv(&mut packet).unwrap(), 1160);
            assert_eq!(&packet[..2], &[round, frame]);
            assert!(packet[2..1160].iter().all(|&b| b == part));
        }
        input
            .send_to(&[round, frame], target(PORTS.control))
            .unwrap();
    }
    let mut ack = [0; 8];
    let n = video.recv(&mut ack).unwrap();
    assert_eq!(&ack[..n], b"done");
    tunnel.stop();
}

#[test]
#[ignore = "requires Go testcontrol and a private network namespace, see tsnet/README.md"]
fn paired() {
    let control = env::var("TSNET_CONTROL").unwrap();
    let server = control
        .strip_prefix("https://")
        .unwrap()
        .parse::<SocketAddr>()
        .unwrap();
    assert!(server.ip().is_loopback());
    let root = std::path::PathBuf::from(env::var_os("TSNET_ROOT").unwrap());
    let round = env::var("TSNET_ROUND").map_or(0, |n| n.parse().unwrap());
    if round == 0 {
        overlay::init_host(&root.join("host")).unwrap();
    } else {
        overlay::init(&root.join("client")).unwrap();
    }
    overlay::set_enabled(true);
    if round <= 1 {
        overlay::configure("tailscale", &control, false).unwrap();
    }
    online();
    if round == 0 {
        host();
    } else {
        client(round);
    }
    overlay::set_enabled(false);
}
