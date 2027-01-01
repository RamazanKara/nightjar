//! Private Work video for authenticated application windows. Receiving a
//! complete frame never grants input. Only the renderer can confirm that a
//! frame for this exact subscription and window reached the display.

use crate::video::{Frame, FrameType, VideoConfig, VideoEvent, VideoReceiver, VideoSignal};
use crate::work_consent::challenge;
use nightjar_policy::workstation::{
    FrameStamp, Role, catalog,
    panel::Scene,
    windows::{
        Incarnation, Rect, ReleaseReport, Surface, SurfaceFrame, SurfaceKey, SurfaceKind,
        SurfaceSnapshot, VideoBinding, VideoReservation, WindowController, WindowId,
    },
};
use rubylight_native_api::workspace::{Application, Topology};
use rubylight_wire::work_video::{END_LEN, PACKET_SIZE, Stream, is_end_of_track};
pub use rubylight_wire::work_video::{Error, Invitation, Request, Track, end_of_track};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

mod front;
pub use front::Front;

/// Shortest and longest wait between two requests for a new keyframe or layout.
const KEYFRAME_REQUEST_MIN: Duration = Duration::from_secs(1);
const KEYFRAME_REQUEST_MAX: Duration = Duration::from_secs(30);
/// A window that the host stops again within this time after it came back keeps failing.
const WINDOW_KEEPS_FAILING: Duration = Duration::from_secs(120);
/// After this long without a stopped window none of them keeps failing any more.
const WINDOWS_GO_ON: Duration = Duration::from_secs(10);
/// A program often closes its splash window a moment before its main window opens.
const LAST_WINDOW_SETTLE: Duration = Duration::from_millis(250);
/// How often to ask for a window while none is open.
const NO_WINDOW_RETRY: Duration = Duration::from_secs(1);

/// How long to wait after a keyframe request sent `now`, or `None` while the last one
/// still has to wait. A request briefly releases input in every window, so a window that
/// fails again right after its fresh keyframe is asked for less and less often.
fn next_keyframe_wait(last: Option<(Instant, Duration)>, now: Instant) -> Option<Duration> {
    let Some((at, wait)) = last else {
        return Some(KEYFRAME_REQUEST_MIN);
    };
    let elapsed = now.saturating_duration_since(at);
    if elapsed < wait {
        None
    } else if elapsed < wait * 4 {
        Some((wait * 2).min(KEYFRAME_REQUEST_MAX))
    } else {
        Some(KEYFRAME_REQUEST_MIN)
    }
}

/// Follows the windows that the host stopped and says when to ask for a new layout. Work
/// goes on without any window, and the next one that opens shows by itself.
#[derive(Default)]
pub struct LayoutRenewal {
    /// Windows of the current layout that the host stopped.
    ended: BTreeSet<SurfaceKey>,
    last_end: Option<WindowEnd>,
    /// The only window stopped again. Whether it was closed shows with the next layout.
    maybe_failing: bool,
    /// Time of the last request and the wait after it.
    asked: Option<(Instant, Duration)>,
    not_before: Option<Instant>,
    no_window: bool,
}

/// When the host last stopped a window.
struct WindowEnd {
    at: Instant,
    /// How many windows the layout had.
    windows: usize,
    reported: bool,
}

impl LayoutRenewal {
    /// Note that the host stopped a window of the current layout. A closed window is gone
    /// from the next one, and any other comes back. True if one came back and stopped again
    /// and the player hasn't heard of it yet.
    #[must_use]
    pub fn window_ended(
        &mut self,
        window: SurfaceKey,
        controller: &WindowController,
        now: Instant,
    ) -> bool {
        let another_ended = !self.ended.is_empty();
        self.ended.insert(window);
        let none_left = self.none_left(controller);
        if none_left {
            self.not_before = Some(now + LAST_WINDOW_SETTLE);
        }
        if another_ended {
            return false;
        }
        let windows = controller
            .snapshot()
            .map_or(0, |layout| layout.surfaces.len());
        let failing = self.last_end.as_ref().filter(|last| {
            last.windows == windows && now.saturating_duration_since(last.at) < WINDOW_KEEPS_FAILING
        });
        let tell = failing.is_some_and(|last| !last.reported);
        self.last_end = Some(WindowEnd {
            at: now,
            windows,
            reported: failing.is_some(),
        });
        self.maybe_failing = tell && none_left;
        tell && !none_left
    }

