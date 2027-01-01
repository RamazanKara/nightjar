//! Frame Warp on the client: counts the input that leaves, keeps the host's model, tags and
//! HUD mask, and gives the presenter the shift for each picture
//! (`rubylight_protocol::frame_warp` has the wire formats and the idea).
//!
//! One [`FrameWarp`] per stream, shared by three threads: the control thread counts each
//! relative mouse move and controller packet as it goes on the wire ([`FrameWarp::note_mouse`],
//! [`FrameWarp::note_controller`]) and hands over what the host sends; the presenter asks
//! [`FrameWarp::warp`] for each picture it draws, as late as it can, and uploads the HUD mask
//! when [`FrameWarp::mask_since`] has a newer one.
//!
//! The host's sums and the client's start together at the stream's start, but a packet the
//! host never counted (sent before its control stream was up, or held back while it was
//! silent and then dropped) would leave them apart for good. So whenever the client has sent
//! no mouse motion (or no controller packet) for [`REBASE_IDLE`], everything it sent has
//! reached the picture, and the next tag sets the difference to zero again.
//!
//! The same object draws motion cover ([`crate::motion_cover`]), with Frame Warp or alone
//! ([`FrameWarp::asking`]): a picture that stands in for a later one is moved there and, with
//! Frame Warp on, shifted by the input the later one does not show yet.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::frame_warp_v2::{DEFAULT_ROW, FrameWarpV2Meta, GyroAxes, RequestV2, V2, YawSource};
use crate::motion_cover::{Cover, Placed};
pub use rubylight_protocol::frame_warp::{
    FRAME_WARP_MASK_MESSAGE_TYPE, FRAME_WARP_MODEL_MESSAGE_TYPE, FRAME_WARP_REQUEST_MESSAGE_TYPE,
    FRAME_WARP_TAGS_MESSAGE_TYPE, FrameWarpRequest, Mask, Model, Tag, Tags,
};
use rubylight_protocol::frame_warp::{HELD_NONE, stick_curve};
use rubylight_protocol::motion_cover::{MOTION_COVER_MESSAGE_TYPE, Move, Moves};

mod scanout;
pub use scanout::{MAX_MIDPOINT, Scanout};

/// Input idle this long has reached the picture: the next tag rebases the sums.
pub const REBASE_IDLE: Duration = Duration::from_millis(600);
/// How long a shift takes to fade in when the model locks, and out when it unlocks.
pub const FADE: Duration = Duration::from_millis(150);
/// The most stick history the shift integrates over: more than the game's lag and the
/// network's round trip ever add up to.
pub const MAX_STICK_WINDOW: Duration = Duration::from_millis(400);
/// Frames back a missing tag may be extrapolated from.
const MAX_EXTRAPOLATION: u32 = 4;
/// Tags kept, by frame number.
const TAG_SLOTS: usize = 64;
/// Stick history kept: the shift's window and a margin for a tag naming a packet sent before it
/// (one the host held long, or a present computed for a moment before the newest packet), plus
/// the newest packet before that; at most this many packets.
const STICK_HISTORY: Duration = Duration::from_millis(MAX_STICK_WINDOW.as_millis() as u64 + 600);
const STICK_SAMPLES: usize = 4096;
/// A difference past this many mouse counts is a lost count, not input in flight.
const MOUSE_SANITY: i64 = 200_000;
/// How far past the picture's edge, in fractions of the picture, the edge fill reaches its
/// darkest ([`crate::frame_warp_v2::edge_v2`]).
pub const EDGE_RAMP: f32 = 0.08;

/// Maximum forward prediction lead toward display scanout (caps any bogus refresh-rate input).
pub const MAX_SCANOUT_LEAD: Duration = Duration::from_millis(12);
/// The lens terms of a picture that moves alike everywhere: [`source`] then only shifts.
pub const FLAT: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// The least [`source`] divides by: a point this close to level with the turned camera would
/// sample far outside the picture, and past it from behind the camera.
pub const MIN_DEPTH: f32 = 0.25;

/// Exact 3x3 rotational homography `K * R_z(roll) * R_x(pitch) * R_y(-yaw) * K^-1` normalized by
/// its bottom-right entry, for a camera turn that moves the picture's centre by `pixels` under
/// focal length `focal` and in-plane roll `roll_rad`.
///
/// Returns `(center_shift_px, lens, cross)` where:
/// - `lens = [k.x, k.y, h00, h11]`
/// - `cross = [h01, h10]` (exact yaw-pitch cross coupling and roll; `[0.0, 0.0]` when flat or
///   turning about a single axis with zero roll).
pub fn lens_homography(
    pixels: [f32; 2],
    roll_rad: f32,
    focal: f32,
    size: (u16, u16),
) -> ([f32; 2], [f32; 4], [f32; 2]) {
    if !(focal.is_finite() && focal > 0.0) {
        return (pixels, FLAT, [0.0, 0.0]);
    }
    let size = [f32::from(size.0.max(1)), f32::from(size.1.max(1))];
    let ax = (pixels[0] / focal).clamp(-1.4, 1.4);
    let ay = (pixels[1] / focal).clamp(-1.4, 1.4);
    let az = if roll_rad.is_finite() {
        roll_rad.clamp(-0.25, 0.25)
    } else {
        0.0
    };
    let (sx, cx) = ax.sin_cos();
    let (sy, cy) = ay.sin_cos();
    let (sz, cz) = az.sin_cos();
    let d0 = (cy * cx).max(1e-4);
    let a = size[0] / focal;
    let b = size[1] / focal;
    let kx = (cy * sx / d0) * a;
    let ky = (sy / d0) * b;
    let h00 = (cz * cx + sz * sy * sx) / d0;
    let h11 = (cz * cy) / d0;
    let h01 = (-sz * cy / d0) * (b / a);
    let h10 = ((sz * cx - cz * sy * sx) / d0) * (a / b);
    let shift_x = ((cz * sx - sz * sy * cx) / d0) * focal;
    let shift_y = ((sz * sx + cz * sy * cx) / d0) * focal;
    ([shift_x, shift_y], [kx, ky, h00, h11], [h01, h10])
}

/// What a turn that moves the centre of a picture of `size` pixels by `pixels` does to the
/// rest of it, drawn through a lens of `focal` picture pixels (`Model::focal`): how far the
/// centre moves on the screen, in pixels, and the diagonal/perspective lens terms `[k.x, k.y,
/// n.x, n.y]`.
pub fn lens_terms(pixels: [f32; 2], focal: f32, size: (u16, u16)) -> ([f32; 2], [f32; 4]) {
    let (shift, lens, _) = lens_homography(pixels, 0.0, focal, size);
    (shift, lens)
}

/// The horizontal field of view of `model`'s lens in degrees, for logs; `None` for a picture that
/// moves alike everywhere.
pub fn field_of_view(model: &Model) -> Option<f32> {
    model.lens().map(|focal| {
        2.0 * (f32::from(model.picture_width) * 0.5 / focal)
            .atan()
            .to_degrees()
    })
}

