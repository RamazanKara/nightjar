//! Nightjar's Work WebAuthn adapter for Android and desktop.
//!
//! Binds controller-only `RWWA` v1 channels to one local [`WorkSession`] and
//! its exact currently presented [`FrameStamp`]. No platform CTAP2 / WebAuthn
//! I/O runs here; callers poll authenticated records and seal explicit
//! responses or cancellations only after confirming the RP ID with the user.

use crate::work_consent::{challenge, pin};
use nightjar_policy::workstation::{
    FrameStamp, Refusal, WebAuthnBinding, WorkSession, windows::WindowController,
};
use rubylight_wire::work_webauthn::Channel;
pub use rubylight_wire::work_webauthn::{
    CancelReason, Error, Invitation, MAX_RP_ID_LEN, MAX_TIMEOUT_MS, MAX_WEBAUTHN_PAYLOAD,
    NTE_USER_CANCELLED, Record, Request,
};
use std::collections::VecDeque;
use std::sync::{Mutex, Weak};

/// Maximum queued incoming `RWWA` records kept locally per channel.
pub const MAX_INCOMING_RECORDS: usize = 8;

const fn refusal_error(refusal: Refusal) -> Error {
    match refusal {
        Refusal::NotOwner => Error::Denied,
        _ => Error::Stale,
    }
}

/// Immediately retire local Work WebAuthn consent on the session.
pub fn stop(session: &mut WorkSession) {
    session.stop_webauthn();
}

/// One pending local Work WebAuthn consent, consumed even on a refused or
/// mismatched host invitation.
pub struct Pending {
    binding: WebAuthnBinding,
    request: Request,
}

impl Pending {
    pub fn new(session: &mut WorkSession, stamp: FrameStamp) -> Result<Self, Error> {
        Self::begin(|| session.begin_webauthn(stamp))
    }

    /// The multi-window controller owns the session and retires consent when
    /// the last presented surface disappears.
    pub fn for_windows(windows: &mut WindowController, stamp: FrameStamp) -> Result<Self, Error> {
        Self::begin(|| windows.begin_webauthn(stamp))
    }

    fn begin(bind: impl FnOnce() -> Result<WebAuthnBinding, Refusal>) -> Result<Self, Error> {
        let challenge = challenge().ok_or(Error::Unavailable)?;
        let binding = bind().map_err(refusal_error)?;
        Ok(Self {
            binding,
            request: Request { challenge },
        })
    }

    pub fn request(&self) -> Request {
        self.request
    }

    fn current(&self, controller: &WindowController) -> bool {
        self.binding.is_active() && self.binding.check(controller.session()).is_ok()
    }

    fn check_tls(
        &self,
        session: &WorkSession,
        tls: &rubylight_wire::work_bind::Client,
    ) -> Result<(), Error> {
        let stamp = self.binding.check(session).map_err(refusal_error)?;
        if !pin(session, stamp, tls) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Bind this local consent to the exact authenticated Work generation and
    /// produce the `RWBN` kind 10 request bytes for the caller to send over TLS.
    pub fn negotiate(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        self.check_tls(session, tls)?;
        let (wire, bytes) =
            tls.begin(rubylight_wire::work_bind::Request::WebAuthn(self.request))?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    /// Accept a host WebAuthn invitation from the same authenticated owner
    /// attachment and generation that owns this local consent binding.
    pub fn accept(
        self,
        session: &WorkSession,
        attachment: &str,
        invite: Invitation,
    ) -> Result<WebAuthn, Error> {
        let stamp = self.binding.check(session).map_err(refusal_error)?;
        let channel = invite.accept(attachment, stamp.generation, self.request)?;
        let stream = self
            .binding
            .retain_stream(
                session,
                Mutex::new(Some(Stream {
                    channel,
                    incoming: VecDeque::with_capacity(MAX_INCOMING_RECORDS),
                })),
            )
            .map_err(refusal_error)?;
        Ok(WebAuthn {
            binding: self.binding,
            stream,
        })
    }
}

/// An in-flight `RWBN` kind 10 negotiation waiting for the host's signed reply.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
}

impl Negotiation {
    pub fn current(&self, controller: &WindowController) -> bool {
        self.pending.current(controller)
    }

    pub fn cancel(self, controller: &mut WindowController) {
        if self.pending.current(controller) {
            controller.stop_webauthn();
        }
    }

    pub fn accept(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        reply: &[u8],
    ) -> Result<WebAuthn, Error> {
        self.pending.check_tls(session, tls)?;
        let rubylight_wire::work_bind::Invitation::WebAuthn(invite) =
            tls.finish(self.wire, reply)?
        else {
            return Err(Error::Invalid);
        };
        self.pending.accept(session, tls.attachment(), invite)
    }
}

struct Stream {
    channel: Channel,
    incoming: VecDeque<Record>,
}

/// Live client-side `RWWA` v1 endpoint tied to local controller consent.
pub struct WebAuthn {
    binding: WebAuthnBinding,
    stream: Weak<Mutex<Option<Stream>>>,
}

impl WebAuthn {
    pub fn current(&self, controller: &WindowController) -> bool {
        self.binding.is_active()
            && self.stream.strong_count() > 0
            && self.binding.check(controller.session()).is_ok()
    }

