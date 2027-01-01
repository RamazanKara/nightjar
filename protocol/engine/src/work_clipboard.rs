//! Nightjar's Work clipboard adapter for Android and desktop. The platform
//! owns its local clipboard and supplies short, revision-checked operations.
//! No platform callback runs for a viewer or stale Work selection.

use crate::work_consent::{challenge, pin};
use nightjar_policy::workstation::{ClipboardBinding, WorkSession, windows::WindowController};
use rubylight_wire::work_clipboard::Channel;
pub use rubylight_wire::work_clipboard::{
    Access, Error, FileEntry, Format, Invitation, Item, OfferId, Request, Revision,
};
use std::sync::{Mutex, Weak};

/// One pending consent, consumed even on a refused or mismatched reply.
pub struct Pending {
    binding: ClipboardBinding,
    request: Request,
}

impl Pending {
    pub fn new(
        session: &WorkSession,
        binding: ClipboardBinding,
        directions: Access,
    ) -> Result<Self, Error> {
        binding.check(session).map_err(|_| Error::Stale)?;
        if !directions.read && !directions.write {
            return Err(Error::Denied);
        }
        let challenge = challenge().ok_or(Error::Unavailable)?;
        Ok(Self {
            binding,
            request: Request {
                challenge,
                directions,
            },
        })
    }

    pub fn request(&self) -> Request {
        self.request
    }

    fn current(&self, controller: &WindowController) -> bool {
        (self.request.directions.read || self.request.directions.write)
            && self.binding.check(controller.session()).is_ok()
    }

    fn check_tls(
        &self,
        session: &WorkSession,
        tls: &rubylight_wire::work_bind::Client,
    ) -> Result<(), Error> {
        let stamp = self.binding.check(session).map_err(|_| Error::Stale)?;
        if !pin(session, stamp, tls) {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Bind this local consent to the exact authenticated Work generation and
    /// produce the request bytes for the caller to send over TLS.
    pub fn negotiate(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        self.negotiate_mode(session, tls, false)
    }

    pub(crate) fn negotiate_mode(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        interleaved: bool,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        use rubylight_wire::work_bind::Request as Bind;
        self.check_tls(session, tls)?;
        let kind = if interleaved {
            Bind::InterleavedClipboard(self.request)
        } else {
            Bind::Clipboard(self.request)
        };
        let (wire, bytes) = tls.begin(kind)?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    /// The attachment token comes from the same authenticated connection
    /// that supplied the invitation. Do not copy pre-existing clipboard data.
    pub fn accept(
        self,
        session: &WorkSession,
        attachment: &str,
        invite: Invitation,
        baseline: Revision,
    ) -> Result<Clipboard, Error> {
        let stamp = self.binding.check(session).map_err(|_| Error::Stale)?;
        let channel = invite.accept(attachment, stamp.generation, self.request)?;
        let stream = self
            .binding
            .retain_stream(
                session,
                Mutex::new(Some(Stream {
                    channel,
                    local: baseline,
                    offer: None,
                })),
            )
            .map_err(|_| Error::Stale)?;
        Ok(Clipboard {
            binding: self.binding,
            stream,
        })
    }
}

/// One outstanding TLS clipboard negotiation retaining the local consent and
/// the authenticated wire request until the matching reply is consumed.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
}

impl Negotiation {
    pub(crate) fn cancel(self, controller: &mut WindowController) {
        if self.current(controller) {
            controller.stop_clipboard();
        }
    }

    /// Verify this pending clipboard consent is still active on `controller`
    /// without mutating transport state.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        self.pending.current(controller)
    }

    /// Validate local consent and generation again, then consume the matching
    /// TLS reply and install the authenticated clipboard stream.
    pub fn accept(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
        baseline: Revision,
    ) -> Result<Clipboard, Error> {
        self.pending.check_tls(session, tls)?;
        let Self { pending, wire } = self;
        let invitation = tls.finish(wire, response)?;
        let rubylight_wire::work_bind::Invitation::Clipboard(invite) = invitation else {
            return Err(Error::Invalid);
        };
        pending.accept(session, tls.attachment(), invite, baseline)
    }
}

struct Stream {
    channel: Channel,
    local: Revision,
    offer: Option<OfferId>,
}

pub struct Clipboard {
    binding: ClipboardBinding,
    stream: Weak<Mutex<Option<Stream>>>,
}

impl Clipboard {
    /// Verify that this exact clipboard binding, its live stream slot, and the
    /// controller's presentation are still current on `controller`.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        self.with_stream(controller.session(), |_| Ok(())).is_ok()
    }

    /// Immediately close and drop only this old clipboard channel, stopping
    /// the controller's clipboard consent only if it still owns this exact
    /// live binding.
    pub(crate) fn retire(mut self, controller: &mut WindowController) {
        let stop_consent = self.binding.check(controller.session()).is_ok();
        self.close();
        if stop_consent {
            controller.stop_clipboard();
        }
    }

