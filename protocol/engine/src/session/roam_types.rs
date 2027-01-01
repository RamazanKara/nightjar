//! Roaming settings, network hints and the results presented by the client.

use super::net;
use std::{io, net::SocketAddr};
use std::fmt;
use std::time::Duration;

/// Keep the stream across a network change when the host supports roaming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoamingConfig {
    /// "Client roaming", default on.
    pub enabled: bool,
    /// "Continue on mobile data": roam onto a metered network, default off.
    pub metered: bool,
    /// The front end reports every network change with [`super::Session::network_changed`]
    /// and whether it is metered (Android). The route poll then moves only within a few
    /// seconds of a hint that allowed roaming, never onto a network not reported yet.
    pub platform_hints: bool,
}

impl Default for RoamingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            metered: false,
            platform_hints: false,
        }
    }
}

/// What the front end knows about the network the client is on now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetworkHint {
    /// The network bills by data (mobile data, a metered Wi-Fi).
    pub metered: bool,
}

/// What a network change means for the stream ([`super::Session::network_changed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkChange {
    /// A roam started: the stream moves onto the new network.
    Roamed,
    /// The stream's connection goes on: the route toward the host still leaves from its
    /// address, or there is no route yet (the route poll, or the connection's own timeout,
    /// decides once there is).
    CarriesOn,
    /// The route toward the host now leaves from another address and the stream does not
    /// move there: its connection cannot carry on.
    CannotContinue,
}

/// What started an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoamTrigger {
    /// The platform or the route toward the host reported a new network.
    NetworkChanged,
    /// The host has been silent for a second (a NAT rebinding).
    HostSilent,
}

/// An attempt's progress, for the UI and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoamEvent {
    Started {
        trigger: RoamTrigger,
    },
    /// The host moved the session to the client's current address.
    Roamed {
        elapsed: Duration,
    },
    /// No MIGRATED in time; the stream's timeout or recovery takes over.
    Failed {
        elapsed: Duration,
        /// The roaming datagrams the attempt dropped, by reason.
        rejected: Rejections,
    },
    /// The host was heard again on the old path before it confirmed a move.
    Unneeded {
        elapsed: Duration,
    },
    /// The client may not roam onto its network (a metered one without the opt-in): a running
    /// attempt ended and none starts until the hold lifts. Not a failure.
    Held,
}

impl fmt::Display for RoamEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Started {
                trigger: RoamTrigger::NetworkChanged,
            } => f.write_str("Roaming: telling the PC that the stream moved"),
            Self::Started {
                trigger: RoamTrigger::HostSilent,
            } => f.write_str("Roaming: the PC went silent, checking the path"),
            Self::Roamed { elapsed } => {
                write!(f, "Roaming: moved the stream in {} ms", elapsed.as_millis())
            }
            Self::Failed { elapsed, rejected } => {
                write!(
                    f,
                    "Roaming: the PC did not confirm a move within {} ms",
                    elapsed.as_millis()
                )?;
                if *rejected != Rejections::default() {
                    write!(f, "; dropped {rejected}")?;
                }
                Ok(())
            }
            Self::Unneeded { elapsed } => write!(
                f,
                "Roaming: the PC answered on the old path after {} ms",
                elapsed.as_millis()
            ),
            Self::Held => f.write_str(
                "Roaming: held on a metered network without \"Continue on mobile data\"",
            ),
        }
    }
}

/// The rejected replies counted by a failed roaming attempt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rejections {
    pub decode: u32,
    pub direction: u32,
    pub session: u32,
    pub replay: u32,
    pub authentication: u32,
    pub nonce: u32,
    pub challenge: u32,
}

impl fmt::Display for Rejections {
    /// The non-zero counts, such as `2 replayed, 1 for another nonce`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let counts = [
            (self.decode, "malformed"),
            (self.direction, "in the wrong direction"),
            (self.session, "for another session"),
            (self.replay, "replayed"),
            (self.authentication, "unauthenticated"),
            (self.nonce, "for another nonce"),
            (self.challenge, "for an unconfirmed challenge"),
        ];
        let mut first = true;
        for (count, reason) in counts {
            if count > 0 {
                write!(f, "{}{count} {reason}", if first { "" } else { ", " })?;
                first = false;
            }
        }
        Ok(())
    }
}

impl NetworkChange {
    /// Without roaming: the stream's sockets on `local`, the route toward the host now.
    pub fn standing(local: SocketAddr, route: io::Result<SocketAddr>) -> Self {
        match route {
            Ok(route) if !stays_on(local, route) => Self::CannotContinue,
            _ => Self::CarriesOn,
        }
    }
}

/// The same local address: the port, which a lookup or a socket picks anew, and the IPv6 flow
/// label do not count; the IPv6 scope (the interface of a link-local address) does.
#[doc(hidden)]
pub fn same_address(a: SocketAddr, b: SocketAddr) -> bool {
    match (a, b) {
        (SocketAddr::V6(a), SocketAddr::V6(b)) => a.ip() == b.ip() && a.scope_id() == b.scope_id(),
        _ => a.ip() == b.ip(),
    }
}

/// Whether the sockets bound to `local` still carry the stream though the route toward the
/// host now leaves from `route`: the same address, or an IPv6 address the interface rotated
/// (a privacy address in the same /64) while `local` is still assigned. Moving would be a
/// spurious roam: the network did not change.
#[doc(hidden)]
pub fn stays_on(local: SocketAddr, route: SocketAddr) -> bool {
    if same_address(local, route) {
        return true;
    }
    let (SocketAddr::V6(old), SocketAddr::V6(new)) = (local, route) else {
        return false;
    };
    old.scope_id() == new.scope_id()
        && old.ip().segments()[..4] == new.ip().segments()[..4]
        && std::net::UdpSocket::bind(net::with_port(local, 0)).is_ok()
}
