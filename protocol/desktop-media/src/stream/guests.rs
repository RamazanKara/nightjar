//! Guests from other devices on the device playing (feature `session.guests`, docs/multiclient.md
//! in the host repo): a device that wants to join this game opens the stream menu on its Guests
//! page, with Let in and Deny, and the stream menu's Guests row lets it in or turns it down while
//! the host waits, changes what each guest may do, hands over the keyboard and mouse, and kicks or
//! blocks a guest. Read every 2 s while this device manages the guests, every 10 s otherwise, and
//! never on a PC that doesn't offer them.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_core::http::{
    AppRole, Feature, GUESTS_POLL_MS, GuestAction, HostClient, InviteCreate, InviteCreated,
    NativeCapabilities, SessionGuests,
};

use crate::strings::trf;

use super::Streaming;
use super::pipeline::{Notice, lock};

/// How often a device that doesn't manage the guests looks again: it may become the device playing.
const IDLE_POLL: Duration = Duration::from_secs(10);
/// Upper bound for exponential backoff after transient errors.
const MAX_ERROR_POLL: Duration = Duration::from_secs(60);

/// What came back from the PC.
pub enum GuestsAnswer {
    /// The PC doesn't offer guests: it is not asked again in this stream.
    NotOffered,
    Read(Result<SessionGuests, String>),
    Changed(Result<SessionGuests, String>),
    /// Whether this device may make invites to play over the internet, read with the capabilities.
    MayInvite(bool),
    /// A new invite, or why there is none.
    Invite(Result<InviteCreated, String>),
}

/// An invite to play over the internet made from the stream menu.
#[derive(Default)]
pub enum Invite {
    #[default]
    None,
    Making,
    Made(InviteCreated),
}

#[derive(Default)]
pub struct Guests {
    /// None until the capabilities were read.
    offered: Option<bool>,
    read: Option<SessionGuests>,
    /// The requests already announced, so each is announced once.
    announced: Vec<u32>,
    /// The ID of a new join request to put on screen, until the stream takes it.
    prompt: Option<u32>,
    busy: bool,
    /// The actions pressed while a read or another action was out, sent one by one as each answers.
    pending: VecDeque<GuestAction>,
    next: Option<Instant>,
    /// This device may make invites (`session.guest-invites` with Approve new devices or Host
    /// control).
    may_invite: bool,
    invite: Invite,
    error_streak: u32,
}

impl Guests {
    /// Whether the stream menu shows the Guests row: this device manages the guests of its game.
    pub fn shown(&self) -> bool {
        self.read.as_ref().is_some_and(|r| r.manage)
    }

    pub fn read(&self) -> Option<&SessionGuests> {
        self.read.as_ref()
    }

    /// Takes the PC's answer. Returns the toasts to show: a failed change. A new join request is
    /// put on screen through [`Self::take_prompt`].
    pub fn answered(&mut self, answer: GuestsAnswer, now: Instant) -> Vec<String> {
        // The invite's answers come beside the list's reads and leave them alone.
        match answer {
            GuestsAnswer::MayInvite(may) => {
                self.may_invite = may;
                return Vec::new();
            }
            GuestsAnswer::Invite(Ok(made)) => {
                self.invite = Invite::Made(made);
                return Vec::new();
            }
            GuestsAnswer::Invite(Err(error)) => {
                self.invite = Invite::None;
                return vec![trf("Could not make an invite: {}", &[&error])];
            }
            _ => {}
        }
        self.busy = false;
        match answer {
            GuestsAnswer::NotOffered => {
                self.offered = Some(false);
                Vec::new()
            }
            GuestsAnswer::Read(Ok(read)) | GuestsAnswer::Changed(Ok(read)) => {
                self.offered = Some(true);
                self.error_streak = 0;
                self.next = Some(now + poll_after(Some(&read)));
                if !read.manage || !read.waiting.iter().any(|r| Some(r.id) == self.prompt) {
                    self.prompt = None;
                }
                if self.prompt.is_none() {
                    self.prompt = read.new_requests(&self.announced).next().map(|r| r.id);
                }
                // A Let in or Deny kept while this read was out answers nothing once the request
                // is gone (the device gave up): it is dropped, not sent to fail.
                self.pending.retain(|action| match action {
                    GuestAction::Approve { id, .. } | GuestAction::Deny(id) => {
                        read.waiting.iter().any(|r| r.id == *id)
                    }
                    _ => true,
                });
                self.read = Some(read);
                Vec::new()
            }
            GuestsAnswer::Read(Err(error)) => {
                eprintln!("nightjar: guests not read: {error}");
                self.error_streak = self.error_streak.saturating_add(1);
                self.next =
                    Some(now + error_backoff(poll_after(self.read.as_ref()), self.error_streak));
                Vec::new()
            }
            GuestsAnswer::Changed(Err(error)) => {
                vec![trf("Could not change the guests: {}", &[&error])]
            }
            GuestsAnswer::MayInvite(_) | GuestsAnswer::Invite(_) => Vec::new(),
        }
    }

