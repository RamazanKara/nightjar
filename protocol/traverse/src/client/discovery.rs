//! Race native punches and authenticated provider discovery on a single node.

use super::*;
use crate::overlay::Probes;

// A provider that answers at once leaves room for two native punches
// (100 ms apart). A slow provider adds no delay to an established path.
const DIRECT_GRACE: Duration = Duration::from_millis(200);

fn prefer_native(elapsed: Duration, punching: bool, looking_up: bool) -> bool {
    (punching || looking_up) && elapsed < DIRECT_GRACE
}

struct Native {
    client_session: [u8; 16],
    lookup: Option<mpsc::Receiver<Option<Record>>>,
    known: Option<Path>,
    live: Option<LiveSession>,
}

/// Native discovery keeps its original deadlines while a membership comes online.
struct Public {
    own: Vec<SocketAddr>,
    nat: Nat,
    retry_at: Option<Instant>,
    retry_deadline: Option<Instant>,
    publication: Option<([u8; 16], Publication)>,
}

impl Public {
    fn new(node: &Node, answers: Vec<SocketAddr>) -> Self {
        let nat = node.local_addr().map_or(Nat::Unknown, |local| {
            Nat::from_mapping(stun::mapping(local, &answers))
        });
        let mut own = Vec::new();
        for answer in answers {
            if !own.contains(&answer) {
                own.push(answer);
            }
        }
        Self {
            own,
            nat,
            retry_at: None,
            retry_deadline: None,
            publication: None,
        }
    }

    fn poll(
        &mut self,
        client: &ClientTunnel,
        node: &Node,
        keys: &Keys,
        native: &mut Native,
    ) -> Result<(), String> {
        let Some(path) = &native.known else {
            // The PC may still be publishing a new invitation. Retry once
            // after a brief pause, only if STUN succeeded on this side.
            let now = Instant::now();
            if let Some(deadline) = self.retry_deadline {
                if native.lookup.is_none() || now >= deadline {
                    return Err(RECORD_NOT_FOUND.to_owned());
                }
            } else if native.lookup.is_none() {
                if self.own.is_empty() {
                    return Err(UDP_BLOCKED.to_owned());
                }
                let retry_at = self
                    .retry_at
                    .get_or_insert_with(|| now + Duration::from_millis(COLD_START_RETRY_DELAY));
                if now >= *retry_at {
                    native.lookup = Some(client.look_up(node, keys, native.live));
                    self.retry_deadline = Some(now + Duration::from_millis(COLD_START_RETRY_WAIT));
                }
            }
            return Ok(());
        };
        // A restart needs a newer record. Adding a candidate to the same
        // session never repeats the public lookup or publication.
        if self
            .publication
            .as_ref()
            .is_none_or(|(session, _)| *session != path.target.session)
        {
            let after = self
                .publication
                .as_ref()
                .map_or(0, |(_, previous)| previous.time + 1);
            let publication = client.publish(
                node,
                keys,
                path,
                native.client_session,
                self.nat,
                &self.own,
                after,
            );
            self.publication = Some((path.target.session, publication));
        }
        let (_, publication) = self.publication.as_mut().unwrap();
        publication.poll(node, &path.tunnel);
        if Instant::now() >= publication.deadline {
            return Err(self.failure(path));
        }
        Ok(())
    }

    fn failure(&self, path: &Path) -> String {
        if self.nat == Nat::Symmetric && path.target.nat == Nat::Symmetric {
            BOTH_SYMMETRIC
        } else if self
            .publication
            .as_ref()
            .is_some_and(|(_, p)| p.confirmed == Some(0))
        {
            RECORD_NOT_STORED
        } else {
            PC_SILENT
        }
        .to_owned()
    }
}

