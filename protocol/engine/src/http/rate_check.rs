//! The paired, cancellable check of the wire budget for a future Auto stream.
use super::{HostCapabilities, capabilities::Feature, transport, xml};
use nightjar_policy::rate_check::{Answer, AutoRate, Observation};
use rubylight_native_api::auto_rate_check::{self as wire, Message, Offer};
use std::{
    io::ErrorKind,
    net::{SocketAddr, UdpSocket},
    sync::Mutex,
    time::{Duration, Instant},
};

struct Entry {
    pc: Vec<u8>,
    plan: AutoRate,
    at: Instant,
    answer: Option<(String, Answer)>,
}

// The idle worker and launcher have separate cancellation state. Hold the
// lock only while moving an answer, never across I/O or a platform call.
static CHECKS: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

fn same_route(a: &AutoRate, b: &AutoRate) -> bool {
    !a.path.is_empty()
        && a.path == b.path
        && a.remote == b.remote
        && a.mobile == b.mobile
        && a.link_mbps == b.link_mbps
}

impl<P> crate::http::Client<P> {
    /// Run on a dedicated, cancellable client while the PC's page is idle.
    /// True means a fresh answer is available, either positive or negative.
    pub fn check_auto_rate(&self, caps: &HostCapabilities, plan: &AutoRate) -> bool {
        if self.is_cancelled()
            || self.second_screen
            || self.https_port_cached() == 0
            || !caps.has(Feature::AutoRateCheck)
            || plan.path.is_empty()
            || plan.mobile
            || !wire::RATE.contains(&plan.wanted_kbps)
        {
            return false;
        }
        let Some(pc) = self.server_certificate_der() else {
            return false;
        };
        let at = Instant::now();
        {
            let mut checks = CHECKS.lock().unwrap();
            checks.retain(|entry| entry.at.elapsed() < wire::FRESH);
            if let Some(entry) = checks.iter().find(|entry| entry.pc == pc) {
                if same_route(&entry.plan, plan)
                    && entry
                        .answer
                        .as_ref()
                        .is_some_and(|(_, a)| a.covers(entry.plan.wanted_kbps, plan.wanted_kbps))
                {
                    return true;
                }
                if entry.at.elapsed() < Duration::from_secs(5) {
                    return false;
                }
            }
            checks.retain(|entry| entry.pc != pc);
            if checks.len() >= 16 {
                checks.remove(0);
            }
            checks.push(Entry {
                pc: pc.clone(),
                plan: plan.clone(),
                at,
                answer: None,
            });
        }
        let Some((peer, offer)) = self.page_offer(plan) else {
            return false;
        };
        let Some(answer) = self.measure(peer, &offer, false) else {
            return false;
        };
        let mut checks = CHECKS.lock().unwrap();
        let Some(entry) = checks
            .iter_mut()
            .find(|entry| entry.pc == pc && entry.at == at)
        else {
            return false;
        };
        if self.is_cancelled() {
            return false;
        }
        entry.answer = Some((offer.ticket, answer));
        true
    }

    fn page_offer(&self, plan: &AutoRate) -> Option<(SocketAddr, Offer)> {
        let path = format!(
            "{}/{}",
            rubylight_native_api::PREFIX.trim_start_matches('/'),
            wire::PATH
        );
        let target = self.url_target(&path, None);
        let timeout = Duration::from_secs(2);
        let body = serde_json::to_vec(&wire::Request {
            wanted_kbps: plan.wanted_kbps,
            link_mbps: plan.link_mbps,
        })
        .ok()?;
        let request = transport::Request {
            host: &self.host,
            port: self.https_port_cached(),
            target: &target,
            tls: Some(self.tls().ok()?),
            timeouts: transport::Timeouts {
                connect: timeout,
                read: Some(timeout),
            },
            body_limit: 1024,
        };
        let mut peer = None;
        let response = transport::send_inner(
            None,
            &request,
            &self.cancel,
            &[],
            Some(transport::Body::json(&body)),
            Some(timeout),
            &mut |_, _, address| {
                peer = Some(address);
                Ok(())
            },
        )
        .ok()?;
        if response.status != 200 {
            return None;
        }
        let offer: Offer = serde_json::from_slice(&response.body).ok()?;
        (offer.kbps == plan.wanted_kbps).then_some((peer?, offer))
    }

    #[doc(hidden)]
    pub fn take_auto_rate(&self, plan: Option<&AutoRate>, query: &mut String) -> bool {
        use std::fmt::Write;
        let Some(pc) = self.server_certificate_der() else {
            return false;
        };
        let page = {
            let mut checks = CHECKS.lock().unwrap();
            checks
                .iter()
                .position(|entry| entry.pc == pc)
                .map(|i| checks.swap_remove(i))
        };
        let Some(plan) = plan.filter(|p| wire::RATE.contains(&p.wanted_kbps)) else {
            return false;
        };
        let path = if plan.mobile {
            "mobile"
        } else if plan.remote {
            "remote"
        } else {
            "local"
        };
        let _ = write!(
            query,
            "&rlAutoRateKbps={}&rlAutoRateLink={}&rlAutoRatePath={path}",
            plan.wanted_kbps, plan.link_mbps
        );
        if let Some(entry) = page
            && entry.at.elapsed() < wire::FRESH
            && same_route(&entry.plan, plan)
            && let Some((ticket, answer)) = entry.answer
            && answer.covers(entry.plan.wanted_kbps, plan.wanted_kbps)
        {
            let _ = write!(query, "&rlAutoRateTicket={ticket}");
        }
        true
    }