    /// Whether a read is due at `now`.
    fn due(&self, now: Instant) -> bool {
        self.offered != Some(false)
            && !self.busy
            && self.pending.is_empty()
            && self.next.is_none_or(|next| now >= next)
    }

    /// The name of a join request that came in since the last call: the stream opens its menu on
    /// the Guests page for it.
    pub fn take_prompt(&mut self) -> Option<String> {
        let id = self.prompt.take()?;
        self.announced.push(id);
        self.read
            .as_ref()?
            .waiting
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.name.clone())
    }

    /// `action` to send now, or None when a read or another action is out: then it is kept and
    /// [`Self::take_pending`] hands it over, in the order pressed. The same press twice is one.
    fn queue(&mut self, action: GuestAction) -> Option<GuestAction> {
        if self.busy {
            if self.pending.back() != Some(&action) {
                self.pending.push_back(action);
            }
            return None;
        }
        self.busy = true;
        Some(action)
    }

    /// Whether the stream menu offers an invite to play over the internet.
    pub fn may_invite(&self) -> bool {
        self.may_invite
    }

    /// The next action kept while the PC was busy, once it answered.
    pub fn take_pending(&mut self) -> Option<GuestAction> {
        if self.busy {
            None
        } else {
            self.pending.pop_front()
        }
    }
}

/// How long until the next read.
fn poll_after(read: Option<&SessionGuests>) -> Duration {
    if read.is_some_and(|r| r.manage) {
        Duration::from_millis(GUESTS_POLL_MS)
    } else {
        IDLE_POLL
    }
}

/// Exponentially backs off transient read failures (capped at [`MAX_ERROR_POLL`]).
fn error_backoff(base: Duration, streak: u32) -> Duration {
    let shift = streak.saturating_sub(1).min(5);
    base.saturating_mul(1u32 << shift).min(MAX_ERROR_POLL)
}

/// Whether a guest endpoint error indicates permanent lack of support (e.g. HTTP 404).
fn is_permanent_guests_error(err: &nightjar_core::http::Error) -> bool {
    use nightjar_core::http::Error;
    matches!(
        err,
        Error::NotFound(_) | Error::Status { code: 404, .. } | Error::Api { status: 404, .. }
    )
}

/// The answer that ends the reads before the first one, on a PC that lists neither joins nor
/// invites. `guest_join` is off on a new PC, and an invited friend waits for the player there too.
fn nothing_to_read(caps: &NativeCapabilities) -> Option<GuestsAnswer> {
    (!caps.has_guests_to_read()).then_some(GuestsAnswer::NotOffered)
}

impl Guests {
    /// Current invite UI state.
    pub fn invite(&self) -> &Invite {
        &self.invite
    }
}

impl Streaming {
    fn guests_client(&self) -> Option<Arc<HostClient>> {
        if self.facts.role != AppRole::Stream
            || !self.plan.info.capabilities.has(Feature::NativeApi)
        {
            return None;
        }
        lock(&self.shared.host_client).clone()
    }

