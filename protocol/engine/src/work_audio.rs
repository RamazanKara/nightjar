//! Nightjar's Work audio adapter for Android and desktop.
//!
//! Playback and microphone consent are bound independently to one local
//! [`WorkSession`] and its exact currently presented [`FrameStamp`]. No OS
//! audio API runs here; callers supply short output and capture callbacks,
//! and no raw samples are ever delivered to a viewer or stale selection.

use crate::work_consent::{challenge, pin};
use nightjar_policy::workstation::{
    AudioBinding, AudioDirection, FrameStamp, Refusal, WorkSession, windows::WindowController,
};
use rubylight_wire::work_audio::Channel;
pub use rubylight_wire::work_audio::{Block, Direction, Error, Invitation, Request};
use std::collections::VecDeque;
use std::sync::{Mutex, Weak};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

/// Maximum queued playback blocks kept locally; overflow drops the oldest
/// block so playout stays bounded and fresh.
pub const MAX_PLAYBACK_BLOCKS: usize = 8;

/// Maximum age of a queued playback block before playout discards it.
pub use rubylight_wire::work_audio::BLOCK_EXPIRY as PLAYBACK_EXPIRY;

const fn policy_direction(direction: Direction) -> AudioDirection {
    match direction {
        Direction::Playback => AudioDirection::Playback,
        Direction::Microphone => AudioDirection::Microphone,
    }
}

const fn refusal_error(refusal: Refusal) -> Error {
    match refusal {
        Refusal::NotOwner => Error::Denied,
        _ => Error::Stale,
    }
}

/// Stop one direction of Work audio on the local session (for example on user
/// stop or an explicit local route change) without disturbing the other.
pub fn stop(session: &mut WorkSession, direction: Direction) {
    session.stop_audio(policy_direction(direction));
}

/// One pending local Work audio consent for a single direction, consumed even
/// on a refused or mismatched host invitation.
pub struct Pending {
    binding: AudioBinding,
    request: Request,
}

impl Pending {
    pub fn new(
        session: &mut WorkSession,
        stamp: FrameStamp,
        direction: Direction,
    ) -> Result<Self, Error> {
        Self::begin(direction, |d| session.begin_audio(stamp, d))
    }

    /// The multi-window controller owns the session and retires consent
    /// when the last presented surface disappears.
    pub fn for_windows(
        windows: &mut WindowController,
        stamp: FrameStamp,
        direction: Direction,
    ) -> Result<Self, Error> {
        Self::begin(direction, |d| windows.begin_audio(stamp, d))
    }

    fn begin(
        direction: Direction,
        bind: impl FnOnce(AudioDirection) -> Result<AudioBinding, Refusal>,
    ) -> Result<Self, Error> {
        let challenge = challenge().ok_or(Error::Unavailable)?;
        let binding = bind(policy_direction(direction)).map_err(refusal_error)?;
        Ok(Self {
            binding,
            request: Request {
                challenge,
                direction,
            },
        })
    }

    pub fn request(&self) -> Request {
        self.request
    }

    fn current(&self, controller: &WindowController) -> bool {
        self.binding.direction() == policy_direction(self.request.direction)
            && self.binding.is_active()
            && self.binding.check(controller.session()).is_ok()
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
    /// produce the request bytes for the caller to send over TLS.
    pub fn negotiate(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        self.check_tls(session, tls)?;
        let (wire, bytes) = tls.begin(rubylight_wire::work_bind::Request::Audio(self.request))?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    /// Accept a host audio invitation from the same authenticated owner
    /// attachment and generation that owns this local consent binding.
    pub fn accept(
        self,
        session: &WorkSession,
        attachment: &str,
        invite: Invitation,
    ) -> Result<Audio, Error> {
        let stamp = self.binding.check(session).map_err(refusal_error)?;
        let channel = invite.accept(attachment, stamp.generation, self.request)?;
        if channel.direction() != self.request.direction {
            return Err(Error::Stale);
        }
        let stream = self
            .binding
            .retain_stream(
                session,
                Mutex::new(Some(Stream {
                    channel,
                    queue: VecDeque::with_capacity(MAX_PLAYBACK_BLOCKS),
                    last_time: None,
                })),
            )
            .map_err(refusal_error)?;
        Ok(Audio {
            binding: self.binding,
            direction: self.request.direction,
            stream,
        })
    }
}

/// One outstanding TLS audio negotiation retaining the local consent and the
/// authenticated wire request until the matching reply is consumed.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
}

impl Negotiation {
    pub(crate) fn cancel(self, controller: &mut WindowController) {
        if self.current(controller) {
            controller.stop_audio(policy_direction(self.pending.request.direction));
        }
    }

