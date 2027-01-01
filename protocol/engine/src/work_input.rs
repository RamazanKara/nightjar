//! Private Nightjar Work window input adapter over a real [`WindowController`].
//!
//! Input consent is weakly bound per controller to the single focused, presented
//! window and its exact [`FrameStamp`]. Events are consumed in order through
//! [`WindowController::dispatch`], validated before sealing against the latest
//! presented picture revision, and never transmit window actions, unfocused
//! targets, or OS input commands. No network socket, capability, or logging runs
//! here.

use crate::work_consent::{challenge, pin};
use nightjar_policy::workstation::{
    InputId,
    windows::{
        BoundSurface, DispatchError, InputBinding, InputBindingError, PointerAction, QueuedEvent,
        SurfaceKey, WindowController,
    },
};
use rubylight_wire::work_input::Channel;
pub use rubylight_wire::work_input::{
    Error, Event, Invitation, PEN_BUTTON_BARREL, PEN_BUTTON_ERASER, PEN_BUTTON_MASK,
    PEN_BUTTON_TIP, PEN_FLAG_IN_RANGE, PEN_FLAG_INVERTED, PEN_FLAG_MASK, PEN_MAX_PRESSURE,
    PEN_MAX_TILT, Request,
};

/// One stylus/pen sample addressed to the bound focused window surface.
/// Deliberately omits [`std::fmt::Debug`] so coordinates and stylus state never
/// leak into logs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PenSample {
    pub x: u32,
    pub y: u32,
    pub pressure: u16,
    pub tilt_x: i8,
    pub tilt_y: i8,
    pub buttons: u8,
    pub flags: u8,
}

const fn policy_error(error: InputBindingError) -> Error {
    match error {
        InputBindingError::Denied | InputBindingError::WrongFocus => Error::Denied,
        InputBindingError::Stale => Error::Stale,
        InputBindingError::Conflict => Error::Conflict,
    }
}

fn convert_event(queued: QueuedEvent, bound: BoundSurface) -> Result<Event, Error> {
    if queued.surface() != bound.surface {
        return Err(Error::Denied);
    }
    let event = match queued {
        QueuedEvent::Key { code, down, .. } => {
            let code = u16::try_from(code).map_err(|_| Error::Invalid)?;
            Event::Key { code, down }
        }
        QueuedEvent::Pointer { point, action, .. } => {
            let x = u32::try_from(point.physical_x).map_err(|_| Error::Invalid)?;
            let y = u32::try_from(point.physical_y).map_err(|_| Error::Invalid)?;
            if x >= bound.bounds.width || y >= bound.bounds.height {
                return Err(Error::Invalid);
            }
            match action {
                PointerAction::Move => Event::Move { x, y },
                PointerAction::Down(button) => Event::Button {
                    x,
                    y,
                    button,
                    down: true,
                },
                PointerAction::Up(button) => Event::Button {
                    x,
                    y,
                    button,
                    down: false,
                },
            }
        }
        QueuedEvent::Action { .. } => return Err(Error::Denied),
    };
    event.validate()?;
    Ok(event)
}

/// One pending local Work window input consent, consumed even on a refused or
/// mismatched host invitation.
pub struct Pending {
    binding: InputBinding,
    request: Request,
}

impl Pending {
    /// Request a fresh input route for the currently focused, presented window.
    pub fn new(controller: &mut WindowController, surface: SurfaceKey) -> Result<Self, Error> {
        let challenge = challenge().ok_or(Error::Unavailable)?;
        let binding = controller.begin_input(surface).map_err(policy_error)?;
        Ok(Self {
            request: Request {
                challenge,
                window: surface.window.raw(),
                incarnation: surface.incarnation.raw(),
                first_picture: binding.first_picture(),
            },
            binding,
        })
    }

    pub fn request(&self) -> Request {
        self.request
    }

    fn current(&self, controller: &WindowController) -> bool {
        let Ok(bound) = self.binding.check_clean(controller) else {
            return false;
        };
        controller.session().presented_frame() == Some(bound.stamp)
            && self.request.window == self.binding.surface().window.raw()
            && self.request.incarnation == self.binding.surface().incarnation.raw()
            && self.request.first_picture == self.binding.first_picture()
            && bound.picture >= self.request.first_picture
    }

    fn check_tls(
        &self,
        controller: &WindowController,
        tls: &rubylight_wire::work_bind::Client,
    ) -> Result<(), Error> {
        let bound = self.binding.check_clean(controller).map_err(policy_error)?;
        if self.request.first_picture != self.binding.first_picture()
            || bound.picture < self.request.first_picture
            || !pin(controller.session(), bound.stamp, tls)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    /// Bind this local consent to the exact authenticated Work generation and
    /// produce the request bytes for the caller to send over TLS.
    pub fn negotiate(
        self,
        controller: &WindowController,
        tls: &mut rubylight_wire::work_bind::Client,
    ) -> Result<(Negotiation, [u8; rubylight_wire::work_bind::REQUEST_LEN]), Error> {
        self.check_tls(controller, tls)?;
        let (wire, bytes) = tls.begin(rubylight_wire::work_bind::Request::Input(self.request))?;
        Ok((
            Negotiation {
                pending: self,
                wire,
            },
            bytes,
        ))
    }

    /// Accept a host invitation bound to the original attachment and generation.
    pub fn accept(
        self,
        controller: &WindowController,
        attachment: &str,
        invite: Invitation,
    ) -> Result<Input, Error> {
        let bound = self.binding.check_clean(controller).map_err(policy_error)?;
        let channel = invite.accept(attachment, bound.stamp.generation, self.request)?;
        Ok(Input {
            binding: self.binding,
            channel: Some(channel),
            last_picture: self.request.first_picture,
            pen_held: None,
        })
    }
}

/// One outstanding TLS input negotiation retaining the local consent and the
/// authenticated wire request until the matching reply is consumed.
pub struct Negotiation {
    pending: Pending,
    wire: rubylight_wire::work_bind::Pending,
}

impl Negotiation {
    pub(crate) fn cancel(self, controller: &mut WindowController) {
        // A queued key can make check_clean fail while this still owns
        // consent. release checks the binding identity independently.
        self.pending.binding.release(controller);
    }