    /// Reads the guests when due, on a thread; called with the notices.
    pub fn poll_guests(&mut self) {
        let now = Instant::now();
        if !self.guests.due(now) {
            return;
        }
        let Some(client) = self.guests_client() else {
            return;
        };
        let (shared, offered) = (self.shared.clone(), self.guests.offered);
        self.guests.busy = true;
        if let Err(error) = std::thread::Builder::new()
            .name("guests-poll".into())
            .spawn(move || {
                if offered.is_none() {
                    match client.native_capabilities_with_files() {
                        Ok(caps) => {
                            shared
                                .notify(Notice::Guests(GuestsAnswer::MayInvite(caps.may_invite())));
                            if let Some(answer) = nothing_to_read(&caps) {
                                return shared.notify(Notice::Guests(answer));
                            }
                        }
                        Err(e) if is_permanent_guests_error(&e) => {
                            return shared.notify(Notice::Guests(GuestsAnswer::NotOffered));
                        }
                        Err(e) => {
                            return shared
                                .notify(Notice::Guests(GuestsAnswer::Read(Err(e.to_string()))));
                        }
                    }
                }
                let answer = match client.session_guests() {
                    Ok(guests) => GuestsAnswer::Read(Ok(guests)),
                    Err(e) if is_permanent_guests_error(&e) => GuestsAnswer::NotOffered,
                    Err(e) => GuestsAnswer::Read(Err(e.to_string())),
                };
                shared.notify(Notice::Guests(answer));
            })
        {
            self.guests.busy = false;
            eprintln!("nightjar: could not poll guests: {error}");
        }
    }

    /// Sends one action, or keeps it until the read or action out answers; the PC's answer is the
    /// list the menu shows next.
    pub fn guest_action(&mut self, action: GuestAction) {
        let Some(client) = self.guests_client() else {
            // Nobody to send to: what waits behind this one must not stop the reads for good.
            self.guests.pending.clear();
            return;
        };
        let Some(action) = self.guests.queue(action) else {
            return;
        };
        let shared = self.shared.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("guest-action".into())
            .spawn(move || {
                let answer = client.guest_action(&action).map_err(|e| e.to_string());
                shared.notify(Notice::Guests(GuestsAnswer::Changed(answer)));
            })
        {
            self.shared.notify(Notice::Guests(GuestsAnswer::Changed(
                Err(error.to_string()),
            )));
        }
    }

    /// Makes an invite to play over the internet with the PC's default permission, on a thread.
    pub fn create_invite(&mut self) {
        let Some(client) = self.guests_client() else {
            return;
        };
        self.guests.invite = Invite::Making;
        let shared = self.shared.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("guest-invite".into())
            .spawn(move || {
                let answer = client
                    .create_invite(&InviteCreate::default())
                    .map_err(|e| e.to_string());
                shared.notify(Notice::Guests(GuestsAnswer::Invite(answer)));
            })
        {
            self.guests.invite = Invite::None;
            self.shared
                .notify(Notice::Guests(GuestsAnswer::Invite(Err(error.to_string()))));
        }
    }