    /// The host sent a new layout. True if the player has to hear that its only window
    /// keeps failing.
    #[must_use]
    pub fn accepted(&mut self, controller: &WindowController, now: Instant) -> bool {
        let windows = controller
            .snapshot()
            .map_or(0, |layout| layout.surfaces.len());
        let last_end = self.last_end.take_if(|last| last.windows != windows);
        if last_end.is_some() {
            // One came or went, as with a dialog. Nothing fails, so the next one is asked for
            // at once. Only this once: pictures that get lost later aren't about the dialog.
            self.asked = None;
        }
        if !self.ended.is_empty()
            && let Some(back) = &mut self.last_end
        {
            // It may have been gone for longer than it takes to call it well again.
            back.at = now;
        }
        self.ended.clear();
        self.not_before = None;
        self.no_window = false;
        std::mem::take(&mut self.maybe_failing)
    }

    /// Whether no window keeps failing, so that a message about one is out of date.
    pub fn windows_go_on(&self, now: Instant) -> bool {
        self.ended.is_empty()
            && self
                .last_end
                .as_ref()
                .is_none_or(|last| now.saturating_duration_since(last.at) >= WINDOWS_GO_ON)
    }

    /// The host refused a layout. True if no window is left, so Work waits for one.
    pub fn refused(&mut self, controller: &WindowController, now: Instant) -> bool {
        self.no_window = self.none_left(controller);
        if self.no_window {
            self.not_before = Some(now + NO_WINDOW_RETRY);
            // It was closed, so the next one is another window.
            self.last_end = None;
            self.maybe_failing = false;
        }
        self.no_window
    }

    /// Whether the host has no window to show.
    pub fn no_window(&self) -> bool {
        self.no_window
    }

    /// Whether to ask for a layout or keyframe now. True counts as a request.
    pub fn ask(&mut self, now: Instant) -> bool {
        if self.not_before.is_some_and(|at| now < at) {
            return false;
        }
        if self.no_window {
            self.not_before = Some(now + NO_WINDOW_RETRY);
            return true;
        }
        let Some(wait) = next_keyframe_wait(self.asked, now) else {
            return false;
        };
        self.asked = Some((now, wait));
        true
    }

    /// Whether no window of the current layout goes on.
    pub fn none_left(&self, controller: &WindowController) -> bool {
        controller.snapshot().is_none_or(|layout| {
            layout
                .surfaces
                .iter()
                .all(|surface| self.ended.contains(&surface.key))
        })
    }
}

pub struct Pending {
    request: Request,
    reservation: VideoReservation,
    window_end: bool,
}

impl Pending {
    pub fn new(
        controller: &mut WindowController,
        stamp: FrameStamp,
        revision: u64,
    ) -> Result<Self, Error> {
        let challenge = challenge().ok_or(Error::Unavailable)?;
        let request = Request {
            challenge,
            selection: stamp.selection_revision,
            presentation: stamp.presentation.raw(),
            revision,
            viewer: controller.session().scope().ok_or(Error::Stale)?.role == Role::Viewer,
        };
        request.validate()?;
        let reservation = controller
            .reserve_video(stamp, revision)
            .map_err(|_| Error::Stale)?;
        Ok(Self {
            request,
            reservation,
            window_end: false,
        })
    }

    /// Ask the host to say when it stops a window. `supported` is its `window_end`
    /// capability: an older host refuses a request that asks.
    #[must_use]
    pub fn with_window_end(mut self, supported: bool) -> Self {
        self.window_end = supported;
        self
    }

    pub fn request(&self) -> Request {
        self.request
    }