/// Where the output point `p` samples the picture (fractions of the picture, 0 to 1 inside it;
/// the edge fill, [`crate::frame_warp_v2::edge_v2`], comes after): through `lens` and `cross`
/// ([`lens_homography`], or [`FLAT`] / `[0, 0]`) under the centre's shift `shift`.
///
/// ```text
/// num = [q.x * lens.z + q.y * cross.x, q.x * cross.y + q.y * lens.w] - shift
/// source = 0.5 + num / max(1 + dot(q, lens.xy), MIN_DEPTH)
/// ```
///
/// Every renderer's shader draws the same (`frame_warp.hlsl`, `video_warp.frag`, `warp.frag`,
/// `frame_warp.glsl`).
pub fn source_homography(
    p: [f32; 2],
    shift: [f32; 2],
    lens: [f32; 4],
    cross: [f32; 2],
) -> [f32; 2] {
    let q = [p[0] - 0.5, p[1] - 0.5];
    let depth = (1.0 + q[0] * lens[0] + q[1] * lens[1]).max(MIN_DEPTH);
    [
        0.5 + (q[0] * lens[2] + q[1] * cross[0] - shift[0]) / depth,
        0.5 + (q[0] * cross[1] + q[1] * lens[3] - shift[1]) / depth,
    ]
}

/// [`source_homography`] with zero off-diagonal cross terms.
pub fn source(p: [f32; 2], shift: [f32; 2], lens: [f32; 4]) -> [f32; 2] {
    source_homography(p, shift, lens, [0.0, 0.0])
}

/// The output point that samples the picture at `at` ([`source`] undone), or `None` where no
/// point in front of the camera does. For drawing what stays in place as triangles.
pub fn destination(at: [f32; 2], shift: [f32; 2], lens: [f32; 4]) -> Option<[f32; 2]> {
    let s = [at[0] - 0.5, at[1] - 0.5];
    // s * (1 + q.k) = q * n - shift, two linear equations in q.
    let (a, b, c) = (lens[2] - s[0] * lens[0], -s[0] * lens[1], s[0] + shift[0]);
    let (d, e, f) = (-s[1] * lens[0], lens[3] - s[1] * lens[1], s[1] + shift[1]);
    let det = a * e - b * d;
    if det.abs() < 1e-9 {
        return None;
    }
    let q = [(c * e - b * f) / det, (a * f - c * d) / det];
    (1.0 + q[0] * lens[0] + q[1] * lens[1] >= MIN_DEPTH).then_some([q[0] + 0.5, q[1] + 0.5])
}

/// The shift for one picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Warp {
    /// How far to move the content at the picture's centre, in picture pixels (x right, y down).
    /// For a picture that stands in for a later one, how far it moves where it moves most: it can
    /// grow around a still centre, and this is what a presenter draws it again by.
    pub pixels: [f32; 2],
    /// The same as fractions of the picture's width and height.
    pub uv: [f32; 2],
    /// How the rest of the picture follows ([`lens_terms`]): the output point `p` samples the
    /// picture at [`source`]`(p, uv, lens)`. [`FLAT`] for a picture that moves alike everywhere,
    /// which samples at `p - uv`.
    pub lens: [f32; 4],
    /// Whether to draw with the shift and mask at all. False draws the picture as it is.
    pub active: bool,
    /// Whether the host's model is currently locked (mouse, stick, or gyro) or fading out:
    /// true even when the current frame's shift happens to be zero at standstill so high-refresh
    /// presenters keep inter-frame reprojection armed for the start of the next camera turn.
    pub armed: bool,
    /// The HUD mask to keep unshifted, by generation; `None` for none.
    pub mask_generation: Option<u16>,
    /// The shader row ([`crate::frame_warp_v2::V2::row_with_cross`]): the edge fill's strength,
    /// the HUD probe's reach in mask cells, and the off-diagonal 3x3 rotational homography cross
    /// terms `[h01, h10]`; [`DEFAULT_ROW`] without a shift.
    pub v2: [f32; 4],
}

impl Default for Warp {
    fn default() -> Self {
        Self {
            pixels: [0.0; 2],
            uv: [0.0; 2],
            lens: FLAT,
            active: false,
            armed: false,
            mask_generation: None,
            v2: DEFAULT_ROW,
        }
    }
}

impl Warp {
    /// The homography the shaders draw this shift with, as motion cover writes one.
    fn as_move(&self) -> Move {
        if !self.active {
            return Move::STILL;
        }
        let ([kx, ky, h00, h11], [_, _, h01, h10]) = (self.lens, self.v2);
        Move([h00, h01, -self.uv[0], h10, h11, -self.uv[1], kx, ky])
    }

    /// This shift of a later picture, drawn with one that is moved on to it (`placed`). `row` is
    /// the shader row and `size` the picture's.
    fn on(self, placed: &Placed, row: [f32; 4], size: (u16, u16)) -> Self {
        // Too far together: the cover alone.
        let whole = self.as_move().then(&placed.by).unwrap_or(placed.by);
        if whole == Move::STILL {
            return Self {
                armed: self.armed,
                ..Self::default()
            };
        }
        let [h00, h01, x, h10, h11, y, kx, ky] = whole.0;
        // The shaders skip a picture whose centre does not move, but one can grow around it.
        let x = if (x, y, h01, h10) == (0.0, 0.0, 0.0, 0.0) {
            1e-6
        } else {
            x
        };
        let size = [f32::from(size.0), f32::from(size.1)];
        let pixels = [
            [0.0, 0.0],
            [-0.5, -0.5],
            [0.5, -0.5],
            [-0.5, 0.5],
            [0.5, 0.5],
        ]
        .map(|p| {
            let from = whole.apply(p);
            [(p[0] - from[0]) * size[0], (p[1] - from[1]) * size[1]]
        })
        .into_iter()
        .max_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])))
        .unwrap_or_default();
        Self {
            pixels,
            uv: [-x, -y],
            lens: [kx, ky, h00, h11],
            active: true,
            v2: [row[0], row[1], h01, h10],
            ..self
        }
    }
}

/// What the statistics overlay shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    /// The host's model, once one has arrived.
    pub model: Option<Model>,
    /// The latest shift, picture pixels.
    pub pixels: [f32; 2],
    /// The largest shift length in the last second, picture pixels.
    pub peak: f32,
    /// Pictures drawn with a shift, and those whose tag had to be extrapolated or was missing.
    pub warped: u64,
    pub extrapolated: u64,
    pub untagged: u64,
    /// Cells set in the HUD mask.
    pub mask_cells: usize,
    /// The confidence envelope, the host's latest meta and the gyro packets counted.
    pub v2: crate::frame_warp_v2::Status,
    /// Whether the stream runs Frame Warp: with motion cover alone, all of the above is empty.
    pub warps: bool,
    /// Motion cover's counts, while the stream runs it.
    pub cover: Option<crate::motion_cover::Status>,
}