    /// Resets the generated invite back to None.
    pub fn reset_invite(&mut self) {
        self.guests.invite = Invite::None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::GuestRequest;

    fn read(manage: bool, waiting: &[(u32, &str)]) -> SessionGuests {
        SessionGuests {
            manage,
            waiting: waiting
                .iter()
                .map(|(id, name)| GuestRequest {
                    id: *id,
                    name: (*name).into(),
                    seconds_left: 40,
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_split_side_only_prompts_for_requests_still_waiting() {
        let mut guests = Guests::default();
        for list in [&[(1, "Phone")][..], &[], &[(2, "Tablet")]] {
            guests.answered(GuestsAnswer::Read(Ok(read(true, list))), Instant::now());
        }
        assert_eq!(guests.take_prompt().as_deref(), Some("Tablet"));
    }

    #[test]
    fn a_second_guest_is_prompted_when_the_first_leaves_before_display() {
        let mut guests = Guests::default();
        for list in [&[(1, "Phone"), (2, "Tablet")][..], &[(2, "Tablet")]] {
            guests.answered(GuestsAnswer::Read(Ok(read(true, list))), Instant::now());
        }
        assert_eq!(guests.take_prompt().as_deref(), Some("Tablet"));
    }

    #[test]
    fn each_request_is_put_on_screen_once_and_only_to_the_manager() {
        let mut guests = Guests::default();
        let now = Instant::now();
        assert!(
            guests
                .answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now)
                .is_empty(),
            "a prompt, not a toast"
        );
        assert_eq!(guests.take_prompt().as_deref(), Some("Tablet"));
        guests.answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now);
        assert_eq!(guests.take_prompt(), None);
        assert!(guests.shown());
        let mut other = Guests::default();
        other.answered(GuestsAnswer::Read(Ok(read(false, &[(3, "Tablet")]))), now);
        assert_eq!(other.take_prompt(), None);
        assert!(!other.shown());
    }

    #[test]
    fn an_answer_pressed_during_a_read_is_sent_once_the_read_answers() {
        let mut guests = Guests::default();
        let now = Instant::now();
        guests.answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now);
        // A read is out when Let in is pressed: kept, not dropped, and no read starts meanwhile.
        guests.busy = true;
        assert_eq!(
            guests.queue(GuestAction::Approve {
                id: 3,
                permission: None
            }),
            None
        );
        assert_eq!(guests.take_pending(), None, "still waiting for the read");
        assert!(!guests.due(now + IDLE_POLL * 10));
        guests.answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now);
        assert_eq!(
            guests.take_pending(),
            Some(GuestAction::Approve {
                id: 3,
                permission: None
            })
        );
        assert_eq!(guests.take_pending(), None);
        // With nothing out, an action goes at once.
        assert_eq!(
            guests.queue(GuestAction::Deny(3)),
            Some(GuestAction::Deny(3))
        );
        assert!(guests.busy);
    }

    /// The device gave up while a read was out: the Let in or Deny kept meanwhile is dropped
    /// without an error. Other kept actions, and an answer to a request still waiting, go.
    #[test]
    fn an_answer_kept_for_a_request_that_is_gone_is_dropped() {
        let now = Instant::now();
        for kept in [
            GuestAction::Approve {
                id: 3,
                permission: None,
            },
            GuestAction::Deny(3),
        ] {
            let mut guests = Guests::default();
            guests.answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now);
            guests.busy = true;
            assert_eq!(guests.queue(kept), None);
            assert!(
                guests
                    .answered(GuestsAnswer::Read(Ok(read(true, &[(4, "Phone")]))), now)
                    .is_empty(),
                "no error"
            );
            assert_eq!(guests.take_pending(), None);
        }
        let mut guests = Guests {
            busy: true,
            ..Default::default()
        };
        assert_eq!(guests.queue(GuestAction::Deny(3)), None);
        guests.answered(GuestsAnswer::Read(Ok(read(true, &[(3, "Tablet")]))), now);
        assert_eq!(
            guests.take_pending(),
            Some(GuestAction::Deny(3)),
            "still waiting: sent"
        );
        guests.busy = true;
        assert_eq!(guests.queue(GuestAction::Kick(5)), None);
        guests.answered(GuestsAnswer::Read(Ok(read(true, &[]))), now);
        assert_eq!(
            guests.take_pending(),
            Some(GuestAction::Kick(5)),
            "not an answer to a request"
        );
    }

    /// Let in one and Deny another while a read is out: both reach the PC, in that order, and a
    /// press made while the first is out waits behind the rest.
    #[test]
    fn quick_decisions_are_sent_one_after_another_in_the_order_pressed() {
        let now = Instant::now();
        let waiting = |ids: &[u32]| {
            GuestsAnswer::Changed(Ok(read(
                true,
                &ids.iter().map(|id| (*id, "Tablet")).collect::<Vec<_>>(),
            )))
        };
        let let_in = GuestAction::Approve {
            id: 3,
            permission: None,
        };
        let mut guests = Guests {
            busy: true,
            ..Default::default()
        };
        assert_eq!(guests.queue(let_in.clone()), None);
        assert_eq!(guests.queue(GuestAction::Deny(4)), None);
        assert_eq!(guests.queue(GuestAction::Deny(4)), None, "pressed twice");
        guests.answered(waiting(&[3, 4]), now);
        assert_eq!(guests.take_pending(), Some(let_in.clone()));
        assert_eq!(guests.queue(let_in.clone()), Some(let_in.clone()));
        assert_eq!(guests.queue(GuestAction::Kick(7)), None);
        assert!(!guests.due(now + IDLE_POLL * 10));
        guests.answered(waiting(&[4]), now);
        assert_eq!(guests.take_pending(), Some(GuestAction::Deny(4)));
        assert_eq!(
            guests.queue(GuestAction::Deny(4)),
            Some(GuestAction::Deny(4))
        );
        guests.answered(waiting(&[]), now);
        assert_eq!(guests.take_pending(), Some(GuestAction::Kick(7)));
        assert_eq!(guests.take_pending(), None);
    }

