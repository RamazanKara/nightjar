//! Internal to the sibling Nightjar crates.
//! What every Work channel does before it opens: a random challenge for its request, and the check
//! that its connection belongs to the attachment the user agreed to.

use nightjar_policy::workstation::{FrameStamp, WorkSession};
use rand_core::{OsRng, RngCore};
use rubylight_wire::work_bind::Client;

/// A fresh challenge for one request; None when the system has no randomness to give.
pub fn challenge() -> Option<[u8; 16]> {
    let mut challenge = [0; 16];
    OsRng.try_fill_bytes(&mut challenge).ok()?;
    (challenge != [0; 16]).then_some(challenge)
}

/// Whether `tls` serves the generation of `stamp` for this session's controller. The first
/// connection to pass becomes the session's only one, and the other way round.
pub fn pin(session: &WorkSession, stamp: FrameStamp, tls: &Client) -> bool {
    stamp.generation == tls.generation()
        && session
            .pin_controller(stamp, tls.connection_id(), |owner| {
                tls.pin_owner(owner).is_ok()
            })
            .is_ok()
}

/// Attached Work sessions for the tests of the channels.
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures {
    use nightjar_policy::workstation::{
        AttachRequest, AttachmentResponse, AttachmentResult, FrameStamp, PresentationId, Role,
        Scope, WorkOffer, WorkSession,
        windows::{
            Incarnation, Rect, Surface, SurfaceFrame, SurfaceKey, SurfaceKind, SurfaceSnapshot,
            WindowController, WindowId,
        },
    };

    fn scope(presentation: u64, role: Role) -> Scope {
        Scope {
            presentation: PresentationId::new(presentation),
            role,
        }
    }

    /// The host's yes to `request`, and the stamp its frames then carry.
    fn accepted(request: AttachRequest, generation: u64) -> (AttachmentResponse, FrameStamp) {
        let response = AttachmentResponse {
            request: request.request,
            selection_revision: request.selection_revision,
            result: AttachmentResult::Affirmative {
                generation,
                isolation_verified: true,
                scope: request.scope,
            },
        };
        let stamp = FrameStamp {
            generation,
            selection_revision: request.selection_revision,
            presentation: request.scope.presentation,
        };
        (response, stamp)
    }

    pub fn attach(
        session: &mut WorkSession,
        presentation: u64,
        role: Role,
        generation: u64,
    ) -> FrameStamp {
        let begin = session.begin_attach(scope(presentation, role)).unwrap();
        let (response, stamp) = accepted(begin.request, generation);
        session.receive_attachment(response).unwrap();
        stamp
    }

    /// An attached session that has not shown a frame yet.
    pub fn attached(
        presentation: u64,
        role: Role,
        generation: u64,
    ) -> (WorkSession, FrameStamp) {
        let mut session = WorkSession::new();
        session.negotiate(WorkOffer::Compatible);
        let stamp = attach(&mut session, presentation, role, generation);
        (session, stamp)
    }

    /// An attached session that has shown a frame.
    pub fn presented(
        presentation: u64,
        role: Role,
        generation: u64,
    ) -> (WorkSession, FrameStamp) {
        let (mut session, stamp) = attached(presentation, role, generation);
        session.accept_frame(stamp).unwrap();
        (session, stamp)
    }

    pub fn attach_windows(
        windows: &mut WindowController,
        presentation: u64,
        role: Role,
        generation: u64,
    ) -> FrameStamp {
        let begin = windows.begin_attach(scope(presentation, role)).unwrap();
        let (response, stamp) = accepted(begin.request, generation);
        windows.receive_attachment(response).unwrap();
        stamp
    }

    /// An attached window controller that has no window yet.
    pub fn attached_windows(
        presentation: u64,
        role: Role,
        generation: u64,
    ) -> (WindowController, FrameStamp) {
        let mut windows = WindowController::new();
        windows.negotiate(WorkOffer::Compatible);
        let stamp = attach_windows(&mut windows, presentation, role, generation);
        (windows, stamp)
    }

    /// The only window becomes `id`, focused and shown.
    pub fn show_window(
        windows: &mut WindowController,
        stamp: FrameStamp,
        id: u64,
        revision: u64,
    ) {
        let key = SurfaceKey::new(WindowId::new(id), Incarnation::new(1));
        windows
            .apply_snapshot(SurfaceSnapshot {
                stamp,
                revision,
                surfaces: vec![Surface {
                    key,
                    kind: SurfaceKind::Application,
                    parent: None,
                    modal: false,
                    bounds: Rect {
                        x: 0,
                        y: 0,
                        width: 1280,
                        height: 720,
                    },
                    scale_pct: 100,
                }],
                focused: Some(key),
            })
            .unwrap();
        windows
            .accept_surface_frame(SurfaceFrame {
                stamp,
                snapshot_revision: revision,
                surface: key,
                revision,
            })
            .unwrap();
    }
}