    /// Verify this pending focused clean input consent is still active on
    /// `controller` without mutating transport state.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        self.pending.current(controller)
    }

    /// Validate the clean focused presented surface and generation again, then
    /// consume the matching TLS reply and install the authenticated input route.
    pub fn accept(
        self,
        controller: &WindowController,
        tls: &mut rubylight_wire::work_bind::Client,
        response: &[u8],
    ) -> Result<Input, Error> {
        self.pending.check_tls(controller, tls)?;
        let Self { pending, wire } = self;
        let invitation = tls.finish(wire, response)?;
        let rubylight_wire::work_bind::Invitation::Input(invite) = invitation else {
            return Err(Error::Invalid);
        };
        pending.accept(controller, tls.attachment(), invite)
    }
}

/// Active Work window input route bound to one focused presented surface.
pub struct Input {
    binding: InputBinding,
    channel: Option<Channel>,
    last_picture: u64,
    pen_held: Option<PenSample>,
}

impl Input {
    /// True while a stylus/pen contact (`buttons != 0`) is locally held on this
    /// input route and requires a clean pen-lift on focus loss, withdrawal, or
    /// teardown.
    pub fn pen_held(&self) -> bool {
        self.pen_held.is_some()
    }

    /// Verify that this exact input binding, its live channel, focused
    /// presented surface, and non-regressing picture revision are still
    /// current on `controller`.
    pub(crate) fn current(&self, controller: &WindowController) -> bool {
        if self.channel.is_none() {
            return false;
        }
        let Ok(bound) = self.binding.check(controller) else {
            return false;
        };
        controller.session().presented_frame() == Some(bound.stamp)
            && bound.picture >= self.last_picture
    }

    /// Immediately retire only this old input channel locally without sealing
    /// or sending packets, releasing matching held and queued controller state
    /// even if the channel is already gone and leaving stale or foreign
    /// controllers untouched.
    pub(crate) fn retire(mut self, controller: &mut WindowController) {
        let _ = self.binding.release(controller);
        self.channel.take();
        self.pen_held = None;
    }

    /// Consume one queued event through [`WindowController::dispatch`] and seal
    /// it only when valid and targeted at the bound focused surface, stamped
    /// with the latest presented picture revision.
    pub fn dispatch(
        &mut self,
        controller: &mut WindowController,
        id: InputId,
    ) -> Result<Vec<u8>, Error> {
        if self.channel.is_none() {
            return Err(Error::Stale);
        }
        let (bound, event) = self
            .binding
            .dispatch(controller, id, convert_event)
            .map_err(|err| match err {
                DispatchError::Policy(policy) => policy_error(policy),
                DispatchError::Event(wire) => wire,
            })?;
        let channel = self.channel.as_mut().ok_or(Error::Stale)?;
        // The channel also enforces a non-regressing picture. Dispatch has
        // already recorded the local event, so any seal failure must clear
        // the local held controls before returning to the UI.
        match channel.seal(bound.picture, event) {
            Ok(record) => {
                self.last_picture = bound.picture;
                Ok(record)
            }
            Err(error) => {
                self.channel = None;
                self.pen_held = None;
                self.binding.release(controller);
                Err(error)
            }
        }
    }

    fn send_pointer_event(
        &mut self,
        controller: &mut WindowController,
        x: u32,
        y: u32,
        event: Event,
    ) -> Result<Vec<u8>, Error> {
        if self.channel.is_none() {
            return Err(Error::Stale);
        }
        let bound = self.binding.check(controller).map_err(policy_error)?;
        if controller.session().presented_frame() != Some(bound.stamp)
            || bound.picture < self.last_picture
        {
            return Err(Error::Stale);
        }
        if x >= bound.bounds.width || y >= bound.bounds.height {
            return Err(Error::Invalid);
        }
        event.validate()?;
        let channel = self.channel.as_mut().ok_or(Error::Stale)?;
        match channel.seal(bound.picture, event) {
            Ok(record) => {
                self.last_picture = bound.picture;
                Ok(record)
            }
            Err(error) => {
                self.channel = None;
                self.pen_held = None;
                self.binding.release(controller);
                Err(error)
            }
        }
    }

    /// Seal one native scroll wheel event (`RWIP` v1 kind `7`) for the bound
    /// focused, presented surface at physical client pixel coordinates `(x, y)`.
    pub fn send_wheel(
        &mut self,
        controller: &mut WindowController,
        x: u32,
        y: u32,
        dx: i16,
        dy: i16,
    ) -> Result<Vec<u8>, Error> {
        self.send_pointer_event(controller, x, y, Event::Wheel { x, y, dx, dy })
    }

