//! One browser invitation per live controller visit. The UI sends only actions, never tokens.

use super::{
    AttachmentIdentity, Hosts, Launcher, WorkApiRequest, WorkAttachmentTag, WorkCoordinator,
    WorkRole, WorkSessionPhase,
};
use nightjar_core::http::native_api::workstation::{Browser, BrowserOperation, BrowserRequest};
use nightjar_desktop_config::strings::en;
use nightjar_desktop_ui::ui::work::{
    BrowserAction,
    browser::{Invite, Issued},
};
use nightjar_policy::workstation::browser::CODE_SECONDS;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FAILED: &str = en("Could not update browser access. Check the connection and try again.");
const ENDED: &str = en("Browser access ended.");

struct Pending {
    id: u64,
    action: BrowserAction,
    started: Instant,
}

#[derive(Default)]
pub(super) struct Invites {
    owner: Option<WorkAttachmentTag>,
    issued: Option<Issued>,
    pending: Option<Pending>,
    notice: Option<&'static str>,
}

impl Invites {
    fn sync(&mut self, owner: Option<WorkAttachmentTag>, now: Instant) {
        if self.owner != owner {
            *self = Self {
                owner,
                ..Self::default()
            };
        } else if self
            .issued
            .as_ref()
            .is_some_and(|issued| issued.until <= now)
        {
            self.issued = None;
            self.pending = None;
            self.notice = Some(ENDED);
        }
    }

    fn projection(&self) -> Option<Invite> {
        Some(Invite {
            attachment: self.owner?,
            issued: self.issued.clone(),
            pending: self.pending.is_some(),
            notice: self.notice,
        })
    }

    fn finish(&mut self, host_id: u64, request_id: u64, result: Option<Browser>) -> bool {
        let Some(owner) = self.owner.filter(|t| t.host_id == host_id) else {
            return false;
        };
        if self.pending.as_ref().is_none_or(|p| p.id != request_id) {
            return false;
        }
        let pending = self.pending.take().expect("checked request");
        self.notice = Some(FAILED);
        let Some(reply) = result else { return false };
        if reply.request_id != request_id || reply.generation != owner.generation {
            return false;
        }
        match (pending.action, reply.issued) {
            (BrowserAction::Issue { seconds }, Some(grant)) => {
                // The host stamps expiry with its own wall clock, which can
                // disagree with ours. Count only our monotonic time since the
                // request was sent; a slow reply never earns a fresh window.
                if grant.expires_unix_ms == 0 {
                    return false;
                }
                // The length is the one that was asked for, not a later choice.
                let after = |seconds: u32| pending.started + Duration::from_secs(seconds.into());
                let limit = after(seconds);
                let now = Instant::now();
                if now >= limit {
                    return false;
                }
                self.issued = Some(Issued {
                    grant: Arc::new(grant),
                    code_until: after(CODE_SECONDS).min(limit),
                    until: limit,
                });
                self.notice = None;
            }
            (BrowserAction::Revoke, None) => {
                self.issued = None;
                self.notice = Some(ENDED);
            }
            _ => return false,
        }
        true
    }
}

impl WorkCoordinator {
    fn browser_controller(&self, hosts: &Hosts) -> Option<WorkAttachmentTag> {
        let id = self.active_identity.as_ref()?;
        if id.role != WorkRole::Control
            || !self.is_current_identity(id)
            || !hosts.offers_workstation_control(id.host_id)
        {
            return None;
        }
        let work = hosts.get(id.host_id)?.native.work.as_ref()?;
        let ticket = self.hosts.get(&id.host_id)?.ticket.as_ref()?;
        if work.generation != id.generation
            || work.phase != WorkSessionPhase::Active
            || !work.grants.can_control()
            || !work.self_is_controller()
            || AttachmentIdentity::from_ticket(id.host_id, id.attachment_epoch, ticket) != *id
        {
            return None;
        }
        self.current_attachment_tag()
    }

    pub(super) fn sync_browser_invite(&mut self, launcher: &mut Launcher, hosts: &Hosts) -> bool {
        self.browser
            .sync(self.browser_controller(hosts), Instant::now());
        launcher
            .work_ui
            .set_browser_invite(self.browser.projection())
    }