impl ClientTunnel {
    pub(super) fn discover(
        &self,
        node: &Node,
        keys: &Keys,
        local: IpAddr,
        config: &mut ClientConfig,
        networks: &[crate::overlay::Destination],
    ) -> Result<(), String> {
        let mut probes = (!networks.is_empty()).then(|| Probes::new(node, keys, networks));
        let mut live = None;
        while !self.stopped() {
            let client_session = crate::crypto::random();
            let lookup = Some(self.look_up(node, keys, live));
            let known = config
                .known
                .as_ref()
                .and_then(Target::known)
                .map(|target| self.open_path_retrying(node, keys, client_session, local, target))
                .transpose()?;
            if self.stopped() {
                break;
            }
            let mut native = Native {
                client_session,
                lookup,
                known,
                live,
            };
            let add_target = |path: Option<Path>, target: Target| {
                let Some(path) = path else {
                    return self.open_path_retrying(node, keys, client_session, local, target);
                };
                // One puncher fixes the first authenticated route. Late candidates
                // cannot interrupt an established path.
                if path.target.session == target.session && path.target.ports == target.ports {
                    path.tunnel
                        .add_candidates(&punch::candidates(&target.endpoints, target.nat));
                } else if matches!(path.tunnel.state(), State::Punching) {
                    return self.replace_path(node, keys, client_session, local, path, target);
                }
                Ok(path)
            };
            // Neither STUN nor a provider SDK may hold up a connected path.
            let (send, stun) = mpsc::channel();
            if probes.is_some() {
                let asking = node.clone();
                let servers = config.stun_servers.clone();
                let _ = thread::Builder::new()
                    .name("internet play STUN".into())
                    .spawn(move || {
                        let _ = send.send(asking.stun(&servers));
                    });
            } else {
                let _ = send.send(node.stun(&config.stun_servers));
            }

            let mut public: Option<Public> = None;
            let mut failure = None;
            let mut started = Instant::now();
            let mut provider = None;
            let mut directory = None;
            let reply = loop {
                if self.stopped() {
                    return Ok(());
                }
                if let Some(active) = &native.known {
                    match active.tunnel.state() {
                        State::Connected(peer) => {
                            drop(probes);
                            self.wait_connected(active, local, peer);
                            return Ok(());
                        }
                        State::Closed(reason) => {
                            if reason == "no punch got through"
                                && let Some(public) = &public
                            {
                                failure = Some(public.failure(active));
                                native.known = None;
                                self.shared.tunnel.lock().unwrap().take();
                            } else {
                                return Err(reason);
                            }
                        }
                        State::Punching => {}
                    }
                }
                // Keep native discovery moving while independent links come online.
                if provider.is_none()
                    && let Some(reply) = probes.as_mut().and_then(Probes::next_reply)
                    && !directory.is_some_and(|(session, time)| {
                        session != reply.session && time > reply.time
                    })
                {
                    // A restart invalidates the cached session, not necessarily
                    // the address. Give fresh native punches the same chance.
                    live = Some(LiveSession::learn(&reply, config.known.as_mut()));
                    if let Some(target) = config.known.as_ref().and_then(Target::known)
                        && native.known.as_ref().is_none_or(|path| {
                            path.target.session != target.session
                                || path.target.ports != target.ports
                        })
                    {
                        native.known = Some(add_target(native.known, target)?);
                        started = Instant::now();
                    }
                    provider = Some(reply);
                }
                if let Some(record) = poll_lookup(
                    &mut native.lookup,
                    public.as_ref().and_then(|p| p.retry_deadline),
                ) {
                    directory = Some((record.session, record.time));
                    if provider
                        .as_ref()
                        .is_none_or(|p| p.session == record.session || p.time < record.time)
                    {
                        if provider
                            .as_ref()
                            .is_some_and(|p| p.session != record.session)
                        {
                            provider = None;
                        }
                        native.known = Some(add_target(native.known, Target::from_record(record))?);
                    }
                }
                if !prefer_native(
                    started.elapsed(),
                    native.known.is_some(),
                    native.lookup.is_some(),
                ) && let Some(reply) = provider.take()
                {
                    break reply;
                }
                if failure.is_none() {
                    if public.is_none() {
                        match stun.try_recv() {
                            Ok(answers) => public = Some(Public::new(node, answers)),
                            Err(mpsc::TryRecvError::Disconnected) => {
                                public = Some(Public::new(node, vec![]))
                            }
                            Err(mpsc::TryRecvError::Empty) => {}
                        }
                    }
                    if let Some(public) = &mut public {
                        failure = public.poll(self, node, keys, &mut native).err();
                    }
                }
                if let Some(reason) = &failure {
                    // Let an outstanding private challenge finish without extending
                    // the public lookup or publishing another record.
                    native.lookup = None;
                    if !probes.as_ref().is_some_and(Probes::pending) && provider.is_none() {
                        if let Some(active) = &native.known {
                            active.tunnel.close("no path");
                        }
                        return Err(reason.clone());
                    }
                }
                thread::sleep(Duration::from_millis(10));
            };

            // Keep the authenticated session for a native retry, never the
            // process-local provider addresses. Retry with a fresh device nonce.
            let path = add_target(native.known, Target::from_record(reply))?;
            if !self.wait_for_fallback(&path, local, probes.take())? {
                break;
            }
            self.set(Status::LookingUp);
            node.clear_handler();
            self.shared.tunnel.lock().unwrap().take();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_retry_still_requires_stun_and_stops_after_one_lookup() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
        let (client, _launch) = ClientTunnel::prepare();
        let keys = Keys::new([1; 32]);
        let mut native = Native {
            client_session: [2; 16],
            lookup: None,
            known: None,
            live: None,
        };
        let mut blocked = Public::new(&node, vec![]);
        assert_eq!(
            blocked
                .poll(&client, &node, &keys, &mut native)
                .unwrap_err(),
            UDP_BLOCKED
        );
        let mut reachable = Public::new(&node, vec!["192.0.2.1:1234".parse().unwrap()]);
        reachable.poll(&client, &node, &keys, &mut native).unwrap();
        assert_eq!(client.lookup_count(), 0);
        reachable.retry_at = Some(Instant::now());
        reachable.poll(&client, &node, &keys, &mut native).unwrap();
        assert_eq!(client.lookup_count(), 1);
        reachable.retry_deadline = Some(Instant::now());
        let (sender, receiver) = mpsc::channel();
        native.lookup = Some(receiver);
        assert!(poll_lookup(&mut native.lookup, reachable.retry_deadline).is_none());
        assert!(native.lookup.is_none(), "late lookup is no longer admitted");
        drop(sender);
        assert_eq!(
            reachable
                .poll(&client, &node, &keys, &mut native)
                .unwrap_err(),
            RECORD_NOT_FOUND
        );
        assert_eq!(client.lookup_count(), 1);
        node.stop();
    }

    #[test]
    fn only_a_pending_direct_path_holds_a_provider_and_only_within_the_grace() {
        assert!(!prefer_native(Duration::ZERO, false, false));
        for (punching, looking_up) in [(true, false), (false, true), (true, true)] {
            assert!(prefer_native(Duration::ZERO, punching, looking_up));
            assert!(!prefer_native(DIRECT_GRACE, punching, looking_up));
        }
    }
}
