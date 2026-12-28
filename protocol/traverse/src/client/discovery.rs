//! Race native punches and authenticated provider discovery on a single node.

use super::*;
use std::task::Poll;

// A provider that answers at once leaves room for two native punches
// (100 ms apart). A slow provider adds no delay to an established path.
const DIRECT_GRACE: Duration = Duration::from_millis(200);

fn prefer_native(elapsed: Duration, punching: bool, looking_up: bool) -> bool {
    (punching || looking_up) && elapsed < DIRECT_GRACE
}

pub(super) struct Native {
    pub client_session: [u8; 16],
    pub lookup: Option<mpsc::Receiver<Option<Record>>>,
    pub known: Option<Path>,
    pub answers: Vec<SocketAddr>,
    pub live: Option<LiveSession>,
}

impl ClientTunnel {
    /// Return the native work still in progress, or None if the attempt
    /// already connected and ran to completion or was stopped.
    pub(super) fn discover(
        &self,
        node: &Node,
        keys: &Keys,
        local: IpAddr,
        config: &mut ClientConfig,
        networks: &[crate::overlay::Destination],
    ) -> Result<Option<Native>, String> {
        let mut probe = crate::overlay::probe(node, keys, networks);
        let mut live = None;
        while !self.stopped() {
            let client_session = crate::crypto::random();
            let lookup = Some(look_up(node, keys, live));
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
                answers: Vec::new(),
                live,
            };
            if probe.is_none() {
                native.answers = node.stun(&config.stun_servers);
                return Ok(Some(native));
            }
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
            let asking = node.clone();
            let servers = config.stun_servers.clone();
            let _ = thread::Builder::new()
                .name("internet play STUN".into())
                .spawn(move || {
                    let _ = send.send(asking.stun(&servers));
                });

            let mut started = Instant::now();
            let mut provider = None;
            let mut directory = None;
            let reply = loop {
                if self.stopped() {
                    return Ok(None);
                }
                if let Some(active) = &native.known {
                    match active.tunnel.state() {
                        State::Connected(peer) => {
                            drop(probe);
                            self.wait_connected(active, local, peer);
                            return Ok(None);
                        }
                        State::Closed(reason) => return Err(reason),
                        State::Punching => {}
                    }
                }
                if let Some(pending) = &probe
                    && let Poll::Ready(reply) = pending.poll()
                {
                    probe = None;
                    if let Some(reply) = reply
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
                }
                if let Some(record) = poll_lookup(&mut native.lookup) {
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
                if probe.is_none() && provider.is_none() {
                    match stun.try_recv() {
                        Ok(answers) => {
                            native.answers = answers;
                            return Ok(Some(native));
                        }
                        Err(mpsc::TryRecvError::Disconnected) => return Ok(Some(native)),
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                }
                thread::sleep(Duration::from_millis(10));
            };

            // Keep the authenticated session for a native retry, never the
            // process-local provider addresses. Retry with a fresh device nonce.
            let path = add_target(native.known, Target::from_record(reply))?;
            if !self.wait_for_fallback(&path, local)? {
                break;
            }
            self.set(Status::LookingUp);
            node.clear_handler();
            self.shared.tunnel.lock().unwrap().take();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pending_direct_path_holds_a_provider_and_only_within_the_grace() {
        assert!(!prefer_native(Duration::ZERO, false, false));
        for (punching, looking_up) in [(true, false), (false, true), (true, true)] {
            assert!(prefer_native(Duration::ZERO, punching, looking_up));
            assert!(!prefer_native(DIRECT_GRACE, punching, looking_up));
        }
    }
}