    fn check_tls(
        &self,
        controller: &WindowController,
        tls: &rubylight_wire::work_bind::Client,
        workspace: bool,
    ) -> Result<(), Error> {
        let stamp = self.reservation.stamp();
        if stamp.generation != tls.generation() {
            return Err(Error::Stale);
        }
        if workspace {
            if self.request.viewer
                || !controller
                    .session()
                    .scope()
                    .is_some_and(|scope| scope.owns_input())
            {
                return Err(Error::Denied);
            }
            controller
                .session()
                .check_workspace_attachment(stamp, tls.attachment())
                .map_err(|_| Error::Denied)?;
        }
        self.reservation
            .check(controller)
            .map_err(|_| Error::Stale)?;
        controller
            .session()
            .pin_video_transport(stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .map_err(|_| Error::Stale)?;
        Ok(())
    }

    /// Bind a pending local video reservation to the exact authenticated Work
    /// generation and produce the request bytes for the caller to send over
    /// TLS. Workspace requests are controller-only and require the current
    /// catalog attachment.
    pub fn negotiate(
        self,
        controller: &WindowController,
        tls: &mut rubylight_wire::work_bind::Client,
        workspace: bool,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        self.check_tls(controller, tls, workspace)?;
        let (wire, bytes) = tls.begin(rubylight_wire::work_bind::Request::Video {
            request: self.request,
            workspace,
            window_end: self.window_end,
        })?;
        Ok((
            Negotiation {
                pending: self,
                wire,
                workspace,
            },
            bytes,
        ))
    }

    pub fn accept(
        self,
        controller: &mut WindowController,
        attachment: &str,
        invite: Invitation,
    ) -> Result<(Video, ReleaseReport), Error> {
        let stamp = self.reservation.stamp();
        let streams = invite.accept(attachment, stamp.generation, self.request)?;
        self.install(
            controller,
            None,
            streams.into_iter().map(|stream| (stream, None)),
        )
    }

    /// Only the current paired workspace controller can accept saved
    /// application identities. Never infer them from window IDs or order.
    pub fn accept_workspace(
        self,
        controller: &mut WindowController,
        attachment: &str,
        invite: Invitation,
    ) -> Result<(Video, ReleaseReport), Error> {
        let stamp = self.reservation.stamp();
        controller
            .session()
            .check_workspace_attachment(stamp, attachment)
            .map_err(|_| Error::Denied)?;
        let (streams, topology) =
            invite.accept_with_topology(attachment, stamp.generation, self.request)?;
        self.install(
            controller,
            Some(topology),
            streams.into_iter().map(|(stream, app)| {
                (
                    stream,
                    Some(Application {
                        id: app.id,
                        reopen: app.reopen,
                    }),
                )
            }),
        )
    }

    fn install(
        self,
        controller: &mut WindowController,
        topology: Option<Topology>,
        streams: impl ExactSizeIterator<Item = (Stream, Option<Application>)>,
    ) -> Result<(Video, ReleaseReport), Error> {
        let stamp = self.reservation.stamp();
        let mut slots = BTreeMap::new();
        let mut surfaces = Vec::with_capacity(streams.len());
        for (Stream { track, key }, application) in streams {
            if let Some(displays) = &topology {
                displays
                    .placement_display(track.x, track.y, track.width, track.height, track.scale_pct)
                    .ok_or(Error::Invalid)?;
            }
            let surface = SurfaceKey::new(
                WindowId::new(track.window),
                Incarnation::new(track.incarnation),
            );
            let end = end_of_track(&key, &track);
            // Work window tracks use Moonlight video packets. Keep the same receiver and
            // 7.1.431 framing here until Work has a separate media format.
            let mut receiver = VideoReceiver::new(VideoConfig {
                format: track.format,
                packet_size: PACKET_SIZE,
                app_version: [7, 1, 431, -1],
                rfi: false,
                pyrowave_records: false,
                colorspace: track.colorspace,
                encryption_key: Some(*key),
                early_chunks: false,
                capture_timing: false,
            });
            receiver.set_hdr_active(track.hdr);
            slots.insert(
                surface,
                Slot {
                    track,
                    application,
                    receiver,
                    end,
                    pending: None,
                    last: None,
                    in_flight: None,
                },
            );
            surfaces.push(Surface {
                key: surface,
                kind: SurfaceKind::Application,
                parent: None,
                modal: false,
                bounds: Rect {
                    x: track.x,
                    y: track.y,
                    width: track.width,
                    height: track.height,
                },
                scale_pct: track.scale_pct,
            });
        }
        // Keep a still-present focused surface, and only default to the
        // single track when there is no ambiguity. With several tracks the
        // platform's real focus gesture selects one instead of guessing the
        // first window in host order.
        let focused = controller
            .focused()
            .filter(|key| surfaces.iter().any(|s| s.key == *key))
            .or_else(|| (surfaces.len() == 1).then(|| surfaces[0].key));
        let snapshot = SurfaceSnapshot {
            stamp,
            revision: self.request.revision,
            focused,
            surfaces,
        };
        let (binding, slots, release) = self
            .reservation
            .install(
                controller,
                snapshot,
                Slots {
                    data: Mutex::new(slots),
                    topology,
                },
            )
            .map_err(|_| Error::Stale)?;
        Ok((
            Video {
                binding,
                slots,
                events: Vec::new(),
            },
            release,
        ))
    }
}

/// One outstanding TLS video negotiation retaining the local reservation and
/// the authenticated wire request until the matching reply is consumed.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
    workspace: bool,
}

