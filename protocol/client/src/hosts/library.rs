//! A library read may move to another known route once per connection outage.
//! Only a paired, pinned serverinfo and a valid library can commit the move.

use super::{
    client_pool::HostClientPool,
    manager::{HostManager, HostSnapshot},
    manager_ops::PollCommitOutcome,
    poll::{PollCancel, PollIpSuccess},
};
use crate::http::{Error, HostStatus, InfoPath, parse_app_list};
use nightjar_policy::hosts::{
    CandidateSlot, HostReachState, ProbeCandidate, poll::filter_probe_plan_for_vpn,
    probe_plan_with_host_vpn,
};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Episode {
    attempted: bool,
    last: Option<Instant>,
}

impl Episode {
    fn retry(&mut self, error: &Error, now: Instant) -> bool {
        if !matches!(error, Error::Io(e) if matches!(e.kind(),
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::ConnectionReset |
            std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::NetworkUnreachable |
            std::io::ErrorKind::HostUnreachable | std::io::ErrorKind::NetworkDown |
            std::io::ErrorKind::NotConnected | std::io::ErrorKind::TimedOut |
            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::UnexpectedEof |
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::AddrNotAvailable))
            || self.attempted
            || self
                .last
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs(15))
        {
            return false;
        }
        self.attempted = true;
        self.last = Some(now);
        true
    }
}

/// Keep one per PC while its library is open. Superseding a read cancels all its sockets.
#[derive(Default)]
pub struct Library {
    episode: Arc<Mutex<Episode>>,
    active: PollCancel,
}

impl Library {
    pub fn begin(&mut self) -> LibraryRead {
        self.active.cancel();
        self.active = PollCancel::new();
        LibraryRead {
            cancel: self.active.clone(),
            episode: self.episode.clone(),
        }
    }

    pub fn cancel(&self) {
        self.active.cancel();
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone)]
pub struct LibraryRead {
    pub cancel: PollCancel,
    episode: Arc<Mutex<Episode>>,
}

pub struct LibraryReply {
    pub xml: String,
    pub info: Option<HostStatus>,
    pub moved: Option<ProbeCandidate>,
}

pub struct LibraryTarget<'a> {
    pub pool: &'a Arc<HostClientPool>,
    pub server: &'a str,
    pub cert: &'a [u8],
    pub current: ProbeCandidate,
    pub pinned: bool,
    pub second_screen: bool,
    pub verify_current: bool,
}

impl LibraryRead {
    pub fn load(
        &self,
        target: LibraryTarget<'_>,
        alternatives: impl FnOnce() -> Vec<ProbeCandidate>,
    ) -> Result<LibraryReply, Error> {
        let read = |endpoint: &ProbeCandidate, verify: bool, alternate: bool| {
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let client = target.pool.borrow_with_options(
                &endpoint.address,
                endpoint.port,
                endpoint.https_port,
                Some(target.cert),
                target.second_screen,
            )?;
            let _guard = self
                .cancel
                .register(client.canceller())
                .ok_or(Error::Cancelled)?;
            let info = if verify {
                let info = if alternate {
                    client.server_info_https_strict(Duration::from_secs(3), 65536)?
                } else {
                    client.server_info_https()?
                };
                if target.server.is_empty() || info.unique_id != target.server || !info.paired {
                    return Err(Error::NotPaired);
                }
                Some(info)
            } else {
                None
            };
            let xml = client.app_list_raw()?;
            if let Some(i) = &info {
                parse_app_list(&xml, &i.capabilities)?;
            }
            Ok(LibraryReply {
                xml,
                info,
                moved: None,
            })
        };
        let result = match read(&target.current, target.verify_current, false) {
            Err(error)
                if !target.pinned
                    && !self.cancel.is_cancelled()
                    && self.episode.lock().unwrap().retry(&error, Instant::now()) =>
            {
                let mut result = Err(error);
                for endpoint in alternatives()
                    .into_iter()
                    .filter(|e| {
                        e.https_port != 0
                            && (e.address != target.current.address
                                || e.port != target.current.port)
                    })
                    .take(6)
                {
                    if self.cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    if let Ok(mut reply) = read(&endpoint, true, true) {
                        reply.moved = Some(endpoint);
                        result = Ok(reply);
                        break;
                    }
                }
                result
            }
            result => result,
        };
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if result.is_ok() {
            self.episode.lock().unwrap().attempted = false;
        }
        result
    }
}