    /// Seal one native stylus/pen event (`RWIP` v1 kind `8`) for the bound
    /// focused, presented surface, updating local held-pen tracking.
    pub fn send_pen(
        &mut self,
        controller: &mut WindowController,
        sample: PenSample,
    ) -> Result<Vec<u8>, Error> {
        let record = self.send_pointer_event(
            controller,
            sample.x,
            sample.y,
            Event::Pen {
                x: sample.x,
                y: sample.y,
                pressure: sample.pressure,
                tilt_x: sample.tilt_x,
                tilt_y: sample.tilt_y,
                buttons: sample.buttons,
                flags: sample.flags,
            },
        )?;
        self.pen_held = (sample.buttons != 0).then_some(sample);
        Ok(record)
    }

    /// If stylus/pen buttons are locally held, seal a clean zero-pressure
    /// pen-lift (`buttons == 0`, out-of-range) record and clear local held-pen
    /// state. Works both while focused and after focus loss (using the latest
    /// non-regressing picture revision) so teardown never leaves a stuck pen.
    pub fn release_pen(
        &mut self,
        controller: &mut WindowController,
    ) -> Result<Option<Vec<u8>>, Error> {
        let Some(last) = self.pen_held.take() else {
            return Ok(None);
        };
        let picture = match self.binding.check(controller) {
            Ok(bound)
                if controller.session().presented_frame() == Some(bound.stamp)
                    && bound.picture >= self.last_picture =>
            {
                bound.picture
            }
            _ => self.last_picture,
        };
        let lift = Event::Pen {
            x: last.x,
            y: last.y,
            pressure: 0,
            tilt_x: 0,
            tilt_y: 0,
            buttons: 0,
            flags: last.flags & !PEN_FLAG_IN_RANGE,
        };
        let channel = self.channel.as_mut().ok_or(Error::Stale)?;
        match channel.seal(picture, lift) {
            Ok(record) => {
                self.last_picture = picture;
                Ok(Some(record))
            }
            Err(error) => {
                self.channel = None;
                self.binding.release(controller);
                Err(error)
            }
        }
    }

