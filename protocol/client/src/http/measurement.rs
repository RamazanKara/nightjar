//! Idle-only paired measurements. Use a dedicated HostClient and cancel_pending_requests
//! on input, navigation or launch. Never share its cancellation state with a launch.

use super::{Error, HostClient, probe, transport};
use nightjar_policy::measurement::{Encoder, Link, facts};
use rubylight_native_api::{PREFIX, feature, measurement::*};
use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

#[derive(Debug, serde::Serialize)]
pub struct PcFacts {
    pub fingerprint: String,
    pub pc: Vec<Encoder>,
}

const LIMIT: Duration = Duration::from_millis(LIMIT_MS);

#[derive(serde::Deserialize)]
struct Offer {
    api_version: u32,
    features: Vec<String>,
}

impl Offer {
    fn allowed(&self) -> bool {
        self.api_version == 1
            && self
                .features
                .iter()
                .any(|name| name == feature::MEASUREMENT)
    }
}

impl super::Bandwidth {
    /// The trace's steady rate when available, otherwise the complete download.
    pub fn observations(self) -> facts::Observations {
        let mut o = facts::Observations::default();
        o.bandwidth(self.path_mbps.unwrap_or(self.mbps));
        o
    }
}

fn may_check(metered: Option<bool>, paired: bool, cancelled: bool) -> bool {
    metered == Some(false) && paired && !cancelled
}

impl HostClient {
    fn idle_get(
        &self,
        path: &str,
        deadline: Instant,
        headers: &mut transport::HeaderHook<'_>,
    ) -> Option<Vec<u8>> {
        let port = self.https_port_cached();
        if port == 0 || self.is_cancelled() {
            return None;
        }
        let path = path.trim_start_matches('/');
        let (path, query) = path
            .split_once('?')
            .map_or((path, None), |(p, q)| (p, Some(q)));
        let target = self.url_target(path, query);
        let tls = self.tls().ok()?;
        let left = deadline.checked_duration_since(Instant::now())?;
        let response = transport::probe(
            &transport::Request {
                host: &self.host,
                port,
                target: &target,
                tls: Some(tls),
                timeouts: transport::Timeouts {
                    connect: left,
                    read: Some(left),
                },
                body_limit: 32768,
            },
            &self.cancel,
            left,
            headers,
        )
        .ok()?;
        (response.status == 200 && !self.is_cancelled() && Instant::now() < deadline)
            .then_some(response.body)
    }

    fn offered(&self, deadline: Instant) -> Option<()> {
        let bytes = self.idle_get(
            &format!("{PREFIX}/capabilities"),
            deadline,
            &mut |_, _, _| Ok(()),
        )?;
        serde_json::from_slice::<Offer>(&bytes)
            .ok()?
            .allowed()
            .then_some(())
    }

    pub fn pc_facts(&self) -> Option<PcFacts> {
        let deadline = Instant::now() + LIMIT;
        self.offered(deadline)?;
        let bytes = self.idle_get(
            &format!("{PREFIX}/stream/measurement"),
            deadline,
            &mut |_, _, _| Ok(()),
        )?;
        let raw: Facts = serde_json::from_slice(&bytes).ok()?;
        if raw.fingerprint.len() != 64 || !raw.fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(PcFacts {
            fingerprint: raw.fingerprint,
            pc: facts::encoders(raw.encoders)?,
        })
    }

    /// Only call while pairing or on this PC's page and idle, with no local stream.
    pub fn short_link_check(&self, metered: Option<bool>) -> Option<Link> {
        if !may_check(
            metered,
            self.server_certificate_der().is_some(),
            self.is_cancelled(),
        ) {
            return None;
        }
        let deadline = Instant::now() + LIMIT;
        self.offered(deadline)?;
        let (socket, dual) = probe::open_probe_udp_socket().ok()?;
        socket.set_nonblocking(true).ok()?;
        let token = transport::random_uuid().replace('-', "");
        let mut measured = None;
        let reply = self.idle_get(
            &format!("/pyrowave-udp-probe?idle={token}"),
            deadline,
            &mut |status, headers, mut peer| {
                if status != 200 {
                    return Err(Error::Cancelled);
                }
                let port = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("X-PyroWave-Udp-Port"))
                    .and_then(|(_, v)| probe::udp_port(v))
                    .ok_or(Error::Cancelled)?;
                peer.set_port(port);
                if dual && let SocketAddr::V4(v4) = peer {
                    peer = SocketAddr::new(v4.ip().to_ipv6_mapped().into(), port);
                }
                socket.connect(peer)?;
                measured = receive(&socket, token.as_bytes(), deadline, || self.is_cancelled());
                measured.as_ref().map(|_| ()).ok_or(Error::Cancelled)
            },
        )?;
        (reply == b"ok").then_some(measured)?
    }
}

fn receive(
    socket: &UdpSocket,
    token: &[u8],
    deadline: Instant,
    mut cancelled: impl FnMut() -> bool,
) -> Option<Link> {
    let mut request = [0; TOKEN + 1];
    request[..TOKEN].copy_from_slice(token);
    let mut packet = [0; BYTES + 1];

    let mut received = [0; BURSTS];
    let mut times = [0; BURSTS];
    let start = Instant::now();
    for group in 0..BURSTS {
        if cancelled() || Instant::now() >= deadline {
            return None;
        }
        request[TOKEN] = group as u8;
        let mut seen = [false; PACKETS];
        let sent = Instant::now();
        socket.send(&request).ok()?;
        while received[group] < PACKETS && sent.elapsed() < Duration::from_millis(18) {
            if cancelled() || Instant::now() >= deadline {
                return None;
            }
            match socket.recv(&mut packet) {
                Ok(BYTES) if &packet[..TOKEN] == token => {
                    let index = packet[TOKEN] as usize;
                    let seq = packet[TOKEN + 1] as usize;
                    if index == group && seq < PACKETS && !seen[seq] {
                        seen[seq] = true;
                        if received[index] == 0 {
                            times[index] = sent.elapsed().as_micros() as u32;
                        }
                        received[index] += 1;
                    }
                }
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_micros(500))
                }
                Err(_) => return None,
            }
        }
    }
    facts::short(&received, &times, start.elapsed().as_micros() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurement_only_with_explicit_offer_and_known_unmetered_pair() {
        assert!(!may_check(None, true, false));
        assert!(!may_check(Some(true), true, false));
        assert!(!may_check(Some(false), false, false));
        assert!(!may_check(Some(false), true, true));
        assert!(may_check(Some(false), true, false));
        let mut offer = Offer {
            api_version: 1,
            features: vec![],
        };
        assert!(!offer.allowed());
        offer.features.push(feature::MEASUREMENT.into());
        assert!(offer.allowed());
        offer.api_version = 2;
        assert!(!offer.allowed());
        let client = HostClient::new_unauthenticated("127.0.0.1", 48523, "fixture").unwrap();
        for metered in [None, Some(true), Some(false)] {
            assert!(client.short_link_check(metered).is_none());
        }
        assert!(client.pc_facts().is_none());
    }

    #[test]
    fn measurement_input_cancels_before_second_burst() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.connect(host.local_addr().unwrap()).unwrap();
        socket.set_nonblocking(true).unwrap();
        host.set_nonblocking(true).unwrap();
        let mut checks = 0;
        let link = receive(&socket, &[1; TOKEN], Instant::now() + LIMIT, || {
            checks += 1;
            checks > 1
        });
        assert!(link.is_none());
        let mut data = [0; 64];
        assert_eq!(host.recv(&mut data).unwrap(), TOKEN + 1);
        assert!(host.recv(&mut data).is_err());
    }
}