/// Frame Warp for one stream (see the module documentation).
pub struct FrameWarp {
    epoch: Instant,
    /// Active controller slot (`u8::MAX` when controller tracking is disabled).
    controller: std::sync::atomic::AtomicU8,
    mask_max_width: u16,
    predictor: Mutex<Predictor>,
    mask: Mutex<Option<Arc<Mask>>>,
    /// Pending controller-slot rebind request for `ControlSession::poll` to send to the host.
    pending_rebind: Mutex<Option<RequestV2>>,
    /// The last request sent was a start.
    started: AtomicBool,
    /// Whether gyro is currently locked on the host (`0x5549` `GYRO_LOCKED`); read lock-free.
    gyro_locked: AtomicBool,
    /// One more for each relative mouse move and each packet of the tracked pad that went on
    /// the wire (wrapping), read without the predictor's lock ([`FrameWarp::input_seq`]).
    input_seq: AtomicU32,
    /// The tracked pad's right stick as last sent, x in the high half and y in the low.
    stick: AtomicU32,
    /// The stick dead zone of the host's latest model (`f32` bits; 0 before one).
    stick_deadzone: AtomicU32,
    /// Configured stream frame rate in Hz (`f32` bits; 0 when unknown), preserved across resets.
    fps: AtomicU32,
    /// Whether the stream asks for Frame Warp, and for motion cover.
    warps: AtomicBool,
    covers: AtomicBool,
    cover: Mutex<Cover>,
    /// The stream's picture, width in the high half and height in the low.
    picture: AtomicU32,
}

impl FrameWarp {
    /// Tracks the right stick of input stream controller `controller`, if any, and takes HUD
    /// masks up to `mask_max_width` cells wide (0 for none, as a presenter that cannot draw
    /// them asks).
    pub fn new(controller: Option<u8>, mask_max_width: u16) -> Arc<Self> {
        Self::asking(controller, mask_max_width, true, false)
    }