impl Negotiation {
    /// Recheck generation, workspace authorization, the exact current
    /// reservation, and transport ownership before consuming the matching TLS
    /// reply and installing the authenticated video subscription.
    ///
    /// Only the PC's own refusal is [`Error::Denied`]. Any other error is an answer that can't be
    /// used here, although the PC may have said yes.
    pub fn accept(
        self,
        controller: &mut WindowController,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<(Video, ReleaseReport), Error> {
        self.pending
            .check_tls(controller, tls, self.workspace)
            .map_err(not_the_pcs)?;
        let Self {
            pending,
            wire,
            workspace,
        } = self;
        let invitation = tls.finish(wire, response)?;
        let rubylight_wire::work_bind::Invitation::Video(invite) = invitation else {
            return Err(Error::Invalid);
        };
        if workspace {
            pending.accept_workspace(controller, tls.attachment(), invite)
        } else {
            pending.accept(controller, tls.attachment(), invite)
        }
        .map_err(not_the_pcs)
    }
}

/// What this side's own checks deny belongs to an attachment that is no longer current.
fn not_the_pcs(error: Error) -> Error {
    if error == Error::Denied {
        Error::Stale
    } else {
        error
    }
}

struct Slot {
    track: Track,
    application: Option<Application>,
    receiver: VideoReceiver,
    // What the host sends when it stops this window.
    end: [u8; END_LEN],
    // At most one decode submission per surface. Tickets held by an old
    // renderer never keep the payload or the decryptor alive.
    pending: Option<Frame>,
    last: Option<u32>,
    in_flight: Option<u32>,
}
// Topology and application identities expire with their decryptors.
struct Slots {
    data: Mutex<BTreeMap<SurfaceKey, Slot>>,
    topology: Option<Topology>,
}

pub struct Video {
    binding: VideoBinding,
    slots: Weak<Slots>,
    events: Vec<VideoEvent>,
}

pub struct Picture {
    slots: Weak<Slots>,
    frame: SurfaceFrame,
}

impl Picture {
    pub fn surface(&self) -> SurfaceKey {
        self.frame.surface
    }
    pub fn revision(&self) -> u64 {
        self.frame.revision
    }
}

#[derive(Default)]
pub struct Received {
    pub picture: Option<Picture>,
    pub request_keyframe: bool,
    /// The host has stopped this window. Only a new subscription can bring it back.
    pub ended: bool,
}

impl Video {
    /// Build a placement snapshot only after every approved application
    /// reached the renderer. The slot table is retired with the video lease.
    pub fn workspace_scene(
        &self,
        controller: &WindowController,
    ) -> Result<(u64, Scene), catalog::Error> {
        let stamp = self
            .binding
            .check(controller)
            .map_err(|_| catalog::Error::Stale)?;
        controller.session().check_workspace_scope(stamp)?;
        let revision = self.binding.revision();
        let resources = self.slots.upgrade().ok_or(catalog::Error::Stale)?;
        let displays = resources
            .topology
            .as_ref()
            .ok_or(catalog::Error::Unavailable)?
            .displays();
        let slots = resources
            .data
            .lock()
            .map_err(|_| catalog::Error::Unavailable)?;
        let mut applications = Vec::with_capacity(slots.len());
        for (&key, slot) in slots.iter() {
            let app = slot.application.ok_or(catalog::Error::Unavailable)?;
            slot.last.ok_or(catalog::Error::Stale)?;
            applications.push((key, app));
        }
        let scene = controller.workspace_scene(stamp, revision, displays, &applications)?;
        Ok((revision, scene))
    }

    /// Returns `(track_count, any_unpresented)` for the live video slot table so callers can
    /// skip rebuilding `workspace_scene` once every track has presented a frame.
    pub fn track_presentation_state(&self) -> Option<(usize, bool)> {
        let resources = self.slots.upgrade()?;
        let slots = resources.data.lock().ok()?;
        let any_unpresented = slots.values().any(|slot| slot.last.is_none());
        Some((slots.len(), any_unpresented))
    }

    /// A routing hint selects exactly one decryptor. Never try another key
    /// after a failure or deliver data based on the clear video header.
    /// Reuses an internal `Vec<VideoEvent>` across calls.
    pub fn receive(
        &mut self,
        controller: &WindowController,
        key: SurfaceKey,
        packet: &[u8],
        now_us: u64,
    ) -> Result<Received, Error> {
        let mut events = std::mem::take(&mut self.events);
        let result = self.receive_into(controller, key, packet, now_us, &mut events);
        events.clear();
        self.events = events;
        result
    }

