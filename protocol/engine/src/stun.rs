//! IPv4 STUN binding discovery: the WAN address a NAT gives this device, so a PC found on the LAN
//! can be reached from outside it at that address (Moonlight's `LiFindExternalAddressIP4`, which
//! Moonlight V+ PC runs for a PC found by mDNS or added by a private IPv4 address; Android's copy
//! is `android_stun.c`). RFC 5389 binding request; XOR-MAPPED-ADDRESS, else MAPPED-ADDRESS.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ring::rand::{SecureRandom, SystemRandom};
pub use rubylight_traverse::stun::binding_request;

/// The STUN server Moonlight clients ask.
pub const MOONLIGHT_STUN_SERVER: &str = "stun.moonlight-stream.org";
pub const MOONLIGHT_STUN_PORT: u16 = 3478;
/// How long a query waits in all, as `android_stun.c`'s `STUN_RECV_TIMEOUT_SEC`.
pub const STUN_TIMEOUT: Duration = Duration::from_secs(3);

#[cfg(test)]
use rubylight_traverse::stun::{COOKIE, HEADER_BYTES};
const RESEND: Duration = Duration::from_secs(1);
/// Maximum recv slice so cancellation via an `AtomicBool` wakes promptly.
const CANCEL_POLL_SLICE: Duration = Duration::from_millis(50);

/// The mapped IPv4 address of a binding success for `transaction`; None for anything else.
pub fn mapped_address(response: &[u8], transaction: &[u8; 12]) -> Option<Ipv4Addr> {
    match rubylight_traverse::stun::mapped_address(response, transaction)?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

/// Asks `server` for this device's WAN IPv4 address: up to three of its IPv4 addresses, again
/// every second, until one answers or `timeout` ends (`Ok(None)`).
pub fn find_external_ipv4(
    server: &str,
    port: u16,
    timeout: Duration,
) -> io::Result<Option<Ipv4Addr>> {
    find_external_ipv4_cancellable(server, port, timeout, &AtomicBool::new(false))
}

/// Like [`find_external_ipv4`], aborting promptly (`Ok(None)`) when `cancel` becomes `true`.
pub fn find_external_ipv4_cancellable(
    server: &str,
    port: u16,
    timeout: Duration,
    cancel: &AtomicBool,
) -> io::Result<Option<Ipv4Addr>> {
    if cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let servers: Vec<SocketAddr> = (server, port)
        .to_socket_addrs()?
        .filter(SocketAddr::is_ipv4)
        .take(3)
        .collect();
    if servers.is_empty() || cancel.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut transaction = [0u8; 12];
    SystemRandom::new()
        .fill(&mut transaction)
        .map_err(|_| io::Error::other("no random STUN transaction ID"))?;
    let request = binding_request(&transaction);
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let deadline = Instant::now() + timeout;
    let mut next_send = Instant::now();
    let mut buffer = [0u8; 1024];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(None);
        }
        if now >= next_send {
            for address in &servers {
                socket.send_to(&request, address)?;
            }
            next_send = now + RESEND;
        }
        let wait = (deadline - now)
            .min(next_send - now)
            .min(CANCEL_POLL_SLICE)
            .max(Duration::from_millis(1));
        socket.set_read_timeout(Some(wait))?;
        match socket.recv_from(&mut buffer) {
            Ok((read, from)) if servers.contains(&from) => {
                if let Some(address) = mapped_address(&buffer[..read], &transaction) {
                    return Ok(Some(address));
                }
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            // Windows reports an ICMP port unreachable from an earlier send on the next receive.
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn success(transaction: &[u8; 12], attributes: &[u8]) -> Vec<u8> {
        let mut response = vec![0x01, 0x01];
        response.extend((attributes.len() as u16).to_be_bytes());
        response.extend(COOKIE.to_be_bytes());
        response.extend(transaction);
        response.extend(attributes);
        response
    }

    // 203.0.113.7:4500 as XOR-MAPPED-ADDRESS (port ^ 0x2112, address ^ cookie), after an unknown
    // attribute whose 3 bytes are padded to 4.
    const XOR_ATTRIBUTES: [u8; 20] = [
        0x80, 0x22, 0, 3, b'r', b'l', b'!', 0, //
        0x00, 0x20, 0, 8, 0, 1, 0x30, 0x86, 0xea, 0x12, 0xd5, 0x45,
    ];

    #[test]
    fn the_binding_request_is_the_rfc_5389_header() {
        let transaction = [7u8; 12];
        let request = binding_request(&transaction);
        assert_eq!(
            &request[..8],
            &[0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42]
        );
        assert_eq!(&request[8..], &transaction);
    }

    #[test]
    fn the_mapped_address_comes_back_only_for_this_transaction() {
        let transaction = [9u8; 12];
        let ok = success(&transaction, &XOR_ATTRIBUTES);
        assert_eq!(
            mapped_address(&ok, &transaction),
            Some(Ipv4Addr::new(203, 0, 113, 7))
        );
        assert_eq!(mapped_address(&ok, &[1u8; 12]), None, "another transaction");
        let mut error = ok.clone();
        error[1] = 0x11;
        assert_eq!(
            mapped_address(&error, &transaction),
            None,
            "a binding error"
        );
        assert_eq!(mapped_address(&ok[..30], &transaction), None, "truncated");
        // An old server's plain MAPPED-ADDRESS, as android_stun.c also takes.
        let plain = success(
            &transaction,
            &[0x00, 0x01, 0, 8, 0, 1, 0x11, 0x94, 198, 51, 100, 2],
        );
        assert_eq!(
            mapped_address(&plain, &transaction),
            Some(Ipv4Addr::new(198, 51, 100, 2))
        );
    }

    #[test]
    fn a_query_reads_the_answer_of_the_server_it_asked() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let answer = std::thread::spawn(move || {
            let mut request = [0u8; 64];
            let (read, from) = server.recv_from(&mut request).unwrap();
            assert_eq!(read, HEADER_BYTES);
            let transaction: [u8; 12] = request[8..20].try_into().unwrap();
            assert_eq!(binding_request(&transaction), request[..HEADER_BYTES]);
            server
                .send_to(&success(&transaction, &XOR_ATTRIBUTES), from)
                .unwrap();
        });
        let found = find_external_ipv4("127.0.0.1", port, Duration::from_secs(3)).unwrap();
        answer.join().unwrap();
        assert_eq!(found, Some(Ipv4Addr::new(203, 0, 113, 7)));
    }

    #[test]
    fn no_answer_is_no_address() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        assert_eq!(
            find_external_ipv4("127.0.0.1", port, Duration::from_millis(300)).unwrap(),
            None
        );
        assert_eq!(
            find_external_ipv4("::1", port, Duration::from_millis(300)).unwrap(),
            None,
            "no IPv4 address"
        );
    }

    #[test]
    fn cancellable_query_aborts_promptly() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = silent.local_addr().unwrap().port();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let trigger = cancel.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            trigger.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let found =
            find_external_ipv4_cancellable("127.0.0.1", port, STUN_TIMEOUT, &cancel).unwrap();
        handle.join().unwrap();
        assert_eq!(found, None);
        assert!(
            started.elapsed() < Duration::from_millis(600),
            "cancellable STUN waited {:?}",
            started.elapsed()
        );
    }
}