    // The consent owns all key and offer state. Never hold a reference or
    // lock across a platform clipboard callback.
    fn with_stream<T>(
        &self,
        session: &WorkSession,
        f: impl FnOnce(&mut Stream) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.binding.check(session).map_err(|_| Error::Stale)?;
        let slot = self.stream.upgrade().ok_or(Error::Stale)?;
        let mut guard = slot.lock().map_err(|_| Error::Unavailable)?;
        f(guard.as_mut().ok_or(Error::Stale)?)
    }

    fn close(&mut self) {
        if let Some(slot) = self.stream.upgrade() {
            slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        self.stream = Weak::new();
    }

    /// Require the last published offer on this device. The receiving end
    /// checks its own independent clipboard counter before redemption.
    pub fn file_offer(&self, session: &WorkSession, current: Revision) -> Result<OfferId, Error> {
        self.with_stream(session, |stream| {
            if current != stream.local {
                return Err(Error::Stale);
            }
            stream.offer.ok_or(Error::Stale)
        })
    }

    /// Call on explicit copy or a new permitted local revision. The reader
    /// must return only that format from that revision and check it did not
    /// change during the read. File entries carry display names only.
    pub fn copy(
        &mut self,
        session: &WorkSession,
        revision: Revision,
        format: Format,
        read: impl FnOnce(Revision, Format) -> Result<Item, Error>,
    ) -> Result<Vec<u8>, Error> {
        self.with_stream(session, |stream| {
            if !stream.channel.can_send(format == Format::Files) {
                return Err(Error::Denied);
            }
            if revision <= stream.local {
                return Err(Error::Stale);
            }
            Ok(())
        })?;
        let item = read(revision, format)?;
        if item.format() != format {
            return Err(Error::Invalid);
        }
        self.with_stream(session, |stream| {
            let record = stream.channel.seal(&item)?;
            stream.offer = stream.channel.file_offer();
            stream.local = revision;
            Ok(record)
        })
    }

    /// The receiving device samples the destination revision when it queues
    /// the item. Publish only if that revision still matches. File offers
    /// require separate acceptance and a transfer before OS publication.
    pub fn paste(
        &mut self,
        session: &WorkSession,
        expected: Revision,
        record: &[u8],
        apply: impl FnOnce(Revision, Item) -> Result<Revision, Error>,
    ) -> Result<Revision, Error> {
        let item = self.with_stream(session, |stream| {
            let item = stream.channel.open(record)?;
            stream.offer = None;
            if expected < stream.local {
                return Err(Error::Conflict);
            }
            Ok(item)
        })?;
        self.binding.check(session).map_err(|_| Error::Stale)?;
        let applied = apply(expected, item)?;
        if applied <= expected {
            self.close();
            return Err(Error::Conflict);
        }
        self.with_stream(session, |stream| {
            stream.offer = stream.channel.file_offer();
            stream.local = applied;
            Ok(applied)
        })
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_consent::fixtures::{attached_windows, presented, show_window};
    use nightjar_policy::workstation::{AudioDirection, FrameStamp, Role};
    use std::sync::Arc;

    fn bind(session: &mut WorkSession, stamp: FrameStamp) -> Clipboard {
        let access = Access {
            read: true,
            write: true,
            ..Default::default()
        };
        let binding = session.begin_clipboard(stamp).unwrap();
        let pending = Pending::new(session, binding, access).unwrap();
        let (_, invite) = Channel::pair(
            &mut [3; 32],
            [4; 16],
            "test",
            1,
            pending.request().challenge,
            access,
        )
        .unwrap();
        pending
            .accept(session, "test", invite, Revision::new(1).unwrap())
            .unwrap()
    }

    #[test]
    fn idle_channel_retires_on_replacement_stop_or_disconnect() {
        let (mut owner, stamp) = presented(1, Role::Control, 1);
        let mut stale = bind(&mut owner, stamp);
        let mut live = bind(&mut owner, stamp);
        assert!(stale.stream.upgrade().is_none());
        assert_eq!(
            stale.copy(
                &owner,
                Revision::new(2).unwrap(),
                Format::Text,
                |_, _| panic!("stale read")
            ),
            Err(Error::Stale)
        );
        drop(stale);
        assert!(live.stream.upgrade().is_some());
        owner.stop_clipboard();
        assert!(live.stream.upgrade().is_none());
        assert!(matches!(
            live.paste(&owner, Revision::new(1).unwrap(), &[], |_, _| panic!(
                "stale paste"
            )),
            Err(Error::Stale)
        ));
        let last = bind(&mut owner, stamp);
        owner.disconnect();
        assert!(last.stream.upgrade().is_none());
    }

    #[test]
    fn adapter_drop_clears_the_channel_even_before_the_owner_disconnects() {
        let (mut owner, stamp) = presented(1, Role::Control, 1);
        let live = bind(&mut owner, stamp);
        let slot = live.stream.upgrade().unwrap();
        assert!(slot.lock().unwrap().is_some());
        drop(live);
        assert!(slot.lock().unwrap().is_none());
    }

    fn bind_window(controller: &mut WindowController, stamp: FrameStamp) -> (Channel, Clipboard) {
        let access = Access {
            read: true,
            write: true,
            ..Default::default()
        };
        let binding = controller.begin_clipboard(stamp).unwrap();
        let pending = Pending::new(controller.session(), binding, access).unwrap();
        let (host, invite) = Channel::pair(
            &mut [3; 32],
            [4; 16],
            "test",
            1,
            pending.request().challenge,
            access,
        )
        .unwrap();
        let client = pending
            .accept(
                controller.session(),
                "test",
                invite,
                Revision::new(1).unwrap(),
            )
            .unwrap();
        (host, client)
    }

    #[test]
    fn retire_cleans_up_current_clipboard_without_disturbing_other_consents() {
        let (mut controller, stamp) = attached_windows(1, Role::Control, 1);
        show_window(&mut controller, stamp, 1, 1);
        let (_, clip) = bind_window(&mut controller, stamp);
        let pb = controller
            .begin_audio(stamp, AudioDirection::Playback)
            .unwrap();
        let mic = controller
            .begin_audio(stamp, AudioDirection::Microphone)
            .unwrap();
        let (file, _file_obj) = controller.session().begin_file(stamp, 1u8).unwrap();

        let slot = clip.stream.upgrade().unwrap();
        assert!(clip.current(&controller));

        clip.retire(&mut controller);
        assert!(slot.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&slot), 1);

        // Audio, file transfers, and presentation remain intact.
        assert!(pb.check(controller.session()).is_ok());
        assert!(mic.check(controller.session()).is_ok());
        assert!(file.check(controller.session()).is_ok());
        assert_eq!(controller.session().presented_frame(), Some(stamp));

        // A locally closed handle reports not current, and retiring clears its dead consent.
        let (_, mut closed) = bind_window(&mut controller, stamp);
        let closed_slot = closed.stream.upgrade().unwrap();
        closed.close();
        assert!(!closed.current(&controller));
        closed.retire(&mut controller);
        assert!(closed_slot.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&closed_slot), 1);
    }