    /// Like [`Self::receive`], reusing the caller-provided `events` scratch vector.
    pub fn receive_into(
        &mut self,
        controller: &WindowController,
        key: SurfaceKey,
        packet: &[u8],
        now_us: u64,
        events: &mut Vec<VideoEvent>,
    ) -> Result<Received, Error> {
        let stamp = self.binding.check(controller).map_err(|_| Error::Stale)?;
        let resources = self.slots.upgrade().ok_or(Error::Stale)?;
        let mut slots = resources.data.lock().map_err(|_| Error::Unavailable)?;
        let slot = slots.get_mut(&key).ok_or(Error::Stale)?;
        if packet.len() == END_LEN {
            if !is_end_of_track(&slot.end, packet) {
                return Err(Error::Invalid);
            }
            return Ok(Received {
                ended: true,
                ..Received::default()
            });
        }
        if packet.len() < 64 || packet.len() > slot.receiver.max_datagram_size() {
            return Err(Error::Invalid);
        }
        let before = slot.receiver.stats().decrypt_failures;
        events.clear();
        slot.receiver
            .receive_in_batch(packet, now_us, false, events);
        if slot.receiver.stats().decrypt_failures != before {
            events.clear();
            return Err(Error::Invalid);
        }
        let mut received = Received::default();
        for event in events.drain(..) {
            match event {
                VideoEvent::Frame(frame) => {
                    if !(1..=0x7fff_ffff).contains(&frame.number) {
                        return Err(Error::Invalid);
                    }
                    let tag = SurfaceFrame {
                        stamp,
                        snapshot_revision: self.binding.revision(),
                        surface: key,
                        revision: slot.track.base + u64::from(frame.number),
                    };
                    self.binding
                        .check_frame(controller, tag)
                        .map_err(|_| Error::Stale)?;
                    let expected_prev = slot.in_flight.or(slot.last);
                    if frame.frame_type != FrameType::Idr
                        && expected_prev.and_then(|n| n.checked_add(1)) != Some(frame.number)
                    {
                        // This also covers a renderer which skipped an outstanding
                        // submission. Never hand a decoder an orphaned delta.
                        slot.last = None;
                        slot.in_flight = None;
                        slot.pending = None;
                        received.picture = None;
                        received.request_keyframe = true;
                        continue;
                    }
                    slot.pending = Some(frame);
                    received.picture = Some(Picture {
                        slots: self.slots.clone(),
                        frame: tag,
                    });
                }
                VideoEvent::Signal(
                    VideoSignal::RequestIdr | VideoSignal::InvalidateFrames { .. },
                ) => {
                    received.request_keyframe = true;
                }
                _ => {}
            }
        }
        Ok(received)
    }

    /// Validates `picture` and takes its pending encoded [`Frame`] for off-thread decode
    /// without recording a presentation receipt yet. Call [`Self::complete_present`] only
    /// after native presentation succeeds, or [`Self::abort_present`] on failure.
    pub fn begin_present(
        &mut self,
        controller: &WindowController,
        picture: Picture,
        require_idr: bool,
    ) -> Result<(Track, Frame, Picture), Error> {
        if !self.slots.ptr_eq(&picture.slots) {
            return Err(Error::Stale);
        }
        let tag = picture.frame;
        self.binding
            .check_frame(controller, tag)
            .map_err(|_| Error::Stale)?;
        let resources = self.slots.upgrade().ok_or(Error::Stale)?;
        let mut slots = resources.data.lock().map_err(|_| Error::Unavailable)?;
        let slot = slots.get_mut(&tag.surface).ok_or(Error::Stale)?;
        let Some(pending) = slot.pending.as_ref() else {
            return Err(Error::Stale);
        };
        if slot.track.base + u64::from(pending.number) != tag.revision {
            return Err(Error::Stale);
        }
        if require_idr && pending.frame_type != FrameType::Idr {
            return Err(Error::Unavailable);
        }
        let frame = slot.pending.take().ok_or(Error::Stale)?;
        slot.in_flight = Some(frame.number);
        Ok((slot.track, frame, picture))
    }

    /// Records the presentation receipt for a previously taken async decode `picture`
    /// strictly after decoded pixels reached the native window.
    pub fn complete_present(
        &mut self,
        controller: &mut WindowController,
        picture: Picture,
        frame_number: u32,
        frame_type: FrameType,
    ) -> Result<(), Error> {
        if !self.slots.ptr_eq(&picture.slots) {
            return Err(Error::Stale);
        }
        let tag = picture.frame;
        if self.binding.check_frame(controller, tag).is_err()
            || self.binding.present(controller, tag).is_err()
        {
            self.clear_failed_slot(&picture, frame_number);
            return Err(Error::Stale);
        }
        let Some(resources) = self.slots.upgrade() else {
            return Err(Error::Stale);
        };
        let Ok(mut slots) = resources.data.lock() else {
            return Err(Error::Unavailable);
        };
        let Some(slot) = slots.get_mut(&tag.surface) else {
            return Err(Error::Stale);
        };
        slot.last = Some(frame_number);
        if slot.in_flight == Some(frame_number) {
            slot.in_flight = None;
        }
        slot.receiver.frame_decoded(frame_type);
        Ok(())
    }

    fn clear_failed_slot(&self, picture: &Picture, frame_number: u32) {
        let Some(resources) = self.slots.upgrade() else {
            return;
        };
        let Ok(mut slots) = resources.data.lock() else {
            return;
        };
        if let Some(slot) = slots.get_mut(&picture.frame.surface) {
            if slot.in_flight == Some(frame_number) {
                slot.in_flight = None;
            }
            if slot.last.is_none_or(|n| n <= frame_number) {
                slot.last = None;
            }
        }
    }

