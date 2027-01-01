//! Loopback UDP waker that interrupts the control thread's socket poll on demand.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::{Mutex, PoisonError};

/// Wakes the control thread with a datagram to the control socket via `send_to`; the target
/// lives behind a mutex so concurrent `wake()` and `retarget()` calls never race on a shared
/// socket's `connect()` peer. Bound to the unspecified address, so it still reaches the control
/// socket after a roam took the old local address away.
pub(super) struct Waker {
    pub(super) socket: UdpSocket,
    target: Mutex<SocketAddr>,
}

/// Where wakes for the control socket at `enet_local` go. A specific local address keeps its
/// IPv6 scope, which a link-local one needs.
fn wake_target(enet_local: SocketAddr) -> SocketAddr {
    let mut target = enet_local;
    if target.ip().is_unspecified() {
        target.set_ip(match target.ip() {
            IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    target
}

/// Where the waker for `target` is bound: no local address, only the family's.
pub(super) fn wake_bind(target: SocketAddr) -> SocketAddr {
    match target {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    }
}

impl Waker {
    pub(super) fn new(enet_local: SocketAddr) -> io::Result<Self> {
        let target = wake_target(enet_local);
        let socket = UdpSocket::bind(wake_bind(target))?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            target: Mutex::new(target),
        })
    }

    pub(super) fn retarget(&self, enet_local: SocketAddr) {
        let target = wake_target(enet_local);
        *self.target.lock().unwrap_or_else(PoisonError::into_inner) = target;
    }

    pub(super) fn wake(&self) {
        let target = *self.target.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self.socket.send_to(&[0], target);
    }

    #[cfg(test)]
    pub(super) fn target(&self) -> SocketAddr {
        *self.target.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