    #[doc(hidden)]
    pub fn launch_check(&self, peer: SocketAddr, raw: &str, plan: &AutoRate) {
        if raw.contains("<autoRateCheck>")
            && let Ok(root) = xml::parse(raw)
            && let Some(field) = root.find_text("autoRateCheck")
            && let Some(offer) = Offer::from_launch(&field)
            && offer.kbps
                == if plan.mobile {
                    plan.wanted_kbps.min(wire::MOBILE_MAX_KBPS)
                } else {
                    plan.wanted_kbps
                }
        {
            self.measure(peer, &offer, true);
        }
    }

    fn measure(&self, mut peer: SocketAddr, offer: &Offer, launch: bool) -> Option<Answer> {
        let deadline = Instant::now() + Duration::from_millis(if launch { 294 } else { 750 });
        let token = offer.token()?;
        peer.set_port(offer.port);
        let socket = UdpSocket::bind(if peer.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        })
        .ok()?;
        // A smaller OS limit can still carry this rate.
        #[cfg(not(target_arch = "wasm32"))]
        let _ = socket2::SockRef::from(&socket).set_recv_buffer_size(2 << 20);
        socket.connect(peer).ok()?;
        socket
            .set_read_timeout(Some(Duration::from_millis(4)))
            .ok()?;
        socket
            .set_write_timeout(Some(Duration::from_millis(2)))
            .ok()?;
        let send = |msg: Message| socket.send(&msg.encode(token)).ok();
        let mut sample = Observation::new(launch);
        // A shared public address is not proof of the receiving UDP port.
        // Allow one RTT for its challenge and another for the first packet.
        // Never start sending a train we already know we cannot measure.
        let last_packet_start = deadline - Duration::from_micros(sample.duration_us().into());
        let hello = Instant::now();
        let challenge_by = hello + last_packet_start.saturating_duration_since(hello) / 2;
        send(Message::Hello)?;
        let mut retried = false;
        let mut started = false;
        let mut first = None;
        let mut buffer = [0; wire::WIRE as usize];
        let mut answer = None;
        while !self.is_cancelled() && Instant::now() < deadline {
            let n = match socket.recv(&mut buffer) {
                Ok(n) => n,
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => 0,
                Err(_) => break,
            };
            let now = Instant::now();
            if first.is_none() && (now >= last_packet_start || (!started && now >= challenge_by)) {
                break;
            }
            if let Some((id, msg)) = Message::decode(&buffer[..n])
                && token == id
            {
                match msg {
                    Message::Challenge(nonce) if !started && !self.is_cancelled() => {
                        send(Message::Start(nonce))?;
                        started = true;
                    }
                    Message::Packet { sequence, sent_us }
                        if started && n == wire::payload(peer.ip()) =>
                    {
                        let elapsed = now.duration_since(*first.get_or_insert(now));
                        sample.record(offer, sequence, sent_us, elapsed.as_micros() as u32);
                    }
                    _ => {}
                }
            }
            if !started && !retried && now.duration_since(hello) >= Duration::from_millis(8) {
                send(Message::Hello)?;
                retried = true;
            }
            if first.is_some_and(|at| {
                now.duration_since(at).as_micros() >= sample.duration_us() as u128
            }) {
                answer = sample.answer(offer.kbps);
                break;
            }
        }
        if self.is_cancelled() || Instant::now() >= deadline {
            answer = None;
        }
        let reply = match answer {
            Some(Answer::Fits) => Message::Report(0),
            Some(Answer::Limited(kbps)) => Message::Report(kbps),
            None => Message::Cancel,
        };
        send(reply)?;
        answer
    }
}

/// Seed a completed page measurement without making wire snapshots depend on UDP timing.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn measured_for_test<P>(pc: &crate::http::Client<P>, plan: &AutoRate, ticket: &str) {
    CHECKS.lock().unwrap().push(Entry {
        pc: pc.server_certificate_der().unwrap(),
        plan: plan.clone(),
        at: Instant::now(),
        answer: Some((ticket.into(), Answer::Fits)),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fresh_matching_page_can_supply_one_launch() {
        let pc = crate::http::HostClient::new_unauthenticated("127.0.0.1", 47989, "test").unwrap();
        let cert = b"rate check fixture".to_vec();
        pc.pin_server_certificate_der(Some(cert.clone()));
        let plan = AutoRate {
            path: "home".into(),
            link_mbps: 1000,
            wanted_kbps: 28_284,
            ..Default::default()
        };
        for (case, expected) in [
            ("same", true),
            ("different network", false),
            ("different link", false),
            ("remote", false),
            ("unknown", false),
            ("expired", false),
            ("higher", false),
            ("lower", true),
            ("limited higher", true),
            ("limited lower", false),
        ] {
            let mut wish = plan.clone();
            let mut at = Instant::now();
            let answer = if case.starts_with("limited") {
                Answer::Limited(9000)
            } else {
                Answer::Fits
            };
            match case {
                "different network" => wish.path = "away".into(),
                "different link" => wish.link_mbps = 100,
                "remote" => wish.remote = true,
                "unknown" => wish.path.clear(),
                "expired" => at -= wire::FRESH,
                "higher" | "limited higher" => wish.wanted_kbps += 1,
                "lower" | "limited lower" => wish.wanted_kbps -= 1,
                _ => {}
            }
            CHECKS.lock().unwrap().push(Entry {
                pc: cert.clone(),
                plan: plan.clone(),
                at,
                answer: Some(("1234".into(), answer)),
            });
            for ticket in [expected, false] {
                let mut query = String::new();
                assert!(pc.take_auto_rate(Some(&wish), &mut query));
                assert_eq!(query.contains("rlAutoRateTicket=1234"), ticket, "{case}");
                assert!(!query.contains("home") && !query.contains("away"));
            }
        }
    }
}