    /// Clears in-flight/last state after an async decode or presentation failure so the
    /// next non-IDR delta frame is rejected until a fresh IDR arrives.
    pub fn abort_present(&mut self, picture: Picture, frame_number: u32) {
        if !self.slots.ptr_eq(&picture.slots) {
            return;
        }
        self.clear_failed_slot(&picture, frame_number);
    }

    /// The callback decodes and displays this frame on its specified surface.
    /// On failure the caller should request an independent picture. No earlier
    /// ticket can be substituted and no receiver lock is held during rendering.
    pub fn present(
        &mut self,
        controller: &mut WindowController,
        picture: Picture,
        render: impl FnOnce(Track, &Frame) -> bool,
    ) -> Result<(), Error> {
        if !self.slots.ptr_eq(&picture.slots) {
            return Err(Error::Stale);
        }
        let tag = picture.frame;
        self.binding
            .check_frame(controller, tag)
            .map_err(|_| Error::Stale)?;
        let resources = self.slots.upgrade().ok_or(Error::Stale)?;
        let (track, frame) = {
            let mut slots = resources.data.lock().map_err(|_| Error::Unavailable)?;
            let slot = slots.get_mut(&tag.surface).ok_or(Error::Stale)?;
            if !slot
                .pending
                .as_ref()
                .is_some_and(|frame| slot.track.base + u64::from(frame.number) == tag.revision)
            {
                return Err(Error::Stale);
            }
            slot.last = None;
            slot.in_flight = None;
            (slot.track, slot.pending.take().ok_or(Error::Stale)?)
        };
        if !render(track, &frame) {
            return Err(Error::Unavailable);
        }
        self.binding
            .present(controller, tag)
            .map_err(|_| Error::Stale)?;
        let mut slots = resources.data.lock().map_err(|_| Error::Unavailable)?;
        let slot = slots.get_mut(&tag.surface).ok_or(Error::Stale)?;
        slot.last = Some(frame.number);
        slot.receiver.frame_decoded(frame.frame_type);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_consent::fixtures::attached_windows;
    use nightjar_policy::workstation::{
        FrameStamp, Role,
        windows::{Incarnation, WindowId},
    };

    fn track(window: u64) -> Track {
        Track {
            window,
            incarnation: 1,
            base: 1,
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
            scale_pct: 100,
            video_width: 1280,
            video_height: 720,
            format: 0x0100,
            colorspace: 1,
            hdr: false,
            packing: 0,
            full_range: false,
        }
    }

    pub(super) fn accept_tracks(
        controller: &mut WindowController,
        stamp: FrameStamp,
        revision: u64,
        tracks: &[Track],
    ) -> Video {
        accept_streams(controller, stamp, revision, tracks).0
    }

    fn accept_streams(
        controller: &mut WindowController,
        stamp: FrameStamp,
        revision: u64,
        tracks: &[Track],
    ) -> (Video, Vec<Stream>) {
        let pending = Pending::new(controller, stamp, revision).unwrap();
        let request = pending.request();
        let mut secret = [0x5A; 32];
        let (streams, invitation) = rubylight_wire::work_video::Invitation::issue(
            &mut secret,
            [0x33; 16],
            "work_tok",
            stamp.generation,
            request,
            tracks,
        )
        .unwrap();
        let (video, _) = pending.accept(controller, "work_tok", invitation).unwrap();
        (video, streams)
    }

    #[test]
    fn keyframe_requests_slow_down_while_a_window_keeps_failing() {
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let secs = |n| Some(Duration::from_secs(n));
        assert_eq!(next_keyframe_wait(None, start), secs(1));
        let mut last = (start, Duration::from_secs(1));
        let early = last.0 + last.1 - Duration::from_millis(1);
        assert_eq!(next_keyframe_wait(Some(last), early), None);
        for (at, wait) in [(1, 2), (3, 4), (7, 8), (15, 16), (31, 30), (61, 30)] {
            assert_eq!(next_keyframe_wait(Some(last), after(at)), secs(wait));
            last = (after(at), Duration::from_secs(wait));
        }
        // A failure long after the last request starts over.
        assert_eq!(next_keyframe_wait(Some(last), after(61 + 120)), secs(1));
    }

    pub(super) fn shown(window: u64, incarnation: u64) -> SurfaceKey {
        SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation))
    }

    /// The host gives a window new numbers in every layout.
    pub(super) fn track_in(layout: u64, window: u64) -> Track {
        Track {
            incarnation: layout,
            ..track(window)
        }
    }