impl HostManager {
    /// Android and TV use the live registry. Re-read the active route on every pass.
    pub fn load_library(
        &self,
        uuid: &str,
        read: &LibraryRead,
        verify: bool,
    ) -> Result<LibraryReply, Error> {
        let epoch = self.inner.network_epoch.load(Ordering::Acquire);
        let tuple = self.get_tuple(uuid).ok_or(Error::Cancelled)?;
        let before = tuple.lock().unwrap().snapshot.clone();
        if before.state == HostReachState::Offline {
            return Err(Error::Cancelled);
        }
        let entry = &before.entry;
        let cert = entry.server_certificate_der().ok_or(Error::NotPaired)?;
        let ep = before.request_endpoint();
        let reply = read.load(
            LibraryTarget {
                pool: self.pool(),
                server: entry.server_id(),
                cert: &cert,
                current: ProbeCandidate {
                    slot: CandidateSlot::Local,
                    address: ep.address.clone(),
                    port: ep.port,
                    https_port: before.request_https_port(),
                },
                pinned: before.state != HostReachState::Online
                    || before.pinned_endpoint.is_some()
                    || entry.shared.pinned_address.is_some(),
                second_screen: false,
                verify_current: verify,
            },
            || {
                let plan = probe_plan_with_host_vpn(
                    &entry.slots(),
                    &entry.shared.other_addresses,
                    &entry.shared.host_vpn_addresses,
                    entry.shared.http_port,
                    true,
                    Some(ep.port),
                    before.request_https_port(),
                );
                let others = self.snapshots();
                filter_probe_plan_for_vpn(
                    plan,
                    self.inner.vpn_active.load(Ordering::Acquire),
                    Some(&ep.address),
                )
                .into_iter()
                .filter(|e| !claimed_by_other(&others, uuid, e))
                .collect()
            },
        )?;
        let guard = self.inner.removal_lock.lock().unwrap();
        if reply
            .moved
            .as_ref()
            .is_some_and(|e| claimed_by_other(&self.snapshots(), uuid, e))
        {
            return Err(Error::Cancelled);
        }
        let mut t = tuple.lock().unwrap();
        if read.cancel.is_cancelled()
            || t.removal_tombstone
            || !still_current(
                &before,
                &t.snapshot,
                epoch,
                self.inner.network_epoch.load(Ordering::Acquire),
            )
        {
            return Err(Error::Cancelled);
        }
        if let (Some(candidate), Some(info)) = (&reply.moved, &reply.info) {
            let superseded = t.active_cancel.take();
            let (_, stop) = self.commit_poll_outcome(
                &mut t,
                uuid,
                self.now_ms(),
                before.state,
                PollCommitOutcome {
                    winner: Some(PollIpSuccess {
                        candidate: candidate.clone(),
                        info: info.clone(),
                        path: InfoPath::Pinned,
                        should_clear_cert: false,
                    }),
                    resolved_stun_remote: None,
                    needs_vpn_stun: false,
                    internet_play_update: None,
                    another_certificate: false,
                    unreachable_msg: None,
                },
            );
            let tunnel = stop.then(|| crate::internet::take(uuid)).flatten();
            let snapshot = t.snapshot.clone();
            drop(t);
            drop(guard);
            if let Some(poll) = superseded {
                poll.cancel();
            }
            if stop {
                crate::internet::stop_taken(tunnel);
                self.pool().clear();
            }
            self.emit(&snapshot);
        }
        Ok(reply)
    }
}

fn claimed_by_other(hosts: &[HostSnapshot], uuid: &str, e: &ProbeCandidate) -> bool {
    hosts.iter().any(|h| {
        h.entry.shared.unique_id != uuid
            && [h.entry.primary(), Some(&h.request_endpoint())]
                .into_iter()
                .flatten()
                .any(|own| {
                    own.port == e.port && super::siblings::same_address(&own.address, &e.address)
                })
    })
}

fn still_current(old: &HostSnapshot, new: &HostSnapshot, epoch: u64, current: u64) -> bool {
    epoch == current
        && old.state == new.state
        && old.request_endpoint() == new.request_endpoint()
        && old.request_https_port() == new.request_https_port()
        && old.pinned_endpoint == new.pinned_endpoint
        && old.entry.shared.server_certificate == new.entry.shared.server_certificate
        && old.another_certificate == new.another_certificate
        && old.paired == new.paired
        && old.entry.server_id() == new.entry.server_id()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_connection_failure_opens_one_search_per_episode() {
        let now = Instant::now();
        let mut episode = Episode::default();
        for error in [
            Error::CertificateMismatch,
            Error::NotPaired,
            Error::Cancelled,
            Error::Tls("closed".into()),
            Error::Status {
                code: 403,
                message: String::new(),
            },
        ] {
            assert!(!episode.retry(&error, now));
        }
        let failure = Error::Io(std::io::ErrorKind::TimedOut.into());
        assert!(episode.retry(&failure, now));
        assert!(!episode.retry(&failure, now + Duration::from_secs(60)));
        episode.attempted = false;
        assert!(!episode.retry(&failure, now + Duration::from_secs(1)));
        assert!(episode.retry(&failure, now + Duration::from_secs(15)));
    }

    #[test]
    fn late_library_cannot_revive_offline_or_superseded_route_even_after_two_changes() {
        let dir = super::super::tests::temp_dir("library");
        let manager = HostManager::open(
            &dir,
            Some(Arc::new(crate::http::identity::tests::fixture())),
        )
        .unwrap();
        let mut entry = super::super::HostEntry::default();
        entry.shared.unique_id = "pc".into();
        let mut old = manager.upsert_tuple(entry);
        old.state = HostReachState::Online;
        assert!(still_current(&old, &old, 1, 1));
        assert!(!still_current(&old, &old, 1, 3));
        let mut new = old.clone();
        new.state = HostReachState::Offline;
        assert!(!still_current(&old, &new, 1, 1));
        new.state = old.state;
        new.active_endpoint = super::super::EndpointSlot::new("192.0.2.1", 47989);
        assert!(!still_current(&old, &new, 1, 1));
        drop(manager);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
