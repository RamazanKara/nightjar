//! Guests from other devices on the game this TV plays (feature `session.guests`), kept as the
//! desktop keeps them (`desktop-media/src/stream/guests.rs`): a device that wants to join opens
//! the stream controls on their Guests page with Let in and Deny; the Guests page also changes
//! what each guest may do, hands over the keyboard and mouse, kicks or blocks a guest and makes an
//! invite to play over the internet. Read on changes with newer hosts, periodically with older ones.

use std::time::{Duration, Instant};

use nightjar_core::http::{GUESTS_POLL_MS, GuestAction, GuestReader, HostClient, InviteCreate, InviteCreated, SessionGuests};
use nightjar_desktop_config::strings::trf;

use crate::power::native_error;

/// How often a device that doesn't manage the guests looks again: it may become the device playing.
const IDLE_POLL: Duration = Duration::from_secs(10);

pub use nightjar_core::http::GuestsAnswer;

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
    /// The name of a new join request to put on screen, until the stream takes it.
    prompt: Option<String>,
    busy: bool,
    /// An action pressed while a read or another action was out: sent once that answers.
    pending: Option<GuestAction>,
    pub reader: GuestReader,
    may_invite: bool,
    pub invite: Invite,
}

fn poll_after(read: Option<&SessionGuests>) -> Duration {
    if read.is_some_and(|r| r.manage) {
        Duration::from_millis(GUESTS_POLL_MS)
    } else {
        IDLE_POLL
    }
}

impl Guests {
    /// Whether the stream controls show Guests: this TV manages the guests of its game.
    pub fn shown(&self) -> bool {
        self.read.as_ref().is_some_and(|r| r.manage)
    }

    pub fn read(&self) -> Option<&SessionGuests> {
        self.read.as_ref()
    }

    pub fn may_invite(&self) -> bool {
        self.may_invite
    }

    pub fn offered(&self) -> Option<bool> {
        self.offered
    }

    /// Takes the PC's answer; returns the lines to show (a failed change).
    pub fn answered(&mut self, answer: GuestsAnswer, now: Instant) -> Vec<String> {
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
                self.reader.answered(now, &read);
                let new: Vec<(u32, String)> = read
                    .new_requests(&self.announced)
                    .map(|r| (r.id, r.name.clone()))
                    .collect();
                for (id, name) in new {
                    self.announced.push(id);
                    self.prompt.get_or_insert(name);
                }
                // A Let in or Deny kept while this read was out answers nothing once the request
                // is gone: it is dropped, not sent to fail.
                let request = match &self.pending {
                    Some(GuestAction::Approve { id, .. } | GuestAction::Deny(id)) => Some(*id),
                    _ => None,
                };
                if request.is_some_and(|id| !read.waiting.iter().any(|r| r.id == id)) {
                    self.pending = None;
                }
                self.read = Some(read);
                Vec::new()
            }
            GuestsAnswer::Read(Err(error)) => {
                crate::logf!("guests not read: {error}");
                self.reader.retry(now + poll_after(self.read.as_ref()));
                Vec::new()
            }
            GuestsAnswer::Changed(Err(error)) => vec![trf("Could not change the guests: {}", &[&error])],
            GuestsAnswer::MayInvite(_) | GuestsAnswer::Invite(_) => Vec::new(),
        }
    }

    /// Whether a read is due at `now`; marks it as out when it is.
    pub fn start_read(&mut self, now: Instant) -> bool {
        let due = self.offered != Some(false)
            && !self.busy
            && self.pending.is_none()
            && self.reader.due(now);
        if due {
            self.busy = true;
        }
        due
    }

    /// A read that could not start after all.
    pub fn read_failed(&mut self) {
        self.busy = false;
        self.reader.retry(Instant::now() + IDLE_POLL);
    }

    /// The name of a join request that came in since the last call.
    pub fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    /// `action` to send now, or None when a read or another action is out: then it is kept and
    /// [`Self::take_pending`] hands it over once that answers.
    pub fn queue(&mut self, action: GuestAction) -> Option<GuestAction> {
        if self.busy {
            self.pending = Some(action);
            return None;
        }
        self.busy = true;
        Some(action)
    }

    pub fn take_pending(&mut self) -> Option<GuestAction> {
        if self.busy { None } else { self.pending.take() }
    }
}

pub fn act(client: &HostClient, action: &GuestAction) -> GuestsAnswer {
    GuestsAnswer::Changed(client.guest_action(action).map_err(|e| native_error(&e)))
}

pub fn make_invite(client: &HostClient) -> GuestsAnswer {
    GuestsAnswer::Invite(client.create_invite(&InviteCreate::default()).map_err(|e| native_error(&e)))
}