    #[test]
    fn only_a_window_that_comes_back_and_stops_again_is_reported_and_once() {
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let mut renewal = LayoutRenewal::default();
        let three = [track(10), track(20), track(30)];
        let _first = accept_tracks(&mut controller, stamp, 1, &three);
        assert!(!renewal.window_ended(shown(10, 1), &controller, start));
        assert!(
            !renewal.window_ended(shown(20, 1), &controller, after(1)),
            "the other window of one layout"
        );
        let mut round = |revision, back, at| {
            let two = [track_in(revision, 10), track_in(revision, 20)];
            let _layout = accept_tracks(&mut controller, stamp, revision, &two);
            let failing = renewal.accepted(&controller, after(back));
            assert!(!failing, "another window is open");
            renewal.window_ended(shown(10, revision), &controller, after(at))
        };
        assert!(!round(2, 2, 2), "the closed window is gone");
        assert!(round(3, 3, 3), "this one came back");
        assert!(!round(4, 4, 5), "the player knows");
        assert!(!round(5, 6, 200), "it held for a while");
        assert!(round(6, 201, 201));
    }

    #[test]
    fn the_message_about_a_failing_window_is_out_of_date_once_all_go_on() {
        let start = Instant::now();
        let after = |secs| start + Duration::from_secs(secs);
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let mut renewal = LayoutRenewal::default();
        let two = |layout| [track_in(layout, 10), track_in(layout, 20)];
        let _first = accept_tracks(&mut controller, stamp, 1, &two(1));
        let _ = renewal.window_ended(shown(10, 1), &controller, start);
        assert!(!renewal.windows_go_on(after(60)), "it is still stopped");
        // The waits between two lists grow, so it can be gone for long.
        let _back = accept_tracks(&mut controller, stamp, 2, &two(2));
        assert!(!renewal.accepted(&controller, after(16)));
        assert!(!renewal.windows_go_on(after(16)), "it may stop again");
        assert!(!renewal.windows_go_on(after(25)));
        assert!(renewal.windows_go_on(after(26)));

        // A list in which nothing had stopped says nothing about it.
        let _same = accept_tracks(&mut controller, stamp, 3, &two(3));
        assert!(!renewal.accepted(&controller, after(27)));
        assert!(renewal.windows_go_on(after(27)));

        // It was closed, so nothing fails.
        let _ = renewal.window_ended(shown(10, 3), &controller, after(40));
        let _gone = accept_tracks(&mut controller, stamp, 4, &[track_in(4, 20)]);
        assert!(!renewal.accepted(&controller, after(41)));
        assert!(renewal.windows_go_on(after(41)));
    }

    #[test]
    fn the_only_window_is_reported_when_it_comes_back_and_not_when_it_was_closed() {
        let now = Instant::now();
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let mut renewal = LayoutRenewal::default();
        let _splash = accept_tracks(&mut controller, stamp, 1, &[track_in(1, 10)]);
        assert!(!renewal.window_ended(shown(10, 1), &controller, now));
        let _main = accept_tracks(&mut controller, stamp, 2, &[track_in(2, 10)]);
        assert!(!renewal.accepted(&controller, now));
        assert!(!renewal.window_ended(shown(10, 2), &controller, now));
        // Closed: nothing is said, and the next window starts afresh.
        assert!(renewal.refused(&controller, now));
        let _next = accept_tracks(&mut controller, stamp, 3, &[track_in(3, 10)]);
        assert!(!renewal.accepted(&controller, now));
        assert!(!renewal.window_ended(shown(10, 3), &controller, now));
        // It came back and stopped again.
        let _back = accept_tracks(&mut controller, stamp, 4, &[track_in(4, 10)]);
        assert!(!renewal.accepted(&controller, now));
        assert!(!renewal.window_ended(shown(10, 4), &controller, now));
        let _again = accept_tracks(&mut controller, stamp, 5, &[track_in(5, 10)]);
        assert!(renewal.accepted(&controller, now));
    }

    #[test]
    fn dialogs_in_a_row_are_shown_without_a_growing_wait() {
        let start = Instant::now();
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let mut renewal = LayoutRenewal::default();
        let _main = accept_tracks(&mut controller, stamp, 1, &[track_in(1, 10)]);
        let mut now = start;
        for revision in (2..12).step_by(2) {
            // The dialog stops the picture of its window once.
            assert!(!renewal.window_ended(shown(10, revision - 1), &controller, now));
            now += LAST_WINDOW_SETTLE;
            assert!(renewal.ask(now), "{revision}");
            let both = [track_in(revision, 10), track_in(revision, 20)];
            let _both = accept_tracks(&mut controller, stamp, revision, &both);
            assert!(!renewal.accepted(&controller, now));
            // Two seconds later it is closed.
            now += Duration::from_secs(2);
            assert!(!renewal.window_ended(shown(20, revision), &controller, now));
            assert!(renewal.ask(now), "{revision}");
            let main = [track_in(revision + 1, 10)];
            let _main = accept_tracks(&mut controller, stamp, revision + 1, &main);
            assert!(!renewal.accepted(&controller, now));
        }
    }