    pub(super) fn browser_action(
        &mut self,
        host_id: u64,
        action: BrowserAction,
        hosts: &mut Hosts,
    ) {
        let owner = self.browser_controller(hosts);
        let now = Instant::now();
        self.browser.sync(owner, now);
        let Some(tag) = owner.filter(|t| t.host_id == host_id) else {
            return;
        };
        if self.browser.pending.is_some() {
            return;
        }
        let operation = match (action, self.browser.issued.as_ref()) {
            (BrowserAction::Issue { seconds }, None) => BrowserOperation::Issue { seconds },
            (BrowserAction::Revoke, Some(issued)) => BrowserOperation::Revoke {
                token: issued.grant.token.clone(),
            },
            (BrowserAction::Copy, Some(issued)) if issued.code_until > now => {
                let Some(rt) = self.runtime.as_mut() else {
                    return;
                };
                self.browser.notice = Some(
                    if rt
                        .media_clipboard_mut()
                        .copy_browser_code(self.clipboard_backend.as_mut(), &issued.grant.token)
                        .is_ok()
                    {
                        en("Code copied.")
                    } else {
                        en("Could not copy the code.")
                    },
                );
                return;
            }
            _ => return,
        };
        self.browser.notice = Some(FAILED);
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return;
        };
        let (Some(ticket), Ok(request_id)) = (&entry.ticket, entry.request_ids.next_id()) else {
            return;
        };
        let request = BrowserRequest {
            generation: tag.generation,
            request_id,
            attachment: ticket.attachment_token.clone(),
            operation,
        };
        if request.validate().is_ok()
            && self.send_api_request(host_id, WorkApiRequest::Browser(request), hosts)
        {
            self.browser.pending = Some(Pending {
                id: request_id,
                action,
                started: now,
            });
            self.browser.notice = None;
        }
    }

    pub(super) fn browser_reply(
        &mut self,
        host_id: u64,
        request_id: u64,
        result: Option<Browser>,
        hosts: &mut Hosts,
    ) {
        let route_revision = result
            .as_ref()
            .map(|reply| (reply.generation, reply.revision));
        self.browser
            .sync(self.browser_controller(hosts), Instant::now());
        if self.browser.finish(host_id, request_id, result) {
            if let Some((generation, revision)) = route_revision {
                self.adopt_reply_revision(host_id, generation, revision, hosts);
            }
            let _ = hosts.refresh_workstation_status(host_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::native_api::workstation::BrowserGrant;
    use nightjar_policy::workstation::browser::VISIT_SECONDS;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn response() -> Browser {
        Browser {
            generation: 7,
            request_id: 3,
            revision: 1,
            grants: Vec::new(),
            issued: Some(BrowserGrant {
                token: "hidden-invite".into(),
                expires_unix_ms: (SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis()
                    + 60_000) as u64,
            }),
        }
    }

    fn pending() -> Invites {
        pending_for(VISIT_SECONDS)
    }

    fn pending_for(seconds: u32) -> Invites {
        Invites {
            owner: Some(WorkAttachmentTag {
                host_id: 1,
                generation: 7,
                attachment_epoch: 2,
            }),
            pending: Some(Pending {
                id: 3,
                action: BrowserAction::Issue { seconds },
                started: Instant::now(),
            }),
            ..Invites::default()
        }
    }

    #[test]
    fn browser_reply_is_bound_to_the_exact_controller_and_one_request() {
        let mut state = pending();
        assert!(!state.finish(2, 3, Some(response())));
        assert!(!state.finish(1, 4, None));
        assert!(state.finish(1, 3, Some(response())));
        assert!(!state.finish(1, 3, Some(response())));
        assert!(!format!("{:?}", state.projection()).contains("hidden-invite"));
        let next = WorkAttachmentTag {
            attachment_epoch: 3,
            ..state.owner.unwrap()
        };
        state.sync(Some(next), Instant::now());
        assert!(state.issued.is_none());
        let mut stale = pending();
        stale.sync(Some(next), Instant::now());
        assert!(!stale.finish(1, 3, Some(response())));
        assert!(stale.issued.is_none());
    }

    #[test]
    fn browser_revoke_failure_preserves_retry_but_not_after_expiry() {
        let mut state = pending();
        assert!(state.finish(1, 3, Some(response())));
        state.pending = Some(Pending {
            id: 4,
            action: BrowserAction::Revoke,
            started: Instant::now(),
        });
        assert!(!state.finish(1, 4, None));
        assert!(state.issued.is_some());
        assert_eq!(state.notice, Some(FAILED));
        state.sync(
            state.owner,
            Instant::now() + Duration::from_secs(u64::from(VISIT_SECONDS) + 1),
        );
        assert!(state.issued.is_none());
        assert_eq!(state.notice, Some(ENDED));
    }

    #[test]
    fn a_long_visit_outlasts_its_code_and_ends_when_its_own_request_said() {
        let mut state = pending_for(604_800);
        let started = state.pending.as_ref().unwrap().started;
        assert!(state.finish(1, 3, Some(response())));
        let issued = state.issued.clone().unwrap();
        assert_eq!(issued.code_until, started + Duration::from_secs(3600));
        assert_eq!(issued.until, started + Duration::from_secs(604_800));
        state.sync(state.owner, issued.until - Duration::from_secs(1));
        assert_eq!(state.issued, Some(issued.clone()));
        state.sync(state.owner, issued.until);
        assert!(state.issued.is_none());
        assert_eq!(state.notice, Some(ENDED));
    }

    #[test]
    fn browser_invite_expiry_ignores_host_and_client_wall_clock_skew() {
        // The host's wall clock is two hours behind ours. Its expiry looks
        // past here, yet the code is valid and must stay visible.
        let mut behind = response();
        behind.issued.as_mut().unwrap().expires_unix_ms = 1;
        let mut state = pending();
        let started = state.pending.as_ref().unwrap().started;
        assert!(state.finish(1, 3, Some(behind)));
        assert_eq!(
            state.issued.unwrap().until,
            started + Duration::from_secs(u64::from(VISIT_SECONDS))
        );
        // A host clock far ahead cannot extend the window either.
        let mut ahead = response();
        ahead.issued.as_mut().unwrap().expires_unix_ms = u64::MAX;
        let mut state = pending();
        let started = state.pending.as_ref().unwrap().started;
        assert!(state.finish(1, 3, Some(ahead)));
        assert_eq!(
            state.issued.unwrap().until,
            started + Duration::from_secs(u64::from(VISIT_SECONDS))
        );
        // A zero expiry is malformed.
        let mut zero = response();
        zero.issued.as_mut().unwrap().expires_unix_ms = 0;
        assert!(!pending().finish(1, 3, Some(zero)));
    }
}