    #[test]
    fn a_pc_without_guests_is_not_asked_again_and_the_manager_reads_often() {
        let now = Instant::now();
        let mut guests = Guests::default();
        assert!(guests.due(now));
        guests.answered(GuestsAnswer::NotOffered, now);
        assert!(!guests.due(now + IDLE_POLL * 10));
        let mut manager = Guests::default();
        manager.answered(GuestsAnswer::Read(Ok(read(true, &[]))), now);
        assert!(!manager.due(now));
        assert!(manager.due(now + Duration::from_millis(GUESTS_POLL_MS)));
        let mut watcher = Guests::default();
        watcher.answered(GuestsAnswer::Read(Ok(read(false, &[]))), now);
        assert!(!watcher.due(now + Duration::from_millis(GUESTS_POLL_MS)));
        assert!(watcher.due(now + IDLE_POLL));
    }

    #[test]
    fn a_failed_change_is_shown() {
        let mut guests = Guests::default();
        let toasts = guests.answered(GuestsAnswer::Changed(Err("gone".into())), Instant::now());
        assert_eq!(toasts, ["Could not change the guests: gone"]);
    }

    #[test]
    fn a_pc_that_only_makes_invites_still_asks_about_the_friend_who_comes() {
        let reads_on = |features: &str| {
            let caps: NativeCapabilities = serde_json::from_str(&format!(
                r#"{{"api_version":1,"host":{{"name":"PC","version":"8.0.2","unique_id":"uid"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
            ))
            .expect("the answer parses");
            let now = Instant::now();
            let mut guests = Guests::default();
            if let Some(answer) = nothing_to_read(&caps) {
                guests.answered(answer, now);
            }
            guests.due(now)
        };
        assert!(reads_on(r#""session.guest-invites""#));
        assert!(reads_on(r#""session.guests""#));
        assert!(!reads_on(r#""library""#));
    }

    #[test]
    fn transient_errors_back_off_and_a_missing_route_ends_the_reads() {
        let now = Instant::now();
        // Transient errors back off exponentially and reset cleanly on recovery.
        let mut transient = Guests::default();
        transient.answered(GuestsAnswer::Read(Err("timeout".into())), now);
        assert!(!transient.due(now + IDLE_POLL - Duration::from_millis(1)));
        assert!(transient.due(now + IDLE_POLL));
        transient.answered(GuestsAnswer::Read(Err("timeout".into())), now);
        assert!(!transient.due(now + IDLE_POLL));
        assert!(transient.due(now + IDLE_POLL * 2));
        transient.answered(GuestsAnswer::Read(Err("timeout".into())), now);
        assert!(transient.due(now + IDLE_POLL * 4));
        transient.answered(GuestsAnswer::Read(Ok(read(true, &[]))), now);
        assert!(transient.due(now + Duration::from_millis(GUESTS_POLL_MS)));

        // Permanent 404 classifies as unsupported without repeated HTTP retries.
        assert!(is_permanent_guests_error(
            &nightjar_core::http::Error::NotFound("/api/native/v1/session/guests".into())
        ));
        assert!(is_permanent_guests_error(
            &nightjar_core::http::Error::Status {
                code: 404,
                message: "Not Found".into()
            }
        ));
        assert!(!is_permanent_guests_error(
            &nightjar_core::http::Error::Status {
                code: 503,
                message: "Busy".into()
            }
        ));
    }
}