    pub fn retire(self, controller: &mut WindowController) {
        if let Some(cell) = self.stream.upgrade()
            && let Ok(mut guard) = cell.lock()
        {
            *guard = None;
        }
        if self.binding.is_active() {
            controller.stop_webauthn();
        }
    }

    fn with_stream<T>(
        &self,
        session: &WorkSession,
        f: impl FnOnce(&mut Stream) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.binding.check(session).map_err(refusal_error)?;
        let cell = self.stream.upgrade().ok_or(Error::Stale)?;
        let mut guard = cell.lock().map_err(|_| Error::Unavailable)?;
        let stream = guard.as_mut().ok_or(Error::Stale)?;
        f(stream)
    }

    /// Authenticate and enqueue one incoming host `RWWA` record.
    pub fn receive(&mut self, session: &WorkSession, bytes: &[u8]) -> Result<(), Error> {
        self.with_stream(session, |stream| {
            if stream.incoming.len() >= MAX_INCOMING_RECORDS {
                return Err(Error::Conflict);
            }
            let record = stream.channel.open(bytes)?;
            stream.incoming.push_back(record);
            Ok(())
        })
    }

    /// Pop the next authenticated incoming host `RWWA` record, if any.
    pub fn take_record(&mut self, session: &WorkSession) -> Result<Option<Record>, Error> {
        self.with_stream(session, |stream| Ok(stream.incoming.pop_front()))
    }

    /// Seal a signed WebAuthn response (or HRESULT error with empty CBOR).
    pub fn seal_response(
        &mut self,
        session: &WorkSession,
        ceremony_id: [u8; 16],
        status: u32,
        cbor: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let record = Record::response(ceremony_id, status, cbor)?;
        self.with_stream(session, |stream| stream.channel.seal(&record))
    }

    /// Seal an explicit cancellation record for an in-flight ceremony.
    pub fn seal_cancel(
        &mut self,
        session: &WorkSession,
        ceremony_id: [u8; 16],
        reason: CancelReason,
    ) -> Result<Vec<u8>, Error> {
        let record = Record::cancel(ceremony_id, reason)?;
        self.with_stream(session, |stream| stream.channel.seal(&record))
    }

    /// Seal a WebAuthn version negotiation record.
    pub fn seal_version(
        &mut self,
        session: &WorkSession,
        api_version: u32,
    ) -> Result<Vec<u8>, Error> {
        let record = Record::version(api_version)?;
        self.with_stream(session, |stream| stream.channel.seal(&record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_consent::fixtures::presented;
    use nightjar_policy::workstation::Role;
    use rubylight_wire::work_webauthn::Channel as WireChannel;

    #[test]
    fn adapter_enforces_owner_consent_and_round_trips_records() {
        let (mut session, stamp) = presented(1, Role::Control, 11);
        let pending = Pending::new(&mut session, stamp).unwrap();
        let mut secret = [0x3c; 32];
        let (mut host, invite) = WireChannel::pair(
            &mut secret,
            [0x5a; 16],
            "tok_webauthn_1",
            stamp.generation,
            pending.request(),
        )
        .unwrap();
        let mut client = pending.accept(&session, "tok_webauthn_1", invite).unwrap();

        let cid = [0x71; 16];
        let req = Record::request(cid, "github.com", 30_000, &[0xa1, 0x01]).unwrap();
        let wire_req = host.seal(&req).unwrap();
        client.receive(&session, &wire_req).unwrap();
        assert_eq!(client.take_record(&session).unwrap(), Some(req));

        let wire_resp = client
            .seal_response(&session, cid, 0, &[0xa2, 0x02, 0x03])
            .unwrap();
        assert_eq!(
            host.open(&wire_resp).unwrap(),
            Record::response(cid, 0, &[0xa2, 0x02, 0x03]).unwrap()
        );

        let wire_cancel = client
            .seal_cancel(&session, cid, CancelReason::UserCancelled)
            .unwrap();
        assert_eq!(
            host.open(&wire_cancel).unwrap(),
            Record::cancel(cid, CancelReason::UserCancelled).unwrap()
        );

        // Stopping consent immediately fences further receive or seal.
        stop(&mut session);
        assert!(
            client
                .seal_cancel(&session, cid, CancelReason::UserCancelled)
                .is_err()
        );
    }

    #[test]
    fn viewer_cannot_create_pending_webauthn_binding() {
        let (mut session, stamp) = presented(1, Role::Viewer, 3);
        assert_eq!(Pending::new(&mut session, stamp).err(), Some(Error::Denied));
    }
}