    /// [`Self::new`] for a stream that asks for Frame Warp (`warps`), motion cover (`covers`) or
    /// both.
    pub fn asking(
        controller: Option<u8>,
        mask_max_width: u16,
        warps: bool,
        covers: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            epoch: Instant::now(),
            controller: std::sync::atomic::AtomicU8::new(controller.unwrap_or(u8::MAX)),
            mask_max_width,
            predictor: Mutex::new(Predictor::new(controller)),
            mask: Mutex::new(None),
            pending_rebind: Mutex::new(None),
            started: AtomicBool::new(false),
            gyro_locked: AtomicBool::new(false),
            input_seq: AtomicU32::new(0),
            stick: AtomicU32::new(0),
            stick_deadzone: AtomicU32::new(0.0f32.to_bits()),
            fps: AtomicU32::new(0),
            warps: AtomicBool::new(warps),
            covers: AtomicBool::new(covers),
            cover: Mutex::new(Cover::default()),
            picture: AtomicU32::new(0),
        })
    }

    /// Whether the stream asks for Frame Warp.
    pub fn warps(&self) -> bool {
        self.warps.load(Ordering::Acquire)
    }

    /// Whether Frame Warp moves the camera now: it was asked for, and the predictor shifts with
    /// a locked model (mouse, stick, or gyro) or the fade-out of one. Motion cover alone or an
    /// armed present never sets it.
    pub fn leads(&self) -> bool {
        self.leads_at(Instant::now())
    }

    /// [`Self::leads`] at `at`.
    pub fn leads_at(&self, at: Instant) -> bool {
        self.warps() && self.predictor().leads(self.us(at))
    }

    /// Whether the stream asks for motion cover.
    pub fn covers(&self) -> bool {
        self.covers.load(Ordering::Acquire)
    }

    /// Gives up what a host that lists the control messages `ids` does not offer; whether
    /// anything is left.
    pub fn keep_offered(&self, ids: &[u16]) -> bool {
        for (asks, id) in [
            (&self.warps, FRAME_WARP_REQUEST_MESSAGE_TYPE),
            (&self.covers, MOTION_COVER_MESSAGE_TYPE),
        ] {
            if !ids.contains(&id) {
                asks.store(false, Ordering::Release);
            }
        }
        self.warps() || self.covers()
    }

    /// The time from one picture to the next.
    pub fn period_us(&self) -> u64 {
        self.cover().period_us()
    }

    /// The size of the stream's picture.
    pub fn set_picture(&self, width: u16, height: u16) {
        self.picture.store(
            (u32::from(width) << 16) | u32::from(height),
            Ordering::Release,
        );
    }

    fn cover(&self) -> MutexGuard<'_, Cover> {
        self.cover.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The host's message about how the pictures moved (0x5559).
    pub fn on_moves(&self, moves: &Moves) {
        self.on_moves_at(moves, Instant::now());
    }

    /// [`Self::on_moves`] for a message that arrived at `at`.
    pub fn on_moves_at(&self, moves: &Moves, at: Instant) {
        self.cover().on_moves(moves, self.us(at));
    }

    /// Whether the picture on the screen may still have to stand in for a later one: worth a look
    /// ([`Self::peek_at`]) at every refresh.
    pub fn cover_watches(&self) -> bool {
        self.covers() && self.cover().watches(self.us(Instant::now()))
    }

    /// Whether motion cover moved the last drawn picture on.
    pub fn covering(&self) -> bool {
        self.covers() && self.cover().covering()
    }

    /// Motion measurements and residual decisions for the end-of-stream log.
    pub fn cover_summary(&self) -> Option<String> {
        self.covers().then(|| self.cover().summary())
    }

    /// Motion to draw beside the last camera transform.
    pub fn reprojection(&self) -> crate::reprojection::Plan {
        if self.covers() {
            self.cover().reprojection()
        } else {
            Default::default()
        }
    }

    /// Weight for a repeat check against what the display actually accepted.
    /// The last draw may have been refused or fallen back to camera motion alone.
    pub fn residual_at(&self, at: Instant) -> f32 {
        if self.covers() {
            self.cover().residual_at(self.us(at))
        } else {
            0.0
        }
    }

    /// Whether a held picture with usable optical flow needs a new draw even
    /// when the view is stationary. Like a peek, this never counts a present.
    pub fn residual_changed(&self, at: Instant) -> bool {
        self.covers() && self.cover().residual_changed(self.us(at))
    }

    /// How long after a picture motion cover can move it on ([`Cover::longest_us`]).
    pub fn longest_cover_us(&self) -> u64 {
        self.cover().longest_us()
    }

    /// The shift of `frame` at `now`: its own, or for a picture that is overdue the one of the
    /// picture it stands in for.
    fn look(&self, frame: u32, now: u64, drawn: bool, scanout: Scanout) -> Warp {
        let covers = self.covers();
        let placed = covers
            .then(|| self.cover().place(frame, now, drawn))
            .flatten();
        let target = placed.map_or(frame, |placed| placed.target);
        let mut predictor = self.predictor();
        let mut warp = predictor.shift(target, now, drawn, scanout);
        warp.armed |= covers;
        let Some(placed) = placed else { return warp };
        warp.mask_generation = predictor.mask_generation;
        let row = predictor.v2.row_with_cross(target, [0.0, 0.0]);
        let packed = self.picture.load(Ordering::Acquire);
        let size = match predictor.model {
            _ if packed != 0 => ((packed >> 16) as u16, packed as u16),
            Some(model) => (model.picture_width, model.picture_height),
            None => (1920, 1080),
        };
        warp.on(&placed, row, size)
    }

    fn tracked_controller(&self) -> Option<u8> {
        let slot = self.controller.load(Ordering::Acquire);
        (slot != u8::MAX).then_some(slot)
    }

    /// Whether gyro is currently locked on the host (`0x5549` `GYRO_LOCKED`).
    pub fn gyro_locked(&self) -> bool {
        self.gyro_locked.load(Ordering::Acquire)
    }

    /// Returns a pending `RequestV2` when the active controller slot dynamically rebound.
    pub fn take_rebind_request(&self) -> Option<RequestV2> {
        self.pending_rebind
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Configures the stream's nominal frame rate in Hz for single-tag extrapolation.
    pub fn set_fps(&self, fps: f32) {
        if fps.is_finite() && fps > 0.0 {
            self.fps.store(fps.to_bits(), Ordering::Release);
            self.predictor().set_fps(fps);
            self.cover().set_fps(fps);
        }
    }

    /// The request that starts (or stops) this stream's Frame Warp on the host. The host
    /// counts input from the request that starts it, so starting restarts the counts here too;
    /// a repeated start keeps them. Every renderer here turns the picture through a lens, so the
    /// request asks for the game's, and the tracked pad's gyro turns the camera too (the host
    /// finds its yaw axis).
    pub fn request(&self, enabled: bool) -> RequestV2 {
        let controller = self.tracked_controller();
        if self.started.swap(enabled, Ordering::AcqRel) != enabled && enabled {
            let mut predictor = Predictor::new(controller);
            let fps = f32::from_bits(self.fps.load(Ordering::Acquire));
            if fps.is_finite() && fps > 0.0 {
                predictor.set_fps(fps);
            }
            *self.predictor() = predictor;
            *self.mask.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *self
                .pending_rebind
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.gyro_locked.store(false, Ordering::Release);
            self.stick_deadzone
                .store(0.0f32.to_bits(), Ordering::Release);
        }
        if !enabled {
            *self
                .pending_rebind
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = None;
            self.gyro_locked.store(false, Ordering::Release);
        }
        let request = pad_request(controller, self.mask_max_width, enabled);
        self.predictor().set_request(request);
        request
    }

    fn us(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.epoch).as_micros() as u64
    }

    fn predictor(&self) -> MutexGuard<'_, Predictor> {
        self.predictor.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A relative mouse move as it goes on the wire.
    pub fn note_mouse(&self, dx: i16, dy: i16) {
        let now = self.us(Instant::now());
        self.predictor().note_mouse(dx, dy, now);
        if dx != 0 || dy != 0 {
            self.input_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// A controller packet as it goes on the wire.
    pub fn note_controller(&self, number: u16, right_stick: (i16, i16)) {
        let now = self.us(Instant::now());
        let mut tracked = self.tracked_controller();
        let mut predictor = self.predictor();
        // During an active Frame Warp stream (`started`), if the configured slot has been silent
        // for >= 2 s while another pad slot (`0..16`) actively deflects its right stick,
        // dynamically rebind to that slot and queue a fresh `RequestV2` for the host so stick/gyro
        // Frame Warp works on slots 1..15.
        if self.started.load(Ordering::Acquire)
            && let Some(current) = tracked
            && u16::from(current) != number
            && let Ok(slot) = u8::try_from(number)
            && slot < 16
            && (right_stick
                .0
                .unsigned_abs()
                .max(right_stick.1.unsigned_abs())
                > 8192)
            && predictor.controller_idle_for(now, 2_000_000)
        {
            self.controller.store(slot, Ordering::Release);
            predictor.rebind_controller(slot);
            self.gyro_locked.store(false, Ordering::Release);
            tracked = Some(slot);
            let req = pad_request(Some(slot), self.mask_max_width, true);
            predictor.rebind_request(req);
            *self
                .pending_rebind
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(req);
        }
        predictor.note_controller(number, right_stick, now);
        drop(predictor);
        if tracked.map(u16::from) == Some(number) {
            let packed = (u32::from(right_stick.0 as u16) << 16) | u32::from(right_stick.1 as u16);
            self.stick.store(packed, Ordering::Release);
            self.input_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// A count of the input that can move the shift: one more for every relative mouse move
    /// and every packet of the tracked pad sent since the stream started (wrapping). Without
    /// the predictor's lock, for a presenter deciding whether to look at the shift again: it
    /// cannot have moved for input while this stays the same.
    pub fn input_seq(&self) -> u32 {
        self.input_seq.load(Ordering::Acquire)
    }

    /// Whether the tracked pad's right stick, as last sent, is outside the dead zone of the
    /// host's latest model (any deflection before a model arrives): the stick's part of the
    /// shift grows on every refresh while it is. False without a tracked pad. Without the
    /// predictor's lock.
    pub fn stick_deflected(&self) -> bool {
        if self.tracked_controller().is_none() {
            return false;
        }
        let packed = self.stick.load(Ordering::Acquire);
        let (x, y) = ((packed >> 16) as u16 as i16, packed as u16 as i16);
        let deadzone = f32::from_bits(self.stick_deadzone.load(Ordering::Acquire));
        stick_curve(x, y, deadzone, 1.0) != [0.0; 2]
    }

    pub fn on_model(&self, model: Model) {
        self.predictor().on_model(model);
        self.stick_deadzone
            .store(model.stick_deadzone.to_bits(), Ordering::Release);
    }

    pub fn on_tags(&self, tags: &Tags) {
        let now = self.us(Instant::now());
        self.predictor().on_tags(tags, now);
    }

    /// A motion packet as it goes on the wire (x, y, z as sent): the gyro.
    pub fn note_motion(&self, number: u8, kind: u8, xyz: [f32; 3]) {
        let now = self.us(Instant::now());
        if self.predictor().note_motion(number, kind, xyz, now) {
            self.input_seq.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// A frame's meta from the host (0x5549).
    pub fn on_meta(&self, meta: FrameWarpV2Meta) {
        let now = self.us(Instant::now());
        let mut predictor = self.predictor();
        predictor.on_meta(meta, now);
        self.gyro_locked
            .store(predictor.v2.gyro_locked(), Ordering::Release);
    }

    pub fn on_mask(&self, mask: Mask) {
        let cells = mask.count();
        let generation = mask.generation;
        let mask = (!mask.is_clear()).then(|| Arc::new(mask));
        let present = mask.is_some();
        *self.mask.lock().unwrap_or_else(|e| e.into_inner()) = mask;
        self.predictor()
            .on_mask(present.then_some(generation), cells);
    }

    /// The shift for picture `frame` (the video frame number) drawn now.
    pub fn warp(&self, frame: u32) -> Warp {
        self.warp_at(frame, Instant::now())
    }

    /// The shift for picture `frame` predicted forward by `lead` (clamped to [`MAX_SCANOUT_LEAD`])
    /// toward the target display scanout instant.
    pub fn warp_with_lead(&self, frame: u32, lead: Duration) -> Warp {
        self.warp_at(frame, Instant::now() + lead.min(MAX_SCANOUT_LEAD))
    }

    /// The shift for picture `frame` drawn at `at`.
    pub fn warp_at(&self, frame: u32, at: Instant) -> Warp {
        self.look(frame, self.us(at), true, Scanout::default())
    }

    /// Latch input at `now` and predict the turn through the display's scan.
    pub fn warp_for_scanout(&self, frame: u32, now: Instant, scanout: Scanout) -> Warp {
        let centre = now + scanout.lead.min(MAX_SCANOUT_LEAD);
        self.look(frame, self.us(centre), true, scanout)
    }

    /// The shift picture `frame` would get if drawn now, without counting it in the
    /// statistics: for a presenter deciding whether to draw the same picture again.
    pub fn peek(&self, frame: u32) -> Warp {
        self.peek_at(frame, Instant::now())
    }

    /// [`FrameWarp::peek`] predicted forward by `lead` (clamped to [`MAX_SCANOUT_LEAD`]).
    pub fn peek_with_lead(&self, frame: u32, lead: Duration) -> Warp {
        self.peek_at(frame, Instant::now() + lead.min(MAX_SCANOUT_LEAD))
    }

    /// [`FrameWarp::peek`] at `at`.
    pub fn peek_at(&self, frame: u32, at: Instant) -> Warp {
        self.look(frame, self.us(at), false, Scanout::default())
    }

    /// [`Self::warp_for_scanout`] without counting a draw, for repeat decisions.
    pub fn peek_for_scanout(&self, frame: u32, now: Instant, scanout: Scanout) -> Warp {
        let centre = now + scanout.lead.min(MAX_SCANOUT_LEAD);
        self.look(frame, self.us(centre), false, scanout)
    }

    /// The HUD mask when its generation is not `known` (`None` asks for whatever there is).
    /// `Some(None)` means the mask was cleared.
    pub fn mask_since(&self, known: Option<u16>) -> Option<Option<Arc<Mask>>> {
        let mask = self.mask.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let generation = mask.as_ref().map(|m| m.generation);
        (generation != known).then_some(mask)
    }

    pub fn status(&self) -> Status {
        let now = self.us(Instant::now());
        Status {
            warps: self.warps(),
            cover: self.covers().then(|| self.cover().status()),
            ..self.predictor().status(now)
        }
    }
}

impl std::fmt::Debug for FrameWarp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameWarp")
            .field("controller", &self.tracked_controller())
            .field("mask_max_width", &self.mask_max_width)
            .finish_non_exhaustive()
    }
}

/// The request a stream tracking `controller` sends: the lens, and the pad's gyro too.
fn pad_request(controller: Option<u8>, mask_max_width: u16, enabled: bool) -> RequestV2 {
    RequestV2 {
        gyro: controller.is_some(),
        axes: GyroAxes {
            yaw: YawSource::Auto,
            ..GyroAxes::default()
        },
        ..RequestV2::new(FrameWarpRequest {
            enabled,
            controller,
            mask_max_width,
            lens: true,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct StickSample {
    at_us: u64,
    /// The packet's number among those sent for the tracked pad (wrapping, from 1).
    seq: u32,
    stick: (i16, i16),
}

/// The drawn turn before confidence, lens and scanout. Blend only across a gap
/// in tags. A peek for a redraw that never happens must not start a transition.
#[derive(Clone, Copy, Debug)]
struct TaggedTurn {
    frame: u32,
    at_us: u64,
    shift: [f32; 2],
    tagged: bool,
    remaining_us: u64,
}

impl TaggedTurn {
    const FADE_US: u64 = 66_667; // four 60 Hz pictures

    fn next(previous: Option<Self>, frame: u32, at_us: u64, target: Option<[f32; 2]>) -> Self {
        let mut next = Self {
            frame,
            at_us,
            shift: target.unwrap_or_default(),
            tagged: target.is_some(),
            remaining_us: 0,
        };
        let Some(prev) = previous else { return next };
        // Never reuse a turn across a seek or a large frame-number jump.
        if frame.wrapping_sub(prev.frame) > MAX_EXTRAPOLATION {
            return next;
        }
        let remaining = if prev.tagged == next.tagged {
            prev.remaining_us
        } else {
            Self::FADE_US
        };
        let elapsed = at_us.saturating_sub(prev.at_us);
        if elapsed < remaining {
            next.remaining_us = remaining - elapsed;
            let keep = next.remaining_us as f32 / remaining as f32;
            for (shift, old) in next.shift.iter_mut().zip(prev.shift) {
                *shift += (old - *shift) * keep;
            }
        }
        next
    }
}

/// The pure state behind [`FrameWarp`], on microseconds from the stream's start.
#[derive(Debug)]
pub struct Predictor {
    model: Option<Model>,
    /// The last locked model, which a fade out keeps shifting by.
    fading: Option<Model>,
    weight: f32,
    weight_at_us: Option<u64>,
    gain_from: Option<(u64, Model)>,
    turn: Option<TaggedTurn>,
    tags: [Option<Tag>; TAG_SLOTS],
    newest: Option<u32>,
    /// Configured stream frame period in seconds (`1.0 / fps`), when known.
    configured_frame_period_s: Option<f32>,
    /// Frame period in seconds estimated from consecutive tag arrival intervals when `set_fps`
    /// has not been called.
    observed_frame_period_s: Option<f32>,
    /// Latest `(frame, now_us)` observed in `on_tags`, for estimating the tag interval.
    last_tag_at: Option<(u32, u64)>,
    mouse: (i32, i32),
    mouse_offset: (i32, i32),
    last_mouse_us: Option<u64>,
    controller: Option<u8>,
    controller_seq: u32,
    seq_offset: u32,
    last_controller_us: Option<u64>,
    stick: VecDeque<StickSample>,
    mask_generation: Option<u16>,
    mask_cells: usize,
    v2: V2,
    last: [f32; 2],
    peaks: VecDeque<(u64, f32)>,
    warped: u64,
    extrapolated: u64,
    untagged: u64,
}

/// `a` comes after `b` in wrapping frame order.
fn after(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) < u32::MAX / 2
}

/// Prevents an extrapolated mouse tag from advancing past what the client has actually sent in the
/// same direction (eliminating backward warp snaps when a player stops after a fast flick, and
/// stopping stick/gyro camera motion from creating phantom mouse extrapolation when the mouse is
/// still).
fn clamp_extrapolated_delta(delta: i64, remaining: i64) -> i32 {
    let clamped = if (remaining >= 0 && delta > remaining) || (remaining <= 0 && delta < remaining)
    {
        remaining
    } else {
        delta
    };
    clamped.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl Predictor {
    pub fn new(controller: Option<u8>) -> Self {
        Self {
            model: None,
            fading: None,
            weight: 0.0,
            weight_at_us: None,
            gain_from: None,
            turn: None,
            tags: [None; TAG_SLOTS],
            newest: None,
            configured_frame_period_s: None,
            observed_frame_period_s: None,
            last_tag_at: None,
            mouse: (0, 0),
            mouse_offset: (0, 0),
            last_mouse_us: None,
            controller,
            controller_seq: 0,
            seq_offset: 0,
            last_controller_us: None,
            stick: VecDeque::new(),
            mask_generation: None,
            mask_cells: 0,
            last: [0.0; 2],
            peaks: VecDeque::new(),
            warped: 0,
            extrapolated: 0,
            untagged: 0,
            v2: V2::new(pad_request(controller, 0, false)),
        }
    }

    pub fn note_mouse(&mut self, dx: i16, dy: i16, now_us: u64) {
        if dx == 0 && dy == 0 {
            return;
        }
        self.mouse.0 = self.mouse.0.wrapping_add(i32::from(dx));
        self.mouse.1 = self.mouse.1.wrapping_add(i32::from(dy));
        self.last_mouse_us = Some(now_us);
    }

    pub fn note_controller(&mut self, number: u16, right_stick: (i16, i16), now_us: u64) {
        if self.controller.map(u16::from) != Some(number) {
            return;
        }
        self.controller_seq = self.controller_seq.wrapping_add(1);
        self.last_controller_us = Some(now_us);
        // Sample times never go back, so the shift finds its window from the newest end.
        let at_us = self
            .stick
            .back()
            .map_or(now_us, |last| now_us.max(last.at_us));
        self.stick.push_back(StickSample {
            at_us,
            seq: self.controller_seq,
            stick: right_stick,
        });
        // Keep the newest sample before the window too: it says what was held at its start.
        while self.stick.len() > STICK_SAMPLES
            || self.stick.len() > 1
                && at_us.saturating_sub(self.stick[1].at_us) > STICK_HISTORY.as_micros() as u64
        {
            self.stick.pop_front();
        }
    }

    pub fn controller_idle_for(&self, now_us: u64, threshold_us: u64) -> bool {
        self.last_controller_us
            .is_none_or(|last| now_us.saturating_sub(last) >= threshold_us)
    }

    pub fn rebind_controller(&mut self, slot: u8) {
        self.controller = Some(slot);
        self.controller_seq = 0;
        self.seq_offset = 0;
        self.last_controller_us = None;
        self.stick.clear();
        // Old buffered tags carry sequence numbers from the previous pad slot.
        for tag in self.tags.iter_mut().flatten() {
            tag.controller_seq = 0;
            tag.controller_held_us = HELD_NONE;
        }
    }

    pub fn rebind_request(&mut self, request: RequestV2) {
        self.v2.rebind_request(request);
    }

    pub fn is_locked(&self) -> bool {
        (self.v2.gyro_locked() && self.model.is_some()) || self.model.is_some_and(|m| m.locked())
    }

    /// Whether the predictor moves the camera at `now_us`: a locked model (mouse, stick, or
    /// gyro), or a locked one still fading out with a shift above zero.
    pub fn leads(&self, now_us: u64) -> bool {
        if self.is_locked() {
            return true;
        }
        if self.fading.is_none() || self.weight <= 0.0 {
            return false;
        }
        let elapsed = self.weight_at_us.map_or(0, |at| now_us.saturating_sub(at));
        self.weight - elapsed as f32 / FADE.as_micros() as f32 > 0.0
    }

    /// Blend the calibration, never the player's input. A stop or reversal still
    /// reaches the very next draw even when the host is adjusting sensitivity.
    fn gains_at(&self, mut model: Model, now_us: u64) -> Model {
        if let Some((at, old)) = self.gain_from {
            let elapsed = now_us.saturating_sub(at);
            if elapsed < TaggedTurn::FADE_US {
                let t = elapsed as f32 / TaggedTurn::FADE_US as f32;
                let blend =
                    |a: [f32; 2], b: [f32; 2]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
                if old.mouse_locked && model.mouse_locked {
                    model.mouse_gain = blend(old.mouse_gain, model.mouse_gain);
                }
                if old.stick_locked && model.stick_locked {
                    model.stick_gain = blend(old.stick_gain, model.stick_gain);
                }
            }
        }
        model
    }

    pub fn on_model(&mut self, model: Model) {
        if !model.locked()
            && let (Some(old), Some(at)) = (self.fading, self.weight_at_us)
        {
            self.fading = Some(self.gains_at(old, at));
        }
        self.gain_from = self.model.zip(self.weight_at_us).and_then(|(old, at)| {
            (old.locked()
                && model.locked()
                && old.picture_width == model.picture_width
                && old.picture_height == model.picture_height)
                .then(|| (at, self.gains_at(old, at)))
        });
        if model.locked() || self.v2.gyro_locked() {
            self.fading = Some(model);
        }
        self.model = Some(model);
    }

    /// The request that went out: a different one (another gyro pad) starts the gyro afresh.
    pub fn set_request(&mut self, request: RequestV2) {
        if *self.v2.request() != request {
            self.v2 = V2::new(request);
        }
    }

    pub fn note_motion(&mut self, number: u8, kind: u8, xyz: [f32; 3], now_us: u64) -> bool {
        self.v2.note_motion(number, kind, xyz, now_us)
    }

    pub fn on_meta(&mut self, meta: FrameWarpV2Meta, now_us: u64) {
        self.v2.on_meta(meta, now_us);
        if self.v2.gyro_locked() && self.model.is_some() {
            self.fading = self.model;
        }
    }

    pub fn on_mask(&mut self, generation: Option<u16>, cells: usize) {
        self.mask_generation = generation;
        self.mask_cells = cells;
    }

    pub fn set_fps(&mut self, fps: f32) {
        if fps.is_finite() && fps > 0.0 {
            self.configured_frame_period_s = Some(1.0 / fps.clamp(1.0, 1000.0));
        }
    }

    fn frame_period_s(&self) -> f32 {
        self.configured_frame_period_s
            .or(self.observed_frame_period_s)
            .unwrap_or(1.0 / 60.0)
    }

    pub fn on_tags(&mut self, tags: &Tags, now_us: u64) {
        let mut newest: Option<Tag> = None;
        for tag in &tags.tags {
            if let Some(current_newest) = self.newest
                && after(current_newest, tag.frame)
                && current_newest.wrapping_sub(tag.frame) >= TAG_SLOTS as u32
            {
                continue;
            }
            let slot = &mut self.tags[tag.frame as usize % TAG_SLOTS];
            if slot.is_none_or(|old| old.frame == tag.frame || after(tag.frame, old.frame)) {
                *slot = Some(*tag);
            }
            if newest.is_none_or(|n| after(tag.frame, n.frame)) {
                newest = Some(*tag);
            }
        }
        let Some(tag) = newest else { return };
        if self.newest.is_some_and(|n| !after(tag.frame, n)) {
            return;
        }
        if let Some((prev_frame, prev_us)) = self.last_tag_at {
            let frame_diff = tag.frame.wrapping_sub(prev_frame);
            if (1..=60).contains(&frame_diff) && now_us > prev_us {
                let per_frame_us = (now_us - prev_us) / u64::from(frame_diff);
                if (2_000..=100_000).contains(&per_frame_us) {
                    let sample = per_frame_us as f32 / 1_000_000.0;
                    self.observed_frame_period_s = Some(match self.observed_frame_period_s {
                        Some(prev) => prev * 0.75 + sample * 0.25,
                        None => sample,
                    });
                }
            }
        }
        self.last_tag_at = Some((tag.frame, now_us));
        self.newest = Some(tag.frame);
        let idle = |last: Option<u64>| {
            last.is_none_or(|at| now_us.saturating_sub(at) >= REBASE_IDLE.as_micros() as u64)
        };
        if idle(self.last_mouse_us) {
            self.mouse_offset = (
                self.mouse.0.wrapping_sub(tag.mouse_x),
                self.mouse.1.wrapping_sub(tag.mouse_y),
            );
        }
        if idle(self.last_controller_us) {
            self.seq_offset = self.controller_seq.wrapping_sub(tag.controller_seq);
        }
    }

    /// The tag of `frame`: its own, or extrapolated from the two before it within
    /// [`MAX_EXTRAPOLATION`] frames (mouse sums continue at their last rate without overshooting
    /// what the client sent in the same direction; the stick reflection time advances by the
    /// missing frames' period). The flag says whether it was extrapolated.
    fn tag(&self, frame: u32) -> Option<(Tag, bool)> {
        let slot = |f: u32| self.tags[f as usize % TAG_SLOTS].filter(|t| t.frame == f);
        if let Some(tag) = slot(frame) {
            return Some((tag, false));
        }
        let previous = |before: u32, within: u32| {
            (1..=within).find_map(|back| slot(before.wrapping_sub(back)))
        };
        let a = previous(frame, MAX_EXTRAPOLATION)?;
        let ahead_frames = frame.wrapping_sub(a.frame);
        let period_s = self.frame_period_s();
        let advance_us = (f64::from(ahead_frames) * f64::from(period_s) * 1e6).round() as u64;
        let controller_held_us = if a.controller_seq != 0 && a.controller_held_us != HELD_NONE {
            a.controller_held_us
                .saturating_add(advance_us.min(u64::from(HELD_NONE - 1)) as u32)
                .min(HELD_NONE - 1)
        } else {
            a.controller_held_us
        };
        let remaining_x = i64::from(
            self.mouse
                .0
                .wrapping_sub(self.mouse_offset.0)
                .wrapping_sub(a.mouse_x),
        );
        let remaining_y = i64::from(
            self.mouse
                .1
                .wrapping_sub(self.mouse_offset.1)
                .wrapping_sub(a.mouse_y),
        );
        let Some(b) = previous(a.frame, MAX_EXTRAPOLATION) else {
            // Only one prior tag exists: estimate the mouse counts reflected between `a.frame`
            // and `frame` from the host's measured camera angular velocity (`omega_mrad_s`) when
            // available so a single dropped tag doesn't stall or jump.
            let mut extrapolated = Tag {
                frame,
                controller_held_us,
                ..a
            };
            if let Some(model) = self.model.filter(|m| m.mouse_locked) {
                let focal = model.lens().unwrap_or(f32::from(model.picture_width) * 0.5);
                if let Some(rate_px_s) = self.v2.omega_px_per_sec(frame, focal) {
                    let dt = ahead_frames as f32 * period_s;
                    if model.mouse_gain[0].abs() > 1e-3 {
                        let dx = (rate_px_s[0] * dt / model.mouse_gain[0]).round() as i64;
                        extrapolated.mouse_x = a
                            .mouse_x
                            .wrapping_add(clamp_extrapolated_delta(dx, remaining_x));
                    }
                    if model.mouse_gain[1].abs() > 1e-3 {
                        let dy = (rate_px_s[1] * dt / model.mouse_gain[1]).round() as i64;
                        extrapolated.mouse_y = a
                            .mouse_y
                            .wrapping_add(clamp_extrapolated_delta(dy, remaining_y));
                    }
                }
            }
            return Some((extrapolated, true));
        };
        let ahead = i64::from(ahead_frames);
        let span = i64::from(a.frame.wrapping_sub(b.frame));
        let step = |a: i32, b: i32, remaining: i64| {
            let rate = i64::from(a.wrapping_sub(b));
            let delta = rate * ahead / span;
            a.wrapping_add(clamp_extrapolated_delta(delta, remaining))
        };
        Some((
            Tag {
                frame,
                mouse_x: step(a.mouse_x, b.mouse_x, remaining_x),
                mouse_y: step(a.mouse_y, b.mouse_y, remaining_y),
                controller_held_us,
                ..a
            },
            true,
        ))
    }

    /// Integral of the game's stick curve over the input the tag does not reflect, in seconds
    /// of full deflection, and the deflection still held at scanout.
    fn stick_unreflected(&self, tag: &Tag, model: &Model, now_us: u64) -> ([f32; 2], [f32; 2]) {
        let window = MAX_STICK_WINDOW.as_micros() as u64;
        let earliest = now_us.saturating_sub(window);
        let host_seq = tag.controller_seq.wrapping_add(self.seq_offset);
        let Some(newest) = self.stick.back() else {
            return Default::default();
        };
        // The host counted a packet the client has not sent: the counts disagree until the
        // next rebase.
        if host_seq != newest.seq && after(host_seq, newest.seq) {
            return Default::default();
        }
        let start = if tag.controller_held_us == HELD_NONE || tag.controller_seq == 0 {
            earliest
        } else {
            match self.stick_sample(host_seq) {
                Some(sample) => sample.at_us + u64::from(tag.controller_held_us),
                None => earliest,
            }
        }
        .clamp(earliest, now_us);
        // What came before the newest sample at or before `start` was no longer held by then:
        // the sum starts there, from the newest end, and adds up in the same order as ever.
        let first = self
            .stick
            .iter()
            .rposition(|s| s.at_us <= start)
            .unwrap_or(0);
        let mut sum = [0.0f32; 2];
        let mut held_curve = [0.0; 2];
        for (i, sample) in self.stick.iter().enumerate().skip(first) {
            let end = self
                .stick
                .get(i + 1)
                .map_or(now_us, |next| next.at_us)
                .min(now_us);
            let from = sample.at_us.max(start);
            if end <= from {
                continue;
            }
            let held = (end - from) as f32 / 1_000_000.0;
            let curve = stick_curve(
                sample.stick.0,
                sample.stick.1,
                model.stick_deadzone,
                model.stick_exponent,
            );
            sum[0] += curve[0] * held;
            sum[1] += curve[1] * held;
            if sample.seq == newest.seq && sample.at_us >= earliest {
                held_curve = curve;
            }
        }
        (sum, held_curve)
    }

    /// The sample of the tracked pad's packet `seq`, if still kept. The history holds
    /// consecutive packet numbers, newest last, so it is found by its distance from the newest.
    fn stick_sample(&self, seq: u32) -> Option<&StickSample> {
        let back = self.stick.back()?.seq.wrapping_sub(seq) as usize;
        let index = self.stick.len().checked_sub(back.checked_add(1)?)?;
        self.stick.get(index).filter(|sample| sample.seq == seq)
    }

    fn update_weight(&mut self, locked: bool, now_us: u64) {
        let target = if locked { 1.0 } else { 0.0 };
        let elapsed = self.weight_at_us.map_or(0, |at| now_us.saturating_sub(at));
        self.weight_at_us = Some(now_us.max(self.weight_at_us.unwrap_or(0)));
        let step = elapsed as f32 / FADE.as_micros() as f32;
        self.weight = if self.weight < target {
            (self.weight + step).min(target)
        } else {
            (self.weight - step).max(target)
        };
    }

    /// The shift for a picture being drawn: counted in the statistics.
    pub fn warp(&mut self, frame: u32, now_us: u64) -> Warp {
        self.shift(frame, now_us, true, Scanout::default())
    }

    /// The shift a picture would get now, for deciding whether to draw it again: still advances
    /// the fade weight to `now_us`, while excluded from the drawn statistics.
    pub fn peek(&mut self, frame: u32, now_us: u64) -> Warp {
        self.shift(frame, now_us, false, Scanout::default())
    }

    fn shift(&mut self, frame: u32, now_us: u64, drawn: bool, scanout: Scanout) -> Warp {
        // Keep confidence envelopes advancing even while unlocked or untagged so status stays
        // accurate and locking while gated never flashes a 100%-confidence warp frame.
        let confidence = self.v2.confidence(now_us);
        let pitch_confidence = self.v2.pitch_confidence(now_us);
        // The gyro alone locks a stream too: a player who aims by it may not touch the mouse.
        let gyro = self.v2.gyro_locked() && self.model.is_some();
        let locked = gyro || self.model.is_some_and(|m| m.locked());
        self.update_weight(locked, now_us);
        let model = if locked { self.model } else { self.fading };
        let Some(model) = model.filter(|_| self.weight > 0.0) else {
            if self.weight <= 0.0 {
                self.v2.clear_fading();
            }
            if drawn {
                self.turn = None;
                self.record([0.0; 2], now_us);
            }
            return Warp::default();
        };
        let (shift, rate) = if let Some((tag, extrapolated)) = self.tag(frame) {
            if drawn {
                self.extrapolated += u64::from(extrapolated);
                self.warped += 1;
            }
            let (shift, rate) =
                self.turn_for_tag(frame, now_us, tag, self.gains_at(model, now_us), locked);
            (Some(shift), (!extrapolated).then_some(rate))
        } else {
            if drawn {
                self.untagged += 1;
            }
            if self.turn.is_none() {
                if drawn {
                    self.record([0.0; 2], now_us);
                }
                return Warp::default();
            }
            (None, None)
        };
        let turn = TaggedTurn::next(self.turn, frame, now_us, shift);
        if drawn {
            self.turn = Some(turn);
        }
        let yaw = self.weight * confidence;
        let scale = [yaw, yaw * pitch_confidence];
        let shift = [turn.shift[0] * scale[0], turn.shift[1] * scale[1]];
        // Under a lens the picture turns in 3D via exact 2-DOF rotational homography
        // `R_x(pitch) * R_y(-yaw)` (zero in-plane roll until host roll calibration exists).
        let (pixels, mut lens, mut cross) = match model.lens() {
            Some(focal) => lens_homography(
                shift,
                0.0,
                focal,
                (model.picture_width, model.picture_height),
            ),
            None => (shift, FLAT, [0.0, 0.0]),
        };
        let active =
            pixels.iter().any(|s| s.abs() >= 0.01) || cross.iter().any(|c| c.abs() >= 1e-4);
        if active
            && locked
            && let Some(rate) = rate
        {
            scanout.apply(&model, rate, shift, scale, &mut lens, &mut cross);
        }
        let row = self.v2.row_with_cross(frame, cross);
        let pixels = if active { pixels } else { [0.0; 2] };
        if drawn {
            self.record(pixels, now_us);
        }
        Warp {
            pixels,
            uv: if active {
                [
                    pixels[0] / f32::from(model.picture_width.max(1)),
                    pixels[1] / f32::from(model.picture_height.max(1)),
                ]
            } else {
                [0.0; 2]
            },
            lens: if active { lens } else { FLAT },
            active,
            armed: true,
            mask_generation: self.mask_generation.filter(|_| active),
            v2: if active { row } else { DEFAULT_ROW },
        }
    }

    fn turn_for_tag(
        &self,
        frame: u32,
        now_us: u64,
        tag: Tag,
        model: Model,
        locked: bool,
    ) -> ([f32; 2], [f32; 2]) {
        let mut shift = [0.0f32; 2];
        if model.mouse_locked {
            let x = i64::from(
                self.mouse
                    .0
                    .wrapping_sub(tag.mouse_x)
                    .wrapping_sub(self.mouse_offset.0),
            );
            let y = i64::from(
                self.mouse
                    .1
                    .wrapping_sub(tag.mouse_y)
                    .wrapping_sub(self.mouse_offset.1),
            );
            if x.abs() < MOUSE_SANITY && y.abs() < MOUSE_SANITY {
                shift[0] += model.mouse_gain[0] * x as f32;
                shift[1] += model.mouse_gain[1] * y as f32;
            }
        }
        // A mouse sends distances, not a held turn. Never extend a flick past the counts sent.
        let mut rate = [0.0; 2];
        if model.stick_locked && self.controller.is_some() {
            let (seconds, held) = self.stick_unreflected(&tag, &model, now_us);
            shift[0] += model.stick_gain[0] * seconds[0];
            shift[1] += model.stick_gain[1] * seconds[1];
            rate = [model.stick_gain[0] * held[0], model.stick_gain[1] * held[1]];
        }
        let frame_period_us = (f64::from(self.frame_period_s()) * 1e6).round() as u64;
        let (turn, gyro_rate) = self
            .v2
            .gyro_shift_fading(frame, now_us, frame_period_us, !locked);
        for axis in 0..2 {
            shift[axis] =
                (shift[axis] + turn[axis]).clamp(-model.max_offset[axis], model.max_offset[axis]);
            rate[axis] += gyro_rate[axis];
        }
        (shift, rate)
    }

    fn record(&mut self, shift: [f32; 2], now_us: u64) {
        self.last = shift;
        let length = (shift[0] * shift[0] + shift[1] * shift[1]).sqrt();
        while self
            .peaks
            .front()
            .is_some_and(|(at, _)| now_us.saturating_sub(*at) > 1_000_000)
        {
            self.peaks.pop_front();
        }
        if length > 0.0 {
            self.peaks.push_back((now_us, length));
            if self.peaks.len() > 2048 {
                self.peaks.pop_front();
            }
        }
    }

    pub fn status(&self, now_us: u64) -> Status {
        let peak = self
            .peaks
            .iter()
            .filter(|(at, _)| now_us.saturating_sub(*at) <= 1_000_000)
            .map(|(_, length)| *length)
            .fold(0.0, f32::max);
        Status {
            model: self.model,
            pixels: self.last,
            peak,
            warped: self.warped,
            extrapolated: self.extrapolated,
            untagged: self.untagged,
            mask_cells: self.mask_cells,
            v2: self.v2.status(),
            warps: true,
            cover: None,
        }
    }
}

#[cfg(test)]
mod tests;