    #[test]
    fn retire_preserves_replacement_and_other_controller_and_pending_tracks_consent() {
        let (mut controller, stamp) = attached_windows(1, Role::Control, 1);
        show_window(&mut controller, stamp, 1, 1);
        let (mut other, other_stamp) = attached_windows(1, Role::Control, 1);
        show_window(&mut other, other_stamp, 1, 1);
        assert_eq!(stamp, other_stamp);

        // Retiring a superseded handle never stops the replacement consent.
        let (_, old_clip) = bind_window(&mut controller, stamp);
        let (mut live_host, mut live_clip) = bind_window(&mut controller, stamp);
        assert!(!old_clip.current(&controller));
        assert!(live_clip.current(&controller));
        old_clip.retire(&mut controller);
        assert!(live_clip.current(&controller));

        // Retiring a foreign handle closes its own slot without disturbing `controller`.
        let (_, other_clip) = bind_window(&mut other, other_stamp);
        let other_slot = other_clip.stream.upgrade().unwrap();
        assert!(!other_clip.current(&controller));
        other_clip.retire(&mut controller);
        assert!(other_slot.lock().unwrap().is_none());
        assert!(live_clip.current(&controller));

        let record = live_clip
            .copy(
                controller.session(),
                Revision::new(2).unwrap(),
                Format::Text,
                |_, _| Ok(Item::Text("ok".to_owned())),
            )
            .unwrap();
        assert!(live_host.open(&record).unwrap() == Item::Text("ok".to_owned()));

        // Pending preconditions backing `Negotiation::current` stay scoped to this controller.
        let access = Access {
            read: true,
            write: true,
            ..Default::default()
        };
        let binding = other.begin_clipboard(other_stamp).unwrap();
        let pending = Pending::new(other.session(), binding, access).unwrap();
        assert!(pending.current(&other));
        assert!(!pending.current(&controller));
        other.stop_audio(AudioDirection::Playback);
        assert!(pending.current(&other));

        let binding2 = other.begin_clipboard(other_stamp).unwrap();
        let pending2 = Pending::new(other.session(), binding2, access).unwrap();
        assert!(!pending.current(&other));
        assert!(pending2.current(&other));
        other.stop_video();
        assert!(!pending2.current(&other));
    }
}
