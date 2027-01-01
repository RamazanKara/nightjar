//! One guest-list worker per stream and read deadlines for current and older hosts.

pub use nightjar_policy::http::{
    FEATURE_GUEST_INVITES, FEATURE_SESSION_GUESTS, GUEST_CONTROLLER, GUEST_KEYBOARD_MOUSE,
    GUEST_PERMISSIONS, GUEST_VIEW, GUESTS_POLL_MS, GuestAction, GuestNotice, GuestRequest,
    INVITED_JOINS_ONLY, InviteCreate, InviteCreated, SessionGuest, SessionGuests, guest_ended,
    guest_notice,
};

use super::{Client, NativeCapabilities};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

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

/// Whether a guest endpoint error indicates permanent lack of support (e.g. HTTP 404).
fn is_permanent_guests_error(err: &super::Error) -> bool {
    use super::Error;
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

/// One worker per stream, shared by desktop, Apple and webOS. Only the owner
/// decides when a read may start, so an action and a refresh cannot overtake one another.
#[derive(Default)]
pub struct GuestReader {
    worker: Option<mpsc::Sender<bool>>,
    notices: bool,
    quiet: bool,
    next: Option<Instant>,
    // A friend retrying a join cannot make the owner read continuously.
    earliest: Option<Instant>,
    changed: bool,
}

impl GuestReader {
    pub fn new(notices: bool) -> Self {
        Self {
            notices,
            ..Self::default()
        }
    }

    /// Keep a change received during a read or a menu action until the next read starts.
    pub fn changed(&mut self) {
        self.changed |= self.notices;
    }

    pub fn due(&self, now: Instant) -> bool {
        (self.changed && self.earliest.is_none_or(|at| now >= at))
            || (!self.quiet && self.next.is_none_or(|at| now >= at))
    }

    pub fn retry(&mut self, at: Instant) {
        self.quiet = false;
        self.earliest = Some(Instant::now() + Duration::from_millis(GUESTS_POLL_MS));
        self.next = Some(at);
    }

    pub fn answered(&mut self, now: Instant, read: &SessionGuests) {
        self.earliest = Some(now + Duration::from_millis(GUESTS_POLL_MS));
        self.quiet = self.notices && read.quiet;
        let interval = if self.notices {
            Duration::from_secs(30)
        } else if read.manage {
            Duration::from_millis(GUESTS_POLL_MS)
        } else {
            Duration::from_secs(10)
        };
        self.next = Some(now + interval);
    }

    /// The client and callback belong to one stream. Dropping the sender stops the
    /// worker without waiting for any network call still in progress.
    pub fn request<P: 'static>(
        &mut self,
        capabilities: bool,
        client: impl FnOnce() -> Option<Arc<Client<P>>>,
        send: impl Fn(GuestsAnswer) + Send + 'static,
    ) -> bool {
        if self.worker.is_none() {
            let Some(client) = client() else { return false };
            let (tx, rx) = mpsc::channel();
            let started = std::thread::Builder::new()
                .name("guests-poll".into())
                .spawn(move || {
                    for ask in rx {
                        let answer = read(&client, ask, &send);
                        let done = matches!(answer, GuestsAnswer::NotOffered);
                        send(answer);
                        if done {
                            break;
                        }
                    }
                });
            if started.is_err() {
                return false;
            }
            self.worker = Some(tx);
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|tx| tx.send(capabilities).is_ok())
        {
            self.changed = false;
            true
        } else {
            self.worker = None;
            false
        }
    }
}

fn read<P>(client: &Client<P>, capabilities: bool, send: impl Fn(GuestsAnswer)) -> GuestsAnswer {
    if capabilities {
        match client.native_capabilities_with_files() {
            Ok(caps) => {
                if let Some(answer) = nothing_to_read(&caps) {
                    return answer;
                }
                send(GuestsAnswer::MayInvite(caps.may_invite()));
            }
            Err(e) if is_permanent_guests_error(&e) => return GuestsAnswer::NotOffered,
            Err(e) => return GuestsAnswer::Read(Err(e.to_string())),
        }
    }
    match client.session_guests() {
        Ok(guests) => GuestsAnswer::Read(Ok(guests)),
        Err(e) if is_permanent_guests_error(&e) => GuestsAnswer::NotOffered,
        Err(e) => GuestsAnswer::Read(Err(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pc_that_only_makes_invites_still_asks_about_the_friend_who_comes() {
        let reads_on = |features: &str| {
            let caps: NativeCapabilities = serde_json::from_str(&format!(
                r#"{{"api_version":1,"host":{{"name":"PC","version":"8.0.2","unique_id":"uid"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
            ))
            .expect("the answer parses");
            nothing_to_read(&caps).is_none()
        };
        assert!(reads_on(r#""session.guest-invites""#));
        assert!(reads_on(r#""session.guests""#));
        assert!(!reads_on(r#""library""#));
    }

    #[test]
    fn permanent_errors_end_guest_reads() {
        // Permanent 404 classifies as unsupported without repeated HTTP retries.
        assert!(is_permanent_guests_error(&super::super::Error::NotFound(
            "/api/native/v1/session/guests".into()
        )));
        assert!(is_permanent_guests_error(&super::super::Error::Status {
            code: 404,
            message: "Not Found".into()
        }));
        assert!(!is_permanent_guests_error(&super::super::Error::Status {
            code: 503,
            message: "Busy".into()
        }));
    }

    #[test]
    fn a_burst_of_guest_changes_waits_two_seconds_then_reads_once() {
        let start = Instant::now();
        let mut reader = GuestReader::new(true);
        let list = SessionGuests {
            manage: true,
            quiet: true,
            ..Default::default()
        };
        reader.answered(start, &list);
        for i in 0..50 {
            reader.changed();
            assert!(!reader.due(start + Duration::from_millis(i * 2)));
        }
        assert!(!reader.due(start + Duration::from_millis(1_999)));
        assert!(reader.due(start + Duration::from_secs(2)));
        // A notice after a longer pause can be read immediately.
        let mut idle = GuestReader::new(true);
        idle.answered(start, &list);
        idle.changed();
        assert!(idle.due(start + Duration::from_secs(60)));
    }

    #[test]
    fn only_announced_changes_can_park_guest_reads() {
        let now = Instant::now();
        let mut list = SessionGuests {
            manage: true,
            quiet: true,
            ..Default::default()
        };
        for notices in [false, true] {
            let mut reader = GuestReader::new(notices);
            assert!(reader.due(now));
            reader.answered(now, &list);
            assert!(!reader.due(now + Duration::from_millis(1999)));
            assert_eq!(reader.due(now + Duration::from_secs(2)), !notices);
            assert_eq!(reader.due(now + Duration::from_secs(120)), !notices);
        }
        let mut reader = GuestReader::new(true);
        list.quiet = false;
        reader.answered(now, &list);
        assert!(!reader.due(now + Duration::from_secs(29)));
        assert!(reader.due(now + Duration::from_secs(30)));
        reader.changed();
        list.quiet = true;
        reader.answered(now, &list);
        assert!(
            reader.due(now + Duration::from_millis(GUESTS_POLL_MS)),
            "a change raced the answer"
        );
    }
}