    /// Verify this pending audio consent is still active on `controller`
    /// without mutating transport state.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        self.pending.current(controller)
    }

    /// Validate local consent and generation again, then consume the matching
    /// TLS reply and install the authenticated audio stream.
    pub fn accept(
        self,
        session: &WorkSession,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<Audio, Error> {
        self.pending.check_tls(session, tls)?;
        let Self { pending, wire } = self;
        let invitation = tls.finish(wire, response)?;
        let rubylight_wire::work_bind::Invitation::Audio(invite) = invitation else {
            return Err(Error::Invalid);
        };
        pending.accept(session, tls.attachment(), invite)
    }
}

struct QueuedBlock {
    received_at: Instant,
    block: Block,
}

/// Result of authenticating one playback record with its local first-byte time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlaybackReceipt {
    Queued,
    Expired,
}

/// One bound direction of Work audio. Output and microphone callbacks run only
/// while the exact local owner binding remains active.
pub struct Audio {
    binding: AudioBinding,
    direction: Direction,
    stream: Weak<Mutex<Option<Stream>>>,
}

struct Stream {
    channel: Channel,
    queue: VecDeque<QueuedBlock>,
    last_time: Option<Instant>,
}

impl Stream {
    fn advance_time(&mut self, now: Instant) -> Result<(), Error> {
        if self.last_time.is_some_and(|prev| now < prev) {
            return Err(Error::Stale);
        }
        self.last_time = Some(now);
        while let Some(front) = self.queue.front() {
            if now.saturating_duration_since(front.received_at) >= PLAYBACK_EXPIRY {
                self.queue.pop_front();
            } else {
                break;
            }
        }
        Ok(())
    }
}