    /// Terminal release. Unconditionally clears local queued and held state on
    /// a matching binding even if sealing fails. On a stale binding, seals a
    /// terminal [`Event::Release`] for the last sent picture without disturbing
    /// any local replacement binding.
    pub fn release(&mut self, controller: &mut WindowController) -> Result<Vec<u8>, Error> {
        self.pen_held = None;
        let picture = match self.binding.release(controller) {
            Some(current) => current.max(self.last_picture),
            None => self.last_picture,
        };
        let mut channel = self.channel.take().ok_or(Error::Stale)?;
        let record = channel.seal(picture, Event::Release)?;
        self.last_picture = picture;
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::workstation::{
        AttachRequest, AttachmentResponse, AttachmentResult, AudioDirection, FrameStamp,
        LossReason, PresentationId, Role, Scope, WorkOffer,
        windows::{
            Incarnation, Rect, Surface, SurfaceFrame, SurfaceKind, SurfaceSnapshot, ViewSize,
            WindowAction, WindowId,
        },
    };

    const OWNER: &str = "local-work-input-attachment";
    const VIEW: ViewSize = ViewSize {
        width: 1920,
        height: 1080,
    };

    fn expect_err<T>(result: Result<T, Error>) -> Error {
        match result {
            Ok(_) => panic!("expected work_input error"),
            Err(error) => error,
        }
    }

    fn key(window: u64, incarnation: u64) -> SurfaceKey {
        SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation))
    }

    fn surface(key: SurfaceKey, kind: SurfaceKind, parent: Option<SurfaceKey>) -> Surface {
        Surface {
            key,
            kind,
            parent,
            modal: false,
            bounds: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale_pct: 100,
        }
    }

    fn attached(role: Role, generation: u64) -> (WindowController, AttachRequest) {
        let mut controller = WindowController::new();
        controller.negotiate(WorkOffer::Compatible);
        let scope = Scope {
            presentation: PresentationId::new(9),
            role,
        };
        let begin = controller.begin_attach(scope).unwrap();
        controller
            .receive_attachment(AttachmentResponse {
                request: begin.request.request,
                selection_revision: begin.request.selection_revision,
                result: AttachmentResult::Affirmative {
                    generation,
                    isolation_verified: true,
                    scope,
                },
            })
            .unwrap();
        (controller, begin.request)
    }

    fn stamp(request: AttachRequest, generation: u64) -> FrameStamp {
        FrameStamp {
            generation,
            selection_revision: request.selection_revision,
            presentation: request.scope.presentation,
        }
    }

    fn snapshot(
        request: AttachRequest,
        generation: u64,
        revision: u64,
        surfaces: Vec<Surface>,
        focused: Option<SurfaceKey>,
    ) -> SurfaceSnapshot {
        SurfaceSnapshot {
            stamp: stamp(request, generation),
            revision,
            surfaces,
            focused,
        }
    }

    fn frame(
        request: AttachRequest,
        generation: u64,
        snapshot_revision: u64,
        surface: SurfaceKey,
        revision: u64,
    ) -> SurfaceFrame {
        SurfaceFrame {
            stamp: stamp(request, generation),
            snapshot_revision,
            surface,
            revision,
        }
    }

    fn ready(generation: u64) -> (WindowController, AttachRequest, Surface, Surface) {
        let (mut controller, request) = attached(Role::Control, generation);
        let monitor = surface(key(1, 1), SurfaceKind::Monitor, None);
        let app = surface(key(2, 1), SurfaceKind::Application, None);
        controller
            .apply_snapshot(snapshot(
                request,
                generation,
                1,
                vec![monitor, app],
                Some(app.key),
            ))
            .unwrap();
        controller
            .accept_surface_frame(frame(request, generation, 1, monitor.key, 1))
            .unwrap();
        controller
            .accept_surface_frame(frame(request, generation, 1, app.key, 2))
            .unwrap();
        (controller, request, monitor, app)
    }

    fn pair(
        controller: &mut WindowController,
        surface: SurfaceKey,
        generation: u64,
        seed: u8,
    ) -> (Channel, Input) {
        let pending = Pending::new(controller, surface).unwrap();
        let req = pending.request();
        assert_ne!(req.challenge, [0u8; 16]);
        assert!(req.first_picture > 0);
        let mut secret = [seed; 32];
        let (host, invite) =
            Channel::pair(&mut secret, [seed; 16], OWNER, generation, req).unwrap();
        let input = pending.accept(controller, OWNER, invite).unwrap();
        (host, input)
    }

    #[test]
    fn focused_key_pointer_and_latest_picture_round_trip_and_release() {
        let (mut controller, request, _, app) = ready(7);
        let pending = Pending::new(&mut controller, app.key).unwrap();
        let req = pending.request();
        assert_eq!(req.first_picture, 2);
        let mut secret = [1u8; 32];
        let (mut host, invite) = Channel::pair(&mut secret, [1u8; 16], OWNER, 7, req).unwrap();
        let mut input = pending.accept(&controller, OWNER, invite).unwrap();

        let k_down = controller.queue_key(0x04, true).unwrap();
        let rec = input.dispatch(&mut controller, k_down).unwrap();
        let (pic, ev) = host.open(&rec).unwrap();
        assert_eq!(pic, 2);
        assert!(
            ev == Event::Key {
                code: 0x04,
                down: true
            }
        );
        assert_eq!(controller.held_inputs().len(), 1);

        // Advance presented frame; next event carries the latest picture revision.
        controller
            .accept_surface_frame(frame(request, 7, 1, app.key, 5))
            .unwrap();
        let mv = controller
            .queue_pointer(app.key, VIEW, 120.0, 240.0, PointerAction::Move)
            .unwrap();
        let rec = input.dispatch(&mut controller, mv).unwrap();
        let (pic, ev) = host.open(&rec).unwrap();
        assert_eq!(pic, 5);
        assert!(ev == Event::Move { x: 120, y: 240 });

        let b_down = controller
            .queue_pointer(app.key, VIEW, 120.0, 240.0, PointerAction::Down(1))
            .unwrap();
        let b_up = controller
            .queue_pointer(app.key, VIEW, 120.0, 240.0, PointerAction::Up(1))
            .unwrap();
        let rec = input.dispatch(&mut controller, b_down).unwrap();
        let (pic, ev) = host.open(&rec).unwrap();
        assert_eq!(pic, 5);
        assert!(
            ev == Event::Button {
                x: 120,
                y: 240,
                button: 1,
                down: true,
            }
        );
        let rec = input.dispatch(&mut controller, b_up).unwrap();
        let (pic, ev) = host.open(&rec).unwrap();
        assert_eq!(pic, 5);
        assert!(
            ev == Event::Button {
                x: 120,
                y: 240,
                button: 1,
                down: false,
            }
        );

        // Terminal release clears local held keys and emits Release at latest picture.
        controller
            .accept_surface_frame(frame(request, 7, 1, app.key, 8))
            .unwrap();
        let rel = input.release(&mut controller).unwrap();
        let (pic, ev) = host.open(&rel).unwrap();
        assert_eq!(pic, 8);
        assert!(ev == Event::Release);
        assert!(controller.held_inputs().is_empty());
        assert_eq!(controller.queued_len(), 0);

        // Terminal: further release or dispatch fails without touching controller.
        assert_eq!(expect_err(input.release(&mut controller)), Error::Stale);
        let next_key = controller.queue_key(0x05, true).unwrap();
        assert_eq!(
            expect_err(input.dispatch(&mut controller, next_key)),
            Error::Stale
        );
        assert_eq!(controller.queued_len(), 1);
    }

    #[test]
    fn rejects_viewers_wrong_focus_incarnation_preexisting_state_and_bad_invites() {
        let (mut viewer, viewer_req) = attached(Role::Viewer, 3);
        let app = surface(key(2, 1), SurfaceKind::Application, None);
        viewer
            .apply_snapshot(snapshot(viewer_req, 3, 1, vec![app], Some(app.key)))
            .unwrap();
        viewer
            .accept_surface_frame(frame(viewer_req, 3, 1, app.key, 1))
            .unwrap();
        assert_eq!(
            expect_err(Pending::new(&mut viewer, app.key)),
            Error::Denied
        );

        let (mut controller, _, monitor, app) = ready(3);
        assert_eq!(
            expect_err(Pending::new(&mut controller, monitor.key)),
            Error::Denied
        );
        assert_eq!(
            expect_err(Pending::new(&mut controller, key(2, 2))),
            Error::Stale
        );

        // Preexisting queued key, held key, or queued action refuse binding until emergency_release.
        let held = controller.queue_key(0x04, true).unwrap();
        assert_eq!(
            expect_err(Pending::new(&mut controller, app.key)),
            Error::Conflict
        );
        controller.dispatch(held).unwrap();
        assert_eq!(
            expect_err(Pending::new(&mut controller, app.key)),
            Error::Conflict
        );
        controller.emergency_release();
        let _act = controller
            .queue_action(app.key, WindowAction::Minimize)
            .unwrap();
        assert_eq!(
            expect_err(Pending::new(&mut controller, app.key)),
            Error::Conflict
        );
        controller.emergency_release();

        // Queueing between Pending::new and Pending::accept is also refused.
        let pending = Pending::new(&mut controller, app.key).unwrap();
        let req = pending.request();
        let mut secret = [2u8; 32];
        let (_, invite) = Channel::pair(&mut secret, [2u8; 16], OWNER, 3, req).unwrap();
        let _queued = controller.queue_key(0x04, true).unwrap();
        assert_eq!(
            expect_err(pending.accept(&controller, OWNER, invite)),
            Error::Conflict
        );
        controller.emergency_release();

        // Wrong generation, attachment, challenge, or first_picture fails accept.
        for bad_case in 0..4 {
            let p = Pending::new(&mut controller, app.key).unwrap();
            let mut req = p.request();
            let mut attachment = OWNER;
            let mut generation = 3;
            match bad_case {
                0 => generation = 4,
                1 => attachment = "other-attachment",
                2 => {
                    req.challenge[0] ^= 1;
                    if req.challenge == [0u8; 16] {
                        req.challenge[1] = 1;
                    }
                }
                _ => req.first_picture += 1,
            }
            let mut secret = [10 + bad_case; 32];
            let (_, invite) = Channel::pair(
                &mut secret,
                [10 + bad_case; 16],
                attachment,
                generation,
                req,
            )
            .unwrap();
            assert!(p.accept(&controller, OWNER, invite).is_err());
        }
    }

    #[test]
    fn rejects_actions_invalid_codes_unfocused_and_out_of_order_without_corrupting_channel() {
        let (mut controller, _, monitor, app) = ready(8);
        let (mut host, mut input) = pair(&mut controller, app.key, 8, 3);

        // Window actions are never transmitted.
        let act = controller
            .queue_action(app.key, WindowAction::Close)
            .unwrap();
        assert_eq!(
            expect_err(input.dispatch(&mut controller, act)),
            Error::Denied
        );
        assert_eq!(controller.queued_len(), 0);
        assert!(controller.held_inputs().is_empty());

        // Pointer targeting unfocused surface is rejected without polluting held state.
        let unfocused = controller
            .queue_pointer(monitor.key, VIEW, 100.0, 100.0, PointerAction::Down(1))
            .unwrap();
        assert_eq!(
            expect_err(input.dispatch(&mut controller, unfocused)),
            Error::Denied
        );
        assert!(controller.held_inputs().is_empty());

        // Invalid HID codes and mouse buttons are rejected without polluting held state or channel.
        for bad_code in [0u32, 0x03, 0xa5, 0xe8, 0x1_0004] {
            let bad = controller.queue_key(bad_code, true).unwrap();
            assert_eq!(
                expect_err(input.dispatch(&mut controller, bad)),
                Error::Invalid
            );
            assert!(controller.held_inputs().is_empty());
        }
        for bad_button in [0u16, 6] {
            let bad = controller
                .queue_pointer(app.key, VIEW, 50.0, 50.0, PointerAction::Down(bad_button))
                .unwrap();
            assert_eq!(
                expect_err(input.dispatch(&mut controller, bad)),
                Error::Invalid
            );
            assert!(controller.held_inputs().is_empty());
        }

        // Out-of-order token stays queued; in-order replay still succeeds.
        let first = controller.queue_key(0x04, true).unwrap();
        let second = controller.queue_key(0x04, false).unwrap();
        assert_eq!(
            expect_err(input.dispatch(&mut controller, second)),
            Error::Conflict
        );
        assert_eq!(controller.queued_len(), 2);

        let r1 = input.dispatch(&mut controller, first).unwrap();
        let r2 = input.dispatch(&mut controller, second).unwrap();
        assert!(
            host.open(&r1).unwrap().1
                == Event::Key {
                    code: 0x04,
                    down: true
                }
        );
        assert!(
            host.open(&r2).unwrap().1
                == Event::Key {
                    code: 0x04,
                    down: false
                }
        );
        // Replaying consumed token returns Stale.
        assert_eq!(
            expect_err(input.dispatch(&mut controller, first)),
            Error::Stale
        );
    }

    #[test]
    fn stale_old_route_releases_last_sent_picture_without_touching_replacement() {
        let (mut controller, request, monitor, app) = ready(9);
        let (mut host1, mut input1) = pair(&mut controller, app.key, 9, 4);

        controller
            .accept_surface_frame(frame(request, 9, 1, app.key, 6))
            .unwrap();
        let k1 = controller.queue_key(0x04, true).unwrap();
        let rec = input1.dispatch(&mut controller, k1).unwrap();
        assert_eq!(host1.open(&rec).unwrap().0, 6);

        // Focus moves to monitor, invalidating input1; replacement input2 binds to monitor.
        controller.focus_surface(monitor.key).unwrap();
        let (mut host2, mut input2) = pair(&mut controller, monitor.key, 9, 5);
        let m_down = controller.queue_key(0x05, true).unwrap();
        let rec2 = input2.dispatch(&mut controller, m_down).unwrap();
        assert_eq!(host2.open(&rec2).unwrap().0, 1);
        let m_up = controller.queue_key(0x05, false).unwrap();

        // Stale input1 cannot dispatch replacement's token.
        assert_eq!(
            expect_err(input1.dispatch(&mut controller, m_up)),
            Error::Stale
        );
        assert_eq!(controller.queued_len(), 1);

        // Stale input1 still seals terminal Release at its last sent picture (6)
        // without touching input2, its held key, or its queued key-up.
        let rel1 = input1.release(&mut controller).unwrap();
        let (pic, ev) = host1.open(&rel1).unwrap();
        assert_eq!(pic, 6);
        assert!(ev == Event::Release);
        assert_eq!(controller.held_inputs().len(), 1);
        assert_eq!(controller.queued_len(), 1);

        let rec3 = input2.dispatch(&mut controller, m_up).unwrap();
        assert!(
            host2.open(&rec3).unwrap().1
                == Event::Key {
                    code: 0x05,
                    down: false
                }
        );
        assert!(controller.held_inputs().is_empty());

        // Same after emergency_release + rebind on same surface & stamp.
        let (mut host3, mut input3) = pair(&mut controller, monitor.key, 9, 6);
        controller.emergency_release();
        let (mut host4, mut input4) = pair(&mut controller, monitor.key, 9, 7);
        let k4 = controller.queue_key(0x06, true).unwrap();
        let rec4 = input4.dispatch(&mut controller, k4).unwrap();
        assert!(
            host4.open(&rec4).unwrap().1
                == Event::Key {
                    code: 0x06,
                    down: true
                }
        );
        let rel3 = input3.release(&mut controller).unwrap();
        let (pic3, ev3) = host3.open(&rel3).unwrap();
        assert_eq!(pic3, 1);
        assert!(ev3 == Event::Release);
        assert_eq!(controller.held_inputs().len(), 1);
    }

    #[test]
    fn sealing_failure_after_dispatch_clears_held_and_queued_controls() {
        let (mut controller, _, _, app) = ready(12);
        let (_host, mut input) = pair(&mut controller, app.key, 12, 8);
        let id = controller.queue_key(4, true).unwrap();
        controller.queue_key(5, true).unwrap();
        input
            .channel
            .as_mut()
            .unwrap()
            .seal(input.last_picture, Event::Release)
            .unwrap();
        assert_eq!(
            expect_err(input.dispatch(&mut controller, id)),
            Error::Unavailable
        );
        assert!(controller.held_inputs().is_empty());
        assert_eq!(controller.queued_len(), 0);
        assert!(!input.binding.is_active());
    }

    #[test]
    fn matching_release_runs_local_emergency_release_even_when_sealing_fails() {
        let (mut controller, _, _, app) = ready(12);
        let (_host, mut input) = pair(&mut controller, app.key, 12, 8);
        let k_down = controller.queue_key(0x04, true).unwrap();
        input.dispatch(&mut controller, k_down).unwrap();
        let _k_queued = controller.queue_key(0x05, true).unwrap();
        assert_eq!(controller.held_inputs().len(), 1);
        assert_eq!(controller.queued_len(), 1);

        // Simulate a channel already retired by an earlier failed seal.
        input.channel = None;
        assert_eq!(expect_err(input.release(&mut controller)), Error::Stale);
        assert!(controller.held_inputs().is_empty());
        assert_eq!(controller.queued_len(), 0);
        assert!(!input.binding.is_active());
    }

    #[test]
    fn geometry_reincarnation_rebind_handoff_loss_and_reattach_permanently_invalidate() {
        // Geometry change with same stamp + fresh frame stays invalid.
        let (mut controller, request, monitor, mut app) = ready(15);
        let (_host, mut input) = pair(&mut controller, app.key, 15, 20);
        app.bounds.width -= 10;
        controller
            .apply_snapshot(snapshot(request, 15, 2, vec![monitor, app], Some(app.key)))
            .unwrap();
        controller
            .accept_surface_frame(frame(request, 15, 2, app.key, 4))
            .unwrap();
        let k = controller.queue_key(0x04, true).unwrap();
        assert_eq!(expect_err(input.dispatch(&mut controller, k)), Error::Stale);

        // Rebind with identical stamp & surface invalidates old input and pending.
        let (mut controller, _, _, app) = ready(15);
        let (_h1, mut old_input) = pair(&mut controller, app.key, 15, 21);
        let stale_pending = Pending::new(&mut controller, app.key).unwrap();
        let stale_req = stale_pending.request();
        let mut s = [22u8; 32];
        let (_, stale_inv) = Channel::pair(&mut s, [22u8; 16], OWNER, 15, stale_req).unwrap();
        let (_h2, _fresh) = pair(&mut controller, app.key, 15, 23);
        let k = controller.queue_key(0x04, true).unwrap();
        assert_eq!(
            expect_err(old_input.dispatch(&mut controller, k)),
            Error::Stale
        );
        assert_eq!(
            expect_err(stale_pending.accept(&controller, OWNER, stale_inv)),
            Error::Stale
        );

        // Handoff, loss, and reattach permanently invalidate.
        for case in 0..3 {
            let (mut c, req, _, app) = ready(15);
            let (_h, mut inp) = pair(&mut c, app.key, 15, 30 + case);
            match case {
                0 => {
                    c.handoff(15, req.selection_revision).unwrap();
                }
                1 => {
                    c.lose(LossReason::Revoked);
                }
                _ => {
                    let begin = c.begin_attach(req.scope).unwrap();
                    c.receive_attachment(AttachmentResponse {
                        request: begin.request.request,
                        selection_revision: begin.request.selection_revision,
                        result: AttachmentResult::Affirmative {
                            generation: 15,
                            isolation_verified: true,
                            scope: req.scope,
                        },
                    })
                    .unwrap();
                    c.apply_snapshot(snapshot(begin.request, 15, 1, vec![app], Some(app.key)))
                        .unwrap();
                    c.accept_surface_frame(frame(begin.request, 15, 1, app.key, 2))
                        .unwrap();
                }
            }
            let maybe_k = c.queue_key(0x04, true);
            if let Ok(k) = maybe_k {
                assert_eq!(expect_err(inp.dispatch(&mut c, k)), Error::Stale);
            } else {
                assert!(!inp.binding.is_active());
            }
        }
    }

    #[test]
    fn retire_cleans_matching_state_without_sealing_and_preserves_other_consents() {
        let (mut controller, request, _, app) = ready(20);
        let active_stamp = stamp(request, 20);
        let pb = controller
            .begin_audio(active_stamp, AudioDirection::Playback)
            .unwrap();
        let clipboard = controller.begin_clipboard(active_stamp).unwrap();
        let (file, _file_obj) = controller.session().begin_file(active_stamp, 1u8).unwrap();

        let (_host, mut input) = pair(&mut controller, app.key, 20, 40);
        assert!(input.current(&controller));
        let k_down = controller.queue_key(0x04, true).unwrap();
        input.dispatch(&mut controller, k_down).unwrap();
        let _k_queued = controller.queue_key(0x05, true).unwrap();
        assert_eq!(controller.held_inputs().len(), 1);
        assert_eq!(controller.queued_len(), 1);
        assert!(input.current(&controller));

        input.retire(&mut controller);
        assert!(controller.held_inputs().is_empty());
        assert_eq!(controller.queued_len(), 0);
        assert!(pb.check(controller.session()).is_ok());
        assert!(clipboard.check(controller.session()).is_ok());
        assert!(file.check(controller.session()).is_ok());
        assert_eq!(controller.session().presented_frame(), Some(active_stamp));

        // Matching retirement still releases held/queued state even with no live channel.
        let (_host2, mut no_channel) = pair(&mut controller, app.key, 20, 41);
        let k_down2 = controller.queue_key(0x06, true).unwrap();
        no_channel.dispatch(&mut controller, k_down2).unwrap();
        let _k_queued2 = controller.queue_key(0x07, true).unwrap();
        no_channel.channel = None;
        assert!(!no_channel.current(&controller));
        no_channel.retire(&mut controller);
        assert!(controller.held_inputs().is_empty());
        assert_eq!(controller.queued_len(), 0);
        assert!(Pending::new(&mut controller, app.key).is_ok());
    }

    #[test]
    fn retire_preserves_replacement_or_foreign_state_and_pending_requires_focused_clean_input() {
        let (mut controller, request, monitor, app) = ready(21);
        let (mut other, _, _, other_app) = ready(21);

        // Stale superseded input never disturbs replacement held or queued events.
        let (_h1, old_input) = pair(&mut controller, app.key, 21, 50);
        let (mut h2, mut live_input) = pair(&mut controller, app.key, 21, 51);
        let k_down = controller.queue_key(0x04, true).unwrap();
        let rec = live_input.dispatch(&mut controller, k_down).unwrap();
        assert!(
            h2.open(&rec).unwrap().1
                == Event::Key {
                    code: 0x04,
                    down: true,
                }
        );
        let k_up = controller.queue_key(0x04, false).unwrap();
        assert!(!old_input.current(&controller));
        assert!(live_input.current(&controller));
        old_input.retire(&mut controller);
        assert!(live_input.current(&controller));
        assert_eq!(controller.held_inputs().len(), 1);
        assert_eq!(controller.queued_len(), 1);
        let rec_up = live_input.dispatch(&mut controller, k_up).unwrap();
        assert!(
            h2.open(&rec_up).unwrap().1
                == Event::Key {
                    code: 0x04,
                    down: false,
                }
        );
        assert!(controller.held_inputs().is_empty());

        // Foreign controller with identical stamp/surface is never released on mismatch.
        let (_ho, other_input) = pair(&mut other, other_app.key, 21, 52);
        let _queued = controller.queue_key(0x05, true).unwrap();
        assert!(!other_input.current(&controller));
        other_input.retire(&mut controller);
        assert!(live_input.current(&controller));
        assert_eq!(controller.queued_len(), 1);
        live_input.retire(&mut controller);
        assert_eq!(controller.queued_len(), 0);

        // Focus-stale route must not trigger unconditional emergency release on the new focus.
        let (_h3, stale_focus) = pair(&mut controller, app.key, 21, 53);
        controller.focus_surface(monitor.key).unwrap();
        let _mon_queued = controller.queue_key(0x06, true).unwrap();
        assert!(!stale_focus.current(&controller));
        stale_focus.retire(&mut controller);
        assert_eq!(controller.queued_len(), 1);
        controller.emergency_release();

        // Pending preconditions backing `Negotiation::current` enforce focused clean input.
        let pending = Pending::new(&mut controller, monitor.key).unwrap();
        assert!(pending.current(&controller));
        assert!(!pending.current(&other));
        controller
            .accept_surface_frame(frame(request, 21, 1, monitor.key, 3))
            .unwrap();
        assert!(pending.current(&controller));
        let q = controller.queue_key(0x07, true).unwrap();
        assert!(!pending.current(&controller));
        controller.dispatch(q).unwrap();
        assert!(!pending.current(&controller));
        controller.emergency_release();
        assert!(!pending.current(&controller));

        let pending2 = Pending::new(&mut controller, monitor.key).unwrap();
        assert!(pending2.current(&controller));
        controller.focus_surface(app.key).unwrap();
        assert!(!pending2.current(&controller));
        controller.focus_surface(monitor.key).unwrap();
        assert!(!pending2.current(&controller));
    }

    #[test]
    fn send_wheel_and_pen_enforce_focus_bounds_and_wire_validity() {
        let (mut controller, request, monitor, app) = ready(9);
        let (mut host, mut input) = pair(&mut controller, app.key, 9, 61);

        // Invalid wheel/pen payloads fail cleanly without retiring the channel.
        assert_eq!(
            expect_err(input.send_wheel(&mut controller, 100, 100, 0, 0)),
            Error::Invalid
        );
        assert_eq!(
            expect_err(input.send_wheel(&mut controller, 1920, 100, 0, 120)),
            Error::Invalid
        );
        assert_eq!(
            expect_err(input.send_pen(
                &mut controller,
                PenSample {
                    x: 100,
                    y: 100,
                    pressure: PEN_MAX_PRESSURE + 1,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: PEN_BUTTON_TIP,
                    flags: PEN_FLAG_IN_RANGE,
                }
            )),
            Error::Invalid
        );
        assert_eq!(
            expect_err(input.send_pen(
                &mut controller,
                PenSample {
                    x: 100,
                    y: 1080,
                    pressure: 512,
                    tilt_x: 0,
                    tilt_y: 0,
                    buttons: PEN_BUTTON_TIP,
                    flags: PEN_FLAG_IN_RANGE,
                }
            )),
            Error::Invalid
        );
        assert!(input.current(&controller));

        // Valid wheel event carries current picture revision.
        let rec_w = input
            .send_wheel(&mut controller, 320, 240, -60, 120)
            .unwrap();
        let (pic, ev) = host.open(&rec_w).unwrap();
        assert_eq!(pic, 2);
        assert!(
            ev == Event::Wheel {
                x: 320,
                y: 240,
                dx: -60,
                dy: 120,
            }
        );

        // Advance frame and send valid pen event.
        controller
            .accept_surface_frame(frame(request, 9, 1, app.key, 6))
            .unwrap();
        let sample = PenSample {
            x: 500,
            y: 400,
            pressure: 800,
            tilt_x: -15,
            tilt_y: 25,
            buttons: PEN_BUTTON_TIP | PEN_BUTTON_BARREL,
            flags: PEN_FLAG_IN_RANGE,
        };
        let rec_p = input.send_pen(&mut controller, sample).unwrap();
        let (pic, ev) = host.open(&rec_p).unwrap();
        assert_eq!(pic, 6);
        assert!(
            ev == Event::Pen {
                x: 500,
                y: 400,
                pressure: 800,
                tilt_x: -15,
                tilt_y: 25,
                buttons: PEN_BUTTON_TIP | PEN_BUTTON_BARREL,
                flags: PEN_FLAG_IN_RANGE,
            }
        );

        // Focus loss rejects wheel and pen; terminal release still closes cleanly.
        controller.focus_surface(monitor.key).unwrap();
        assert_eq!(
            expect_err(input.send_wheel(&mut controller, 100, 100, 0, 120)),
            Error::Stale
        );
        assert_eq!(
            expect_err(input.send_pen(&mut controller, sample)),
            Error::Stale
        );
        let rel = input.release(&mut controller).unwrap();
        let (pic, ev) = host.open(&rel).unwrap();
        assert_eq!(pic, 6);
        assert!(ev == Event::Release);
    }

    #[test]
    fn pen_held_state_tracks_contact_and_emits_clean_lift_on_focus_loss() {
        let (mut controller, request, monitor, app) = ready(11);
        let (mut host, mut input) = pair(&mut controller, app.key, 11, 71);
        assert!(!input.pen_held());
        assert!(input.release_pen(&mut controller).unwrap().is_none());

        let down = PenSample {
            x: 420,
            y: 310,
            pressure: 700,
            tilt_x: 12,
            tilt_y: -8,
            buttons: PEN_BUTTON_TIP,
            flags: PEN_FLAG_IN_RANGE,
        };
        let rec = input.send_pen(&mut controller, down).unwrap();
        assert!(input.pen_held());
        assert!(host.open(&rec).is_ok());

        // Invalid sample fails without clearing the live held pen state.
        assert_eq!(
            expect_err(input.send_pen(
                &mut controller,
                PenSample {
                    pressure: PEN_MAX_PRESSURE + 1,
                    ..down
                }
            )),
            Error::Invalid
        );
        assert!(input.pen_held());

        // Advance frame and release pen cleanly while focused.
        controller
            .accept_surface_frame(frame(request, 11, 1, app.key, 5))
            .unwrap();
        let lift = input
            .release_pen(&mut controller)
            .unwrap()
            .expect("pen lift record");
        assert!(!input.pen_held());
        assert!(input.release_pen(&mut controller).unwrap().is_none());
        let (pic, ev) = host.open(&lift).unwrap();
        assert_eq!(pic, 5);
        assert!(
            ev == Event::Pen {
                x: 420,
                y: 310,
                pressure: 0,
                tilt_x: 0,
                tilt_y: 0,
                buttons: 0,
                flags: 0,
            }
        );

        // Hold pen again, lose focus, and verify release_pen still seals cleanly at last_picture.
        let rec2 = input.send_pen(&mut controller, down).unwrap();
        assert!(host.open(&rec2).is_ok());
        assert!(input.pen_held());
        controller.focus_surface(monitor.key).unwrap();
        let lift2 = input
            .release_pen(&mut controller)
            .unwrap()
            .expect("focus-loss pen lift");
        assert!(!input.pen_held());
        let (pic2, ev2) = host.open(&lift2).unwrap();
        assert_eq!(pic2, 5);
        assert!(
            ev2 == Event::Pen {
                x: 420,
                y: 310,
                pressure: 0,
                tilt_x: 0,
                tilt_y: 0,
                buttons: 0,
                flags: 0,
            }
        );
    }
}