    #[test]
    fn pictures_lost_after_a_dialog_are_asked_for_less_and_less_often() {
        let start = Instant::now();
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let mut renewal = LayoutRenewal::default();
        let _main = accept_tracks(&mut controller, stamp, 1, &[track_in(1, 10)]);
        assert!(!renewal.window_ended(shown(10, 1), &controller, start));
        let mut now = start + LAST_WINDOW_SETTLE;
        assert!(renewal.ask(now));
        let mut waits = vec![];
        for revision in 2..6 {
            let both = [track_in(revision, 10), track_in(revision, 20)];
            let _both = accept_tracks(&mut controller, stamp, revision, &both);
            assert!(!renewal.accepted(&controller, now));
            // The network loses the next picture right away.
            let lost = now;
            while !renewal.ask(now) {
                now += Duration::from_millis(100);
            }
            waits.push(now - lost);
        }
        let seconds = |n| Duration::from_secs(n);
        assert_eq!(waits, [seconds(0), seconds(1), seconds(2), seconds(4)]);
    }

    #[test]
    fn work_without_a_window_waits_for_the_next_one() {
        let start = Instant::now();
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let two = [track(10), track(20)];
        let _video = accept_tracks(&mut controller, stamp, 1, &two);
        let mut renewal = LayoutRenewal::default();

        // With another window left, ask at once and then less and less often.
        let _ = renewal.window_ended(shown(10, 1), &controller, start);
        assert!(renewal.ask(start) && !renewal.ask(start));
        assert!(!renewal.refused(&controller, start) && !renewal.no_window());
        assert!(!renewal.ask(start) && renewal.ask(start + KEYFRAME_REQUEST_MIN));

        // The last one gets a moment. Nothing says yet that no window is open.
        let last = start + Duration::from_secs(60);
        let _ = renewal.window_ended(shown(20, 1), &controller, last);
        assert!(!renewal.ask(last) && !renewal.no_window());
        assert!(renewal.ask(last + LAST_WINDOW_SETTLE));

        // Without any window keep asking at a steady pace.
        let mut now = last + LAST_WINDOW_SETTLE;
        for _ in 0..50 {
            assert!(renewal.refused(&controller, now) && renewal.no_window());
            assert!(!renewal.ask(now));
            now += NO_WINDOW_RETRY;
            assert!(renewal.ask(now));
        }
        let _video = accept_tracks(&mut controller, stamp, 2, &[track(30)]);
        assert!(!renewal.accepted(&controller, now) && !renewal.no_window());
        assert!(!renewal.refused(&controller, now), "a window is open");
    }

    #[test]
    fn only_the_host_of_this_subscription_can_end_a_window() {
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let (mut video, streams) =
            accept_streams(&mut controller, stamp, 1, &[track(10), track(20)]);
        let key = |window| SurfaceKey::new(WindowId::new(window), Incarnation::new(1));
        let [first, second] = [0, 1].map(|i| end_of_track(&streams[i].key, &streams[i].track));

        let mut receive = |window, payload: &[u8]| {
            video
                .receive(&controller, key(window), payload, 0)
                .map(|received| (received.ended, received.request_keyframe))
        };
        assert_eq!(receive(10, &second), Err(Error::Invalid));
        assert_eq!(receive(10, &[0; END_LEN]), Err(Error::Invalid));
        assert_eq!(receive(10, &first[1..]), Err(Error::Invalid));
        assert_eq!(receive(10, &first), Ok((true, false)));
        assert_eq!(receive(20, &second), Ok((true, false)));
        assert_eq!(receive(30, &second), Err(Error::Stale));
    }

    #[test]
    fn video_focus_defaults_only_when_unambiguous_for_multi_track_layouts() {
        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let single = [track(10)];
        let _single_video = accept_tracks(&mut controller, stamp, 1, &single);
        let only = SurfaceKey::new(WindowId::new(10), Incarnation::new(1));
        assert_eq!(controller.focused(), Some(only));
        assert_eq!(controller.snapshot().unwrap().focused, Some(only));

        let (mut controller, stamp) = attached_windows(7, Role::Control, 11);
        let tracks = [track(10), track(20)];
        let _multi_video = accept_tracks(&mut controller, stamp, 1, &tracks);
        assert_eq!(
            controller.focused(),
            None,
            "2+ tracks without an explicit focus hint must not guess the first track"
        );
        assert_eq!(controller.snapshot().unwrap().focused, None);
        let second = SurfaceKey::new(WindowId::new(20), Incarnation::new(1));
        controller.focus_surface(second).unwrap();
        assert_eq!(controller.focused(), Some(second));
    }
}