impl Audio {
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// Verify that this exact audio binding, its live stream slot, and the
    /// controller's presentation are still current on `controller`.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        self.binding.direction() == policy_direction(self.direction)
            && self.binding.is_active()
            && self.binding.check(controller.session()).is_ok()
            && self.with_stream(|_| Ok(())).is_ok()
    }

    /// Immediately close and drop only this old audio channel, stopping the
    /// matching controller direction consent only if it still owns this exact
    /// live binding.
    pub(crate) fn retire(mut self, controller: &mut WindowController) {
        let stop_consent = self.binding.direction() == policy_direction(self.direction)
            && self.binding.is_active()
            && self.binding.check(controller.session()).is_ok();
        self.close();
        if stop_consent {
            controller.stop_audio(policy_direction(self.direction));
        }
    }

    fn check(&self, session: &WorkSession, expected: Direction) -> Result<(), Error> {
        if self.direction != expected {
            return Err(Error::Denied);
        }
        self.binding.check(session).map_err(refusal_error)?;
        Ok(())
    }

    // Keep the key and queued samples alive only for this operation. The
    // session drops them on loss. Never call a device while holding the lock.
    fn with_stream<T>(&self, f: impl FnOnce(&mut Stream) -> Result<T, Error>) -> Result<T, Error> {
        let stream = self.stream.upgrade().ok_or(Error::Stale)?;
        let mut guard = stream.lock().map_err(|_| Error::Unavailable)?;
        f(guard.as_mut().ok_or(Error::Stale)?)
    }

    /// Authenticate and buffer one playback record in the bounded local queue.
    pub fn receive_playback(
        &mut self,
        session: &WorkSession,
        record: &[u8],
        now: Instant,
    ) -> Result<(), Error> {
        self.receive_playback_since(session, record, now, now)
            .map(|_| ())
    }

    /// A fragmented block ages from the first observed byte. Local playout
    /// may have advanced the stream clock while the rest was in flight.
    pub(crate) fn receive_playback_since(
        &mut self,
        session: &WorkSession,
        record: &[u8],
        started: Instant,
        now: Instant,
    ) -> Result<PlaybackReceipt, Error> {
        self.check(session, Direction::Playback)?;
        if started > now {
            return Err(Error::Stale);
        }
        self.with_stream(|stream| {
            stream.advance_time(now)?;
            let block = stream.channel.open(record)?;
            // Authenticate expired records to advance the channel sequence,
            // but never let them occupy the queue or displace fresh samples.
            if now.duration_since(started) >= PLAYBACK_EXPIRY {
                return Ok(PlaybackReceipt::Expired);
            }
            if stream.queue.len() == MAX_PLAYBACK_BLOCKS {
                stream.queue.pop_front();
            }
            stream.queue.push_back(QueuedBlock {
                received_at: started,
                block,
            });
            Ok(PlaybackReceipt::Queued)
        })
    }

    /// Deliver only a fresh block to the original owner, retaining the local
    /// first-byte observation time for downstream playout freshness checks.
    pub fn play_with_started(
        &mut self,
        session: &WorkSession,
        now: Instant,
        deliver: impl FnOnce(&[i16], Instant) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.check(session, Direction::Playback)?;
        let next = self.with_stream(|stream| {
            let empty = stream.queue.is_empty();
            stream.advance_time(now)?;
            stream.queue.pop_front().ok_or(if empty {
                Error::Unavailable
            } else {
                Error::Stale
            })
        })?;
        self.check(session, Direction::Playback)?;
        deliver(next.block.samples(), next.received_at)
    }

    /// Deliver only a fresh block to the original owner.
    pub fn play(
        &mut self,
        session: &WorkSession,
        now: Instant,
        deliver: impl FnOnce(&[i16]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.play_with_started(session, now, |samples, _started| deliver(samples))
    }

    /// An explicitly closed microphone must never call the capture callback.
    pub fn microphone(
        &mut self,
        session: &WorkSession,
        capture: impl FnOnce() -> Result<Block, Error>,
    ) -> Result<Vec<u8>, Error> {
        self.check(session, Direction::Microphone)?;
        self.with_stream(|_| Ok(()))?;
        let block = capture()?;
        if block.direction() != Direction::Microphone {
            return Err(Error::Invalid);
        }
        self.check(session, Direction::Microphone)?;
        self.with_stream(|s| s.channel.seal(&block))
    }

    pub fn close(&mut self) {
        if let Some(stream) = self.stream.upgrade() {
            stream.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        self.stream = Weak::new();
    }

    #[cfg(test)]
    fn queued(&self) -> usize {
        self.with_stream(|s| Ok(s.queue.len())).unwrap_or(0)
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_consent::fixtures::{attached, attached_windows, presented, show_window};
    use nightjar_policy::workstation::{LossReason, PresentationId, Role, Scope};
    use std::sync::Arc;

    const OWNER: &str = "local-audio-attachment";

    fn ok<T>(result: Result<T, Error>) -> T {
        match result {
            Ok(value) => value,
            Err(_) => panic!("unexpected work_audio error"),
        }
    }

    fn samples(direction: Direction, marker: i16) -> Vec<i16> {
        let len = direction.samples();
        assert!(len > 0);
        let mut buf = vec![marker; len];
        buf[0] = marker;
        buf[len - 1] = marker.wrapping_neg();
        buf
    }

    fn block(direction: Direction, marker: i16) -> Block {
        ok(Block::new(direction, &samples(direction, marker)))
    }

    fn pair(
        session: &mut WorkSession,
        stamp: FrameStamp,
        direction: Direction,
        seed: u8,
    ) -> (Channel, Audio) {
        let pending = ok(Pending::new(session, stamp, direction));
        let req = pending.request();
        assert_ne!(req.challenge, [0u8; 16]);
        assert!(req.direction == direction);
        let mut secret = [seed; 32];
        let (host, invite) = ok(Channel::pair(
            &mut secret,
            [seed; 16],
            OWNER,
            stamp.generation,
            req,
        ));
        let client = ok(pending.accept(session, OWNER, invite));
        assert!(client.direction() == direction);
        (host, client)
    }

    #[test]
    fn fragmented_playback_expires_from_first_byte_even_if_local_playout_advanced() {
        let (mut session, stamp) = presented(1, Role::Control, 4);
        let (mut host, mut client) = pair(&mut session, stamp, Direction::Playback, 1);
        let start = Instant::now();
        let end = start + PLAYBACK_EXPIRY;
        let late = ok(host.seal(&block(Direction::Playback, 11)));
        assert_eq!(
            client.play(&session, start + Duration::from_millis(2), |_| panic!()),
            Err(Error::Unavailable)
        );
        assert_eq!(
            ok(client.receive_playback_since(&session, &late, start, end)),
            PlaybackReceipt::Expired
        );
        assert_eq!(
            client.play(&session, end, |_| panic!()),
            Err(Error::Unavailable)
        );
        let fresh = ok(host.seal(&block(Direction::Playback, 12)));
        assert_eq!(
            ok(client.receive_playback_since(&session, &fresh, end, end)),
            PlaybackReceipt::Queued
        );
        ok(client.play(&session, end, |samples| {
            assert_eq!(samples[0], 12);
            Ok(())
        }));
    }

    #[test]
    fn playback_delivery_preserves_first_byte_timestamp_through_play() {
        let (mut session, stamp) = presented(1, Role::Control, 14);
        let (mut host, mut client) = pair(&mut session, stamp, Direction::Playback, 5);
        let started = Instant::now();
        let received = started + Duration::from_millis(4);
        let record = ok(host.seal(&block(Direction::Playback, 21)));
        assert_eq!(
            ok(client.receive_playback_since(&session, &record, started, received)),
            PlaybackReceipt::Queued
        );

        let mut delivered = None;
        ok(client.play_with_started(
            &session,
            started + Duration::from_millis(30),
            |samples, at| {
                delivered = Some((samples[0], at));
                Ok(())
            },
        ));
        assert_eq!(delivered, Some((21, started)));

        // An expired arrival still consumes its sequence without queueing.
        let expired = ok(host.seal(&block(Direction::Playback, 22)));
        assert_eq!(
            ok(client.receive_playback_since(
                &session,
                &expired,
                started,
                started + PLAYBACK_EXPIRY
            )),
            PlaybackReceipt::Expired
        );
        assert_eq!(
            client.play_with_started(&session, started + PLAYBACK_EXPIRY, |_, _| panic!(
                "expired block must not deliver"
            ),),
            Err(Error::Unavailable)
        );
        let next = ok(host.seal(&block(Direction::Playback, 23)));
        assert_eq!(
            ok(client.receive_playback_since(
                &session,
                &next,
                started + PLAYBACK_EXPIRY,
                started + PLAYBACK_EXPIRY
            )),
            PlaybackReceipt::Queued
        );
        ok(
            client.play_with_started(&session, started + PLAYBACK_EXPIRY, |samples, _| {
                assert_eq!(samples[0], 23);
                Ok(())
            }),
        );
    }

    #[test]
    fn playback_and_microphone_round_trip_independently() {
        let (mut session, stamp) = presented(1, Role::Control, 4);
        let (mut host_pb, mut pb) = pair(&mut session, stamp, Direction::Playback, 1);
        let (mut host_mic, mut mic) = pair(&mut session, stamp, Direction::Microphone, 2);

        let now = Instant::now();
        let pb_samples = samples(Direction::Playback, 123);
        let pb_record = ok(host_pb.seal(&ok(Block::new(Direction::Playback, &pb_samples))));
        ok(pb.receive_playback(&session, &pb_record, now));

        let mut delivered = Vec::new();
        ok(pb.play(&session, now, |pcm| {
            delivered.extend_from_slice(pcm);
            Ok(())
        }));
        assert_eq!(delivered, pb_samples);

        let mic_samples = samples(Direction::Microphone, -456);
        let mic_record =
            ok(mic.microphone(&session, || Block::new(Direction::Microphone, &mic_samples)));
        let opened = ok(host_mic.open(&mic_record));
        assert!(opened.direction() == Direction::Microphone);
        assert_eq!(opened.samples(), mic_samples.as_slice());

        // Stopping playback invalidates playback without disturbing microphone.
        stop(&mut session, Direction::Playback);
        assert!(matches!(
            pb.play(&session, now, |_| panic!("must not deliver")),
            Err(Error::Stale)
        ));
        let mic_record2 = ok(mic.microphone(&session, || Ok(block(Direction::Microphone, 77))));
        let opened2 = ok(host_mic.open(&mic_record2));
        assert_eq!(opened2.samples()[0], 77);
    }

    #[test]
    fn viewer_and_unpresented_owner_cannot_bind_or_receive_samples() {
        let (mut unpresented, ustamp) = attached(1, Role::Control, 4);
        assert!(matches!(
            Pending::new(&mut unpresented, ustamp, Direction::Playback),
            Err(Error::Stale)
        ));
        assert!(matches!(
            Pending::new(&mut unpresented, ustamp, Direction::Microphone),
            Err(Error::Stale)
        ));

        let (mut viewer, vstamp) = presented(1, Role::Viewer, 4);
        assert!(matches!(
            Pending::new(&mut viewer, vstamp, Direction::Playback),
            Err(Error::Denied)
        ));
        assert!(matches!(
            Pending::new(&mut viewer, vstamp, Direction::Microphone),
            Err(Error::Denied)
        ));

        // Even an active owner's audio handle never delivers raw samples or captures for a viewer.
        let (mut owner, ostamp) = presented(1, Role::Control, 4);
        let (mut host_pb, mut pb) = pair(&mut owner, ostamp, Direction::Playback, 3);
        let (_, mut mic) = pair(&mut owner, ostamp, Direction::Microphone, 4);
        let now = Instant::now();
        let rec = ok(host_pb.seal(&block(Direction::Playback, 99)));
        ok(pb.receive_playback(&owner, &rec, now));

        assert!(matches!(
            pb.receive_playback(&viewer, &rec, now),
            Err(Error::Stale)
        ));
        assert!(matches!(
            pb.play(&viewer, now, |_| panic!(
                "viewer must never receive raw samples"
            )),
            Err(Error::Stale)
        ));
        assert!(matches!(
            mic.microphone(&viewer, || panic!("viewer must never capture")),
            Err(Error::Stale)
        ));

        // The real owner's live handle still works after rejecting a foreign session.
        let mut played = false;
        ok(pb.play(&owner, now, |pcm| {
            assert_eq!(pcm[0], 99);
            played = true;
            Ok(())
        }));
        assert!(played);
    }

    #[test]
    fn rebind_local_session_scope_and_invitation_mismatches_are_enforced() {
        let (mut first, stamp_a) = presented(2, Role::Control, 7);
        let (mut second, stamp_b) = presented(2, Role::Control, 7);
        assert_eq!(stamp_a, stamp_b);

        // Pending bound to `first` cannot be accepted under `second` even with identical stamp.
        let p_first = ok(Pending::new(&mut first, stamp_a, Direction::Playback));
        let _p_second = ok(Pending::new(&mut second, stamp_b, Direction::Playback));
        let mut secret = [5u8; 32];
        let (_, invite) = ok(Channel::pair(
            &mut secret,
            [5u8; 16],
            OWNER,
            stamp_a.generation,
            p_first.request(),
        ));
        assert!(matches!(
            p_first.accept(&second, OWNER, invite),
            Err(Error::Stale)
        ));

        // Invitation attachment, generation, challenge, and direction must match.
        for bad_case in 0..4 {
            let p = ok(Pending::new(&mut first, stamp_a, Direction::Playback));
            let mut req = p.request();
            let mut attachment = OWNER;
            let mut generation = stamp_a.generation;
            match bad_case {
                0 => attachment = "other-attachment",
                1 => generation = stamp_a.generation + 1,
                2 => {
                    req.challenge[0] ^= 1;
                    if req.challenge == [0u8; 16] {
                        req.challenge[1] = 1;
                    }
                }
                _ => req.direction = Direction::Microphone,
            }
            let mut secret = [6 + bad_case; 32];
            let (_, invite) = ok(Channel::pair(
                &mut secret,
                [6 + bad_case; 16],
                attachment,
                generation,
                req,
            ));
            assert!(p.accept(&first, OWNER, invite).is_err());
        }

        // Rebinding the same direction with the exact same stamp invalidates prior Pending and Audio.
        let (mut host_pb, mut old_pb) = pair(&mut first, stamp_a, Direction::Playback, 11);
        let now = Instant::now();
        let rec = ok(host_pb.seal(&block(Direction::Playback, 15)));
        ok(old_pb.receive_playback(&first, &rec, now));

        let stale_pending = ok(Pending::new(&mut first, stamp_a, Direction::Playback));
        assert!(matches!(
            old_pb.play(&first, now, |_| panic!("rebound playback must not deliver")),
            Err(Error::Stale)
        ));
        assert!(old_pb.queued() == 0);

        let fresh_pending = ok(Pending::new(&mut first, stamp_a, Direction::Playback));
        let mut s1 = [12u8; 32];
        let (_, stale_invite) = ok(Channel::pair(
            &mut s1,
            [12u8; 16],
            OWNER,
            stamp_a.generation,
            stale_pending.request(),
        ));
        assert!(matches!(
            stale_pending.accept(&first, OWNER, stale_invite),
            Err(Error::Stale)
        ));

        let mut s2 = [13u8; 32];
        let (_, fresh_invite) = ok(Channel::pair(
            &mut s2,
            [13u8; 16],
            OWNER,
            stamp_a.generation,
            fresh_pending.request(),
        ));
        let _fresh_audio = ok(fresh_pending.accept(&first, OWNER, fresh_invite));
    }

    #[test]
    fn cross_direction_and_wrong_block_direction_are_refused() {
        let (mut session, stamp) = presented(3, Role::Control, 8);
        let (mut host_pb, mut pb) = pair(&mut session, stamp, Direction::Playback, 21);
        let (_, mut mic) = pair(&mut session, stamp, Direction::Microphone, 22);
        let now = Instant::now();
        let pb_rec = ok(host_pb.seal(&block(Direction::Playback, 42)));

        assert!(matches!(
            pb.microphone(&session, || panic!("playback handle must not capture")),
            Err(Error::Denied)
        ));
        assert!(matches!(
            mic.receive_playback(&session, &pb_rec, now),
            Err(Error::Denied)
        ));
        assert!(matches!(
            mic.play(&session, now, |_| panic!("mic handle must not play")),
            Err(Error::Denied)
        ));
        assert!(matches!(
            mic.microphone(&session, || Ok(block(Direction::Playback, 1))),
            Err(Error::Invalid)
        ));
    }

    #[test]
    fn bounded_playback_queue_expiry_and_time_regression() {
        let (mut session, stamp) = presented(4, Role::Control, 9);
        let (mut host_pb, mut pb) = pair(&mut session, stamp, Direction::Playback, 31);
        let base = Instant::now();
        let t0 = base + Duration::from_millis(20);

        // Empty queue reports Unavailable without calling deliver.
        assert!(matches!(
            pb.play(&session, t0, |_| panic!("empty queue must not deliver")),
            Err(Error::Unavailable)
        ));

        // Time regression is rejected on both receive_playback and play.
        let r1 = ok(host_pb.seal(&block(Direction::Playback, 10)));
        assert!(matches!(
            pb.receive_playback(&session, &r1, base),
            Err(Error::Stale)
        ));
        ok(pb.receive_playback(&session, &r1, t0));
        assert!(matches!(
            pb.play(&session, base, |_| panic!(
                "regressed time must not deliver"
            )),
            Err(Error::Stale)
        ));

        // Replay and tampered records are rejected without enqueueing.
        assert!(pb.receive_playback(&session, &r1, t0).is_err());
        let r2 = ok(host_pb.seal(&block(Direction::Playback, 20)));
        let mut tampered = r2.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x55;
        assert!(pb.receive_playback(&session, &tampered, t0).is_err());
        assert_eq!(pb.queued(), 1);

        // Live before expiry (49ms).
        let t_live = t0 + Duration::from_millis(49);
        let mut got = 0;
        ok(pb.play(&session, t_live, |pcm| {
            got = pcm[0];
            Ok(())
        }));
        assert_eq!(got, 10);

        // Expired at PLAYBACK_EXPIRY (50ms): returns Stale, then Unavailable.
        ok(pb.receive_playback(&session, &r2, t_live));
        let t_expired = t_live + PLAYBACK_EXPIRY;
        assert!(matches!(
            pb.play(&session, t_expired, |_| panic!(
                "expired block must not deliver"
            )),
            Err(Error::Stale)
        ));
        assert!(matches!(
            pb.play(&session, t_expired, |_| panic!("empty after expiry")),
            Err(Error::Unavailable)
        ));

        // Mixed expired and fresh blocks discard expired and deliver fresh.
        let t_a = t_expired + Duration::from_millis(10);
        let t_b = t_a + Duration::from_millis(30);
        let ra = ok(host_pb.seal(&block(Direction::Playback, 30)));
        let rb = ok(host_pb.seal(&block(Direction::Playback, 31)));
        ok(pb.receive_playback(&session, &ra, t_a));
        ok(pb.receive_playback(&session, &rb, t_b));
        let mut fresh_marker = 0;
        ok(pb.play(&session, t_a + Duration::from_millis(55), |pcm| {
            fresh_marker = pcm[0];
            Ok(())
        }));
        assert_eq!(fresh_marker, 31);

        // Queue stays bounded at MAX_PLAYBACK_BLOCKS, dropping oldest on overflow.
        let t_burst = t_a + Duration::from_millis(60);
        let total = MAX_PLAYBACK_BLOCKS + 3;
        for idx in 1..=total {
            let rec = ok(host_pb.seal(&block(Direction::Playback, idx as i16)));
            ok(pb.receive_playback(&session, &rec, t_burst));
            assert!(pb.queued() <= MAX_PLAYBACK_BLOCKS);
        }
        assert_eq!(pb.queued(), MAX_PLAYBACK_BLOCKS);
        let mut drained = Vec::new();
        for _ in 0..MAX_PLAYBACK_BLOCKS {
            ok(pb.play(&session, t_burst, |pcm| {
                drained.push(pcm[0]);
                Ok(())
            }));
        }
        let expected: Vec<i16> = ((total - MAX_PLAYBACK_BLOCKS + 1)..=total)
            .map(|n| n as i16)
            .collect();
        assert_eq!(drained, expected);
        assert!(matches!(
            pb.play(&session, t_burst, |_| panic!("drained")),
            Err(Error::Unavailable)
        ));
    }

    #[test]
    fn loss_handoff_disconnect_new_revision_and_close_clear_queue() {
        for case in 0..6 {
            let (mut session, stamp) = presented(5, Role::Control, 15);
            let (mut host_pb, mut pb) = pair(&mut session, stamp, Direction::Playback, 40 + case);
            let (_, mut mic) = pair(&mut session, stamp, Direction::Microphone, 50 + case);
            let now = Instant::now();
            let rec = ok(host_pb.seal(&block(Direction::Playback, 88)));
            ok(pb.receive_playback(&session, &rec, now));
            assert_eq!(pb.queued(), 1);

            match case {
                0 => {
                    session.lose(LossReason::IsolationLost);
                }
                1 => {
                    session.handoff(15, stamp.selection_revision).unwrap();
                }
                2 => {
                    session.disconnect();
                }
                3 => {
                    session.connection_lost();
                }
                4 => {
                    session
                        .begin_attach(Scope {
                            presentation: PresentationId::new(5),
                            role: Role::Control,
                        })
                        .unwrap();
                }
                _ => {
                    pb.close();
                    mic.close();
                }
            }

            // The idle adapter has had no opportunity to poll since loss.
            assert!(pb.stream.upgrade().is_none());
            assert!(mic.stream.upgrade().is_none());
            assert!(matches!(
                pb.play(&session, now, |_| panic!("cleared on loss")),
                Err(Error::Stale)
            ));
            assert!(pb.queued() == 0);
            assert!(pb.stream.upgrade().is_none());
            assert!(matches!(
                mic.microphone(&session, || panic!("mic cleared on loss")),
                Err(Error::Stale)
            ));
            assert!(mic.stream.upgrade().is_none());
        }
    }

    fn window_pair(
        controller: &mut WindowController,
        stamp: FrameStamp,
        direction: Direction,
        seed: u8,
    ) -> (Channel, Audio) {
        let pending = ok(Pending::for_windows(controller, stamp, direction));
        let mut secret = [seed; 32];
        let (host, invite) = ok(Channel::pair(
            &mut secret,
            [seed; 16],
            OWNER,
            stamp.generation,
            pending.request(),
        ));
        let client = ok(pending.accept(controller.session(), OWNER, invite));
        (host, client)
    }

    #[test]
    fn retire_cleans_up_current_channel_without_disturbing_other_consents() {
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        show_window(&mut controller, stamp, 1, 1);
        let (mut host_pb, mut pb) = window_pair(&mut controller, stamp, Direction::Playback, 61);
        let (mut host_mic, mut mic) =
            window_pair(&mut controller, stamp, Direction::Microphone, 62);
        let clipboard = controller.begin_clipboard(stamp).unwrap();
        let (file, _file_obj) = controller.session().begin_file(stamp, 1u8).unwrap();

        let now = Instant::now();
        let rec = ok(host_pb.seal(&block(Direction::Playback, 33)));
        ok(pb.receive_playback(controller.session(), &rec, now));
        assert_eq!(pb.queued(), 1);
        let pb_slot = pb.stream.upgrade().unwrap();
        assert!(pb.current(&controller));
        assert!(mic.current(&controller));

        pb.retire(&mut controller);
        assert!(pb_slot.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&pb_slot), 1);

        // Other direction, clipboard, files, and presentation stay live.
        assert!(mic.current(&controller));
        let mic_rec = ok(mic.microphone(controller.session(), || {
            Ok(block(Direction::Microphone, 44))
        }));
        assert_eq!(ok(host_mic.open(&mic_rec)).samples()[0], 44);
        assert!(clipboard.check(controller.session()).is_ok());
        assert!(file.check(controller.session()).is_ok());
        assert_eq!(controller.session().presented_frame(), Some(stamp));

        // Closing locally makes current() false, and retiring still clears its own consent.
        let mic_slot = mic.stream.upgrade().unwrap();
        mic.close();
        assert!(!mic.current(&controller));
        mic.retire(&mut controller);
        assert!(mic_slot.lock().unwrap().is_none());
        assert_eq!(Arc::strong_count(&mic_slot), 1);
    }

    #[test]
    fn retire_preserves_replacement_and_other_controller_and_pending_tracks_consent() {
        let (mut controller, stamp) = attached_windows(8, Role::Control, 12);
        show_window(&mut controller, stamp, 1, 1);
        let (mut other, other_stamp) = attached_windows(8, Role::Control, 12);
        show_window(&mut other, other_stamp, 1, 1);
        assert_eq!(stamp, other_stamp);

        // Retiring a superseded handle drops nothing on the replacement consent.
        let (_, old_pb) = window_pair(&mut controller, stamp, Direction::Playback, 71);
        let (mut host_new, mut new_pb) =
            window_pair(&mut controller, stamp, Direction::Playback, 72);
        assert!(!old_pb.current(&controller));
        assert!(new_pb.current(&controller));
        old_pb.retire(&mut controller);
        assert!(new_pb.current(&controller));

        // Retiring a foreign handle closes its own resources without disturbing `controller`.
        let (mut host_other, mut other_pb) =
            window_pair(&mut other, other_stamp, Direction::Playback, 73);
        let now = Instant::now();
        let other_rec = ok(host_other.seal(&block(Direction::Playback, 19)));
        ok(other_pb.receive_playback(other.session(), &other_rec, now));
        let other_slot = other_pb.stream.upgrade().unwrap();
        assert!(!other_pb.current(&controller));
        other_pb.retire(&mut controller);
        assert!(other_slot.lock().unwrap().is_none());
        assert!(new_pb.current(&controller));

        let live_rec = ok(host_new.seal(&block(Direction::Playback, 55)));
        ok(new_pb.receive_playback(controller.session(), &live_rec, now));
        let mut got = 0;
        ok(new_pb.play(controller.session(), now, |pcm| {
            got = pcm[0];
            Ok(())
        }));
        assert_eq!(got, 55);

        // Pending preconditions backing `Negotiation::current` stay local and direction-scoped.
        let pending = ok(Pending::for_windows(
            &mut other,
            other_stamp,
            Direction::Microphone,
        ));
        assert!(pending.current(&other));
        assert!(!pending.current(&controller));
        other.stop_audio(AudioDirection::Playback);
        assert!(pending.current(&other));
        let replacement = ok(Pending::for_windows(
            &mut other,
            other_stamp,
            Direction::Microphone,
        ));
        assert!(!pending.current(&other));
        assert!(replacement.current(&other));
        other.stop_video();
        assert!(!replacement.current(&other));
    }
}
