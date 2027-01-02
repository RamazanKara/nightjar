//! The mouse mode's decisions that need no SDL: which cursor request the stream sends the PC
//! (`0x5540`), automatic mouse mode's mapping between the window and the PC's normalized cursor
//! (`0x5542`) both ways, the motion queued at the switch to relative input, and the overlay's
//! Mouse line. The state machine itself is `nightjar_policy::cursor_mode`, shared with Android;
//! the SDL calls that act on these are in `automatic_mouse.rs`
//! (docs/designs/30-automatic-mouse-mode.md §5.1).

use std::collections::VecDeque;
use std::sync::Mutex;

use super::overlay::Wording;
use crate::strings::en;

use nightjar_policy::cursor_mode::{AutomaticMouse, Decision, HostState, Mode, Source};
use rubylight_protocol::cursor_shape::{CursorPosition, CursorState};

/// How the stream asks the PC for its cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CursorMode {
    /// The PC keeps its cursor in the video.
    Off,
    /// Desktop pointer (absolute) mode: SDL draws the OS cursor.
    OsCursor,
    /// Captured mouse (relative) mode: SDL hides the OS cursor for aiming, and Nightjar draws
    /// the host cursor (`0x5541`) at its synced position (`0x5542`) as an overlay sprite.
    OverlaySprite,
    /// The PC keeps its cursor in the video and says where it is (`0x5542`): all a host without
    /// shapes offers. Nothing is drawn here. The Siri Remote's click needs it.
    PositionOnly,
    /// Automatic mouse mode: shapes, positions and the cursor's state in both of its modes, asked
    /// once for the stream, so switching sends nothing; the OS cursor in absolute input and the
    /// sprite in relative input are this device's choice.
    Automatic,
}

/// What the cursor request depends on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CursorAsk {
    /// The stream has the mouse and keyboard.
    pub captured: bool,
    /// Desktop pointer (absolute input), outside automatic mode.
    pub absolute: bool,
    /// The Local cursor setting.
    pub setting: bool,
    /// The PC sends cursor shapes on this stream (`0x5540` in its DESCRIBE).
    pub host_shapes: bool,
    /// The PC sends cursor positions on this stream (`0x5542`).
    pub host_position: bool,
    /// SDL's cursor reaches the display (not KMS straight to a display without one).
    pub sdl_cursor_shows: bool,
    /// The system draws no pointer (Apple TV): the sprite is this device's cursor in absolute
    /// input too. Not the same as `sdl_cursor_shows` off, which ends automatic mouse mode.
    pub overlay_only: bool,
    /// The pictures go straight to a display plane, past the sprite's drawing.
    pub kms_engaged: bool,
    /// Automatic mouse mode is the setting and the PC reports its cursor's state
    /// (`Feature::AutomaticMouse`).
    pub automatic: bool,
}

/// How to ask the host for cursor shapes (Local cursor): in automatic mouse mode its own request
/// while this device can draw both of its cursors; otherwise an OS cursor in Desktop pointer mode
/// (when SDL's cursor can reach the display), or an overlay sprite in Captured mouse mode when the
/// host also streams cursor positions (`0x5542`) and KMS direct scanout is not bypassing the
/// renderer. Where the system draws no pointer, the sprite serves Desktop pointer mode too, on the
/// same terms. Otherwise the host keeps the cursor in the video; where the system draws no pointer,
/// one that has positions without shapes is asked for those.
pub(super) fn cursor_mode_asked(ask: CursorAsk) -> CursorMode {
    if !ask.captured || !ask.setting {
        return CursorMode::Off;
    }
    if !ask.host_shapes {
        return if ask.overlay_only && ask.host_position {
            CursorMode::PositionOnly
        } else {
            CursorMode::Off
        };
    }
    if automatic_blocked(ask).is_none() {
        return CursorMode::Automatic;
    }
    if ask.absolute && !ask.overlay_only {
        if ask.sdl_cursor_shows {
            CursorMode::OsCursor
        } else {
            CursorMode::Off
        }
    } else if ask.host_position && !ask.kms_engaged {
        CursorMode::OverlaySprite
    } else {
        CursorMode::Off
    }
}

/// Whether the PC goes on leaving its cursor out of the video although the stream gave up the
/// mouse: a menu has it for now, and this device's own pointer over that menu would be a second
/// one beside the PC's. `left_out`: the PC leaves it out so far. Where the system shows no pointer
/// the PC's cursor goes back into the video, as it does for every other release.
pub(super) fn keeps_cursor_out(ask: CursorAsk, left_out: bool, menu_has_mouse: bool) -> bool {
    left_out
        && menu_has_mouse
        && !ask.captured
        && ask.setting
        && ask.sdl_cursor_shows
        && !ask.overlay_only
}

/// Why automatic mouse mode does not run, while its setting is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blocked {
    /// The PC cannot report its cursor's state.
    Pc,
    /// The Local cursor setting is off.
    LocalCursorOff,
    /// The pictures go straight to the display, where neither cursor is drawn.
    DirectScanout,
}

/// What keeps automatic mouse mode from running (capture aside), or None.
pub(super) fn automatic_blocked(ask: CursorAsk) -> Option<Blocked> {
    if !ask.automatic || !ask.host_shapes || !ask.host_position {
        Some(Blocked::Pc)
    } else if !ask.setting {
        Some(Blocked::LocalCursorOff)
    } else if ask.kms_engaged || !ask.sdl_cursor_shows {
        Some(Blocked::DirectScanout)
    } else {
        None
    }
}

/// Whether the pointer is the desktop's, and no game's. `held` is what the PC says of its cursor;
/// touch alone never switches the input, so `absolute` may lag behind it. A Mac says nothing and
/// takes only relative input in Automatic (`mac`): its pointer counts as free.
pub(super) fn pointer_is_free(absolute: bool, held: Option<bool>, mac: bool) -> bool {
    match held {
        Some(held) => absolute && !held,
        None => absolute || mac,
    }
}

/// The host's cursor state from `0x5542` version 2, as the policy reads it.
pub(super) fn host_state(state: &CursorState) -> HostState {
    HostState {
        visible: state.visible,
        composited: state.composited,
        x_norm: state.x_norm,
        y_norm: state.y_norm,
        clip: state.clip,
    }
}

/// An absolute position as sent (`send_mouse_position`'s point and reference size), normalized
/// as `0x5542` normalizes the host's: across `extent - 1`, `0..=65535`.
pub(super) fn sent_norm(sent: (i16, i16, i16, i16)) -> (u16, u16) {
    let (x, y, w, h) = sent;
    (
        CursorPosition::normalize(i32::from(x), u32::try_from(w).unwrap_or(0)),
        CursorPosition::normalize(i32::from(y), u32::try_from(h).unwrap_or(0)),
    )
}

/// Where the picture is in the window, for mapping the pointer to the PC's positions and back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PointerMap {
    /// The picture's rectangle in render pixels, `(x, y, w, h)` (`present::viewport`).
    pub rect: (f32, f32, f32, f32),
    #[cfg(any(target_os = "ios", test))]
    pub flipped: bool,
    /// Render pixels per window unit (`SDL_GetWindowPixelDensity`).
    pub density: f32,
    /// The window's size in window units, which mouse positions are in.
    pub window: (f32, f32),
    /// The stream's picture in pixels, which `0x5542` normalizes across.
    pub picture: (u32, u32),
}

impl PointerMap {
    fn size(&self) -> (f32, f32) {
        (self.rect.2.max(1.0), self.rect.3.max(1.0))
    }

    fn density(&self) -> f32 {
        if self.density.is_finite() {
            self.density.max(0.01)
        } else {
            1.0
        }
    }

    /// The absolute position for the window point `(x, y)`: the point in the picture's displayed
    /// rectangle, clamped into it, and that rectangle's size, at most 32767 each
    /// (`send_mouse_position`'s point and reference size).
    pub fn reference(&self, x: f32, y: f32) -> (i16, i16, i16, i16) {
        let density = self.density();
        let (px, py) = (x * density - self.rect.0, y * density - self.rect.1);
        let (rw, rh) = self.size();
        let cx = px.clamp(0.0, rw - 1.0);
        let cy = py.clamp(0.0, rh - 1.0);
        #[cfg(any(target_os = "ios", test))]
        let (cx, cy) = if self.flipped {
            (rw - 1.0 - cx, rh - 1.0 - cy)
        } else {
            (cx, cy)
        };
        let (sw, sh) = (rw.min(32767.0), rh.min(32767.0));
        (
            (cx * sw / rw) as i16,
            (cy * sh / rh) as i16,
            sw as i16,
            sh as i16,
        )
    }

    /// The local pointer at window point `(x, y)` normalized like the PC's, while it is over the
    /// picture: not over its bars, nor past the window's edge.
    pub fn local(&self, x: f32, y: f32) -> Option<(u16, u16)> {
        let density = self.density();
        let (px, py) = (x * density - self.rect.0, y * density - self.rect.1);
        let over_picture = px >= 0.0 && py >= 0.0 && px < self.rect.2 && py < self.rect.3;
        let in_window = x >= 0.0 && y >= 0.0 && x < self.window.0 && y < self.window.1;
        (over_picture && in_window).then(|| sent_norm(self.reference(x, y)))
    }

    /// The part of the window the picture shows in, whole window units, inclusive:
    /// `(left, top, right, bottom)`.
    fn visible(&self) -> (f32, f32, f32, f32) {
        let density = self.density();
        let (rw, rh) = self.size();
        let edge = |start: f32, size: f32, window: f32| {
            let first = (start / density).max(0.0).ceil();
            let last = (((start + size) / density).min(window).floor() - 1.0).max(first);
            (first, last)
        };
        let (left, right) = edge(self.rect.0, rw, self.window.0.max(1.0));
        let (top, bottom) = edge(self.rect.1, rh, self.window.1.max(1.0));
        (left, top, right, bottom)
    }

    /// The window point (unrounded) where a normalized position of the picture is shown.
    fn unrounded(&self, norm: (u16, u16)) -> (f32, f32) {
        let density = self.density();
        let (rw, rh) = self.size();
        #[cfg(any(target_os = "ios", test))]
        let norm = if self.flipped {
            (!norm.0, !norm.1)
        } else {
            norm
        };
        let fraction = |n: u16| f32::from(n) / f32::from(u16::MAX);
        (
            (self.rect.0 + fraction(norm.0) * (rw - 1.0)) / density,
            (self.rect.1 + fraction(norm.1) * (rh - 1.0)) / density,
        )
    }

    /// Where to put the local pointer for a normalized position of the PC's: the window point it
    /// is shown at, in whole window units inside the visible picture.
    pub fn window_point(&self, norm: (u16, u16)) -> (f32, f32) {
        let (x, y) = self.unrounded(norm);
        let (left, top, right, bottom) = self.visible();
        (x.round().clamp(left, right), y.round().clamp(top, bottom))
    }

    /// Where a stick puts the local pointer for a normalized position: like [`Self::window_point`],
    /// but in whole render pixels, so a slow stick moves it as finely as the display shows.
    pub fn stick_point(&self, norm: (u16, u16)) -> (f32, f32) {
        let density = self.density();
        let (x, y) = self.unrounded(norm);
        let (left, top, right, bottom) = self.visible();
        // The last render pixel of the last whole window unit.
        let last = |unit: f32| unit + (1.0 - 1.0 / density).max(0.0);
        let pixel = |at: f32| (at * density).round() / density;
        (
            pixel(x).clamp(left, last(right)),
            pixel(y).clamp(top, last(bottom)),
        )
    }

    /// The local pointer at window point `(x, y)` normalized like the PC's, moved into the picture
    /// where it is over its bars.
    pub fn nearest(&self, x: f32, y: f32) -> (u16, u16) {
        sent_norm(self.reference(x, y))
    }

    /// The PC's clip (normalized, inclusive) as a window rectangle `(x, y, w, h)` in whole window
    /// units, kept inside the visible picture.
    pub fn confinement(&self, clip: [u16; 4]) -> (i32, i32, i32, i32) {
        #[cfg(any(target_os = "ios", test))]
        let clip = if self.flipped {
            [clip[2], clip[3], clip[0], clip[1]]
        } else {
            clip
        };
        let [left, top, right, bottom] = clip;
        let (min_x, min_y, max_x, max_y) = self.visible();
        let (x0, y0) = self.unrounded((left, top));
        let (x1, y1) = self.unrounded((right, bottom));
        let x0 = x0.round().clamp(min_x, max_x);
        let y0 = y0.round().clamp(min_y, max_y);
        let x1 = x1.round().clamp(x0, max_x);
        let y1 = y1.round().clamp(y0, max_y);
        (
            x0 as i32,
            y0 as i32,
            (x1 - x0) as i32 + 1,
            (y1 - y0) as i32 + 1,
        )
    }

    /// Computes the effective window mouse confinement rectangle `(x, y, w, h)` in window units.
    ///
    /// Automatic mouse mode's host-requested clip takes precedence when present; otherwise an
    /// active `pointer_region_lock` confines the cursor to the full visible video area. Returns
    /// `None` whenever absolute stream input is inactive (unfocused, Control Center open, input
    /// released, or relative Captured mode).
    pub(super) fn effective_confinement(
        &self,
        active_absolute: bool,
        auto_clip: Option<[u16; 4]>,
        pointer_region_lock: bool,
    ) -> Option<(i32, i32, i32, i32)> {
        if !active_absolute {
            return None;
        }
        if let Some(clip) = auto_clip {
            return Some(self.confinement(clip));
        }
        pointer_region_lock.then(|| self.confinement([0, 0, u16::MAX, u16::MAX]))
    }

    /// The picture's pixels per window unit, for the echo tolerance.
    pub fn stream_pixels_per_unit(&self) -> f64 {
        let (rw, _) = self.size();
        f64::from(self.picture.0) * f64::from(self.density()) / f64::from(rw)
    }
}

/// Keep the SDL window ID, never a borrowed window pointer. Synthetic
/// releases can run without the window argument of a physical button-up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CameraPress {
    pub window: u32,
    pub origin: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CameraDrag {
    Idle,
    Pressed(CameraPress),
    Captured(CameraPress),
}

/// Automatic mouse mode for one stream: the shared state machine and what the desktop keeps
/// around it.
pub(super) struct AutoMouse {
    pub policy: AutomaticMouse,
    /// The physical right press in window units. A click alone never captures or warps.
    pub camera: CameraDrag,
    /// The picture the policy normalizes across, as last told.
    pub picture: (u32, u32),
    /// States from the PC not applied yet: `Streaming::follow_mouse` applies them, in order, with
    /// the window at hand, once a pass right after the notices.
    pub pending: Vec<CursorState>,
    /// The confinement set on the window, `(x, y, w, h)` in window units; None for none.
    pub confined: Option<(i32, i32, i32, i32)>,
    /// What kept the automatic request off when it was last asked, for the overlay.
    pub blocked: Option<Blocked>,
    /// The mode input stays in until the PC's next first state, after the player released the
    /// mouse ([`resume_mode`]); None falls back to Captured.
    pub resume: Option<Mode>,
    /// Motion that was queued behind a click or wheel turn when relative input started, with
    /// that click's timestamp: it goes once the click has ([`Self::motion_after_click`]).
    pub after_clicks: VecDeque<(u64, (f32, f32))>,
}

/// States held for one pass at most; more means the loop is not applying them.
const PENDING_STATES: usize = 256;

impl AutoMouse {
    pub fn new(picture: (u32, u32), lock: Option<Mode>) -> Self {
        let mut policy = AutomaticMouse::new(picture);
        policy.restore_lock(lock);
        Self {
            policy,
            camera: CameraDrag::Idle,
            picture,
            pending: Vec::new(),
            confined: None,
            blocked: None,
            resume: None,
            after_clicks: VecDeque::new(),
        }
    }

    /// Only a new physical press in unlocked desktop pointer mode can start a drag.
    pub fn press_right(&mut self, press: CameraPress) {
        if self.policy.locked().is_none() && self.policy.decision().mode == Mode::Absolute {
            self.camera = CameraDrag::Pressed(press);
        }
    }

    /// Only the first non-zero motion starts capture. SDL keeps later events
    /// in order, even when it refuses the switch.
    pub fn start_drag(
        &mut self,
        now: u64,
        delta: (f32, f32),
        capture: impl FnOnce() -> bool,
    ) -> Option<(f32, f32)> {
        let CameraDrag::Pressed(press) = self.camera else {
            return None;
        };
        if self.policy.awaiting_relative(now) {
            // The game took the mouse itself. Let its usual switch handle the motion.
            self.camera = CameraDrag::Idle;
            return None;
        }
        if delta == (0.0, 0.0) {
            return None;
        }
        self.camera = CameraDrag::Idle;
        if !capture() {
            return None;
        }
        self.camera = CameraDrag::Captured(press);
        self.policy.camera_drag(now, true);
        Some(delta)
    }

    /// Fullscreen, the menu and other synthetic releases end a camera
    /// gesture exactly once, including a press that has not moved yet.
    pub fn release_buttons(&mut self, now: u64) -> Option<CameraPress> {
        self.policy.set_buttons_held(now, false);
        self.finish_drag(now)
    }

    /// Reapplying capture to the same focused window keeps the drag. Opening
    /// the menu or leaving the window frees it even without a button-up event.
    pub fn capture_changed(
        &mut self,
        now: u64,
        captured: bool,
        focused: bool,
        menu: bool,
    ) -> Option<CameraPress> {
        if captured && focused && !menu {
            return None;
        }
        self.finish_drag(now)
    }

    /// Release, a manual lock or an interruption ends the gesture. A game that has
    /// since taken the mouse keeps it, as does a manual Captured lock.
    pub fn finish_drag(&mut self, now: u64) -> Option<CameraPress> {
        let previous = std::mem::replace(&mut self.camera, CameraDrag::Idle);
        if let CameraDrag::Captured(press) = previous
            && self.policy.camera_drag(now, false).mode == Mode::Absolute
        {
            return Some(press);
        }
        None
    }

    /// A state from the PC, applied with the window in the next pass.
    pub fn heard(&mut self, state: CursorState) {
        if self.pending.len() == PENDING_STATES {
            self.pending.remove(0);
        }
        self.pending.push(state);
    }

    /// The motion to send once the click or wheel turn stamped `at` has gone: what was queued
    /// behind it, and behind any click before it, when relative input started.
    pub fn motion_after_click(&mut self, at: u64) -> Option<(f32, f32)> {
        let mut sum = None;
        while self
            .after_clicks
            .front()
            .is_some_and(|&(click, _)| click <= at)
        {
            let (_, (dx, dy)) = self.after_clicks.pop_front().expect("checked above");
            let total = sum.get_or_insert((0.0, 0.0));
            total.0 += dx;
            total.1 += dy;
        }
        sum
    }
}

/// Whether any mouse button is held on the PC: tracked on the main loop (`mouse_down_non_empty`)
/// or already pressed by the direct-input filter (`filter_button_down`) while its SDL event is
/// still queued behind an older release.
pub(super) fn buttons_held(mouse_down_non_empty: bool, filter_button_down: bool) -> bool {
    mouse_down_non_empty || filter_button_down
}

/// A queued event as the switch to relative input sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Queued {
    /// Mouse motion that goes to the PC, in window units.
    Motion(f32, f32),
    /// A click or wheel turn, by its timestamp: no motion queued behind it may pass it.
    Click(u64),
    /// A focus-loss, minimize, hide or close barrier: recovery stops here so movement after
    /// focus left the stream never reaches the host ahead of input release.
    Barrier,
    /// Anything else.
    Other,
}

/// The motion queued at the switch to relative input, which relative mode flushes as it starts,
/// split at the clicks and wheel turns between it.
#[derive(Debug, Default, PartialEq)]
pub(super) struct QueuedMotion {
    /// The motion ahead of the first click: it goes with the switch.
    pub first: (f32, f32),
    /// Each click's timestamp with the motion queued after it, up to the next click.
    pub after_clicks: Vec<(u64, (f32, f32))>,
}

/// Splits queued motion at each click or wheel turn, so motion queued behind one goes after it
/// rather than with the switch, ahead of it.
pub(super) fn split_queued_motion(queued: impl IntoIterator<Item = Queued>) -> QueuedMotion {
    let mut split = QueuedMotion::default();
    for event in queued {
        match event {
            Queued::Motion(dx, dy) => {
                let part = match split.after_clicks.last_mut() {
                    Some((_, part)) => part,
                    None => &mut split.first,
                };
                part.0 += dx;
                part.1 += dy;
            }
            Queued::Click(at) => split.after_clicks.push((at, (0.0, 0.0))),
            Queued::Barrier => break,
            Queued::Other => {}
        }
    }
    // A click with no motion behind it holds nothing back.
    split.after_clicks.retain(|&(_, part)| part != (0.0, 0.0));
    split
}

/// The mode automatic mouse mode puts input in: its decision, or before the PC's first state
/// (and while input is released) the mode the player locked with the mouse mode hotkey, which
/// takes effect at once and holds when the state comes; else the mode it had when the player
/// released the mouse (`resume`); Fallback (Captured) without either.
pub(super) fn effective(
    decision: Decision,
    locked: Option<Mode>,
    resume: Option<Mode>,
) -> Decision {
    match (decision.mode, locked, resume) {
        (Mode::Fallback, Some(mode @ (Mode::Absolute | Mode::Relative)), _) => Decision {
            mode,
            source: Source::Locked,
            next_update_ms: None,
        },
        (Mode::Fallback, None, Some(mode @ (Mode::Absolute | Mode::Relative))) => Decision {
            mode,
            source: Source::Automatic,
            next_update_ms: None,
        },
        _ => decision,
    }
}

/// The mode input keeps once automatic mode's request goes off (`last`: its decision then). The
/// player releasing the mouse (focus lost, the capture chord, the menu) keeps the mode automatic
/// mode had chosen, so taking the mouse back neither starts relative input nor moves the
/// pointer: in desktop pointer, the PC's cursor comes to the pointer instead. Anything else (the
/// picture's path blocking it) falls back to Captured.
pub(super) fn resume_mode(released: bool, last: Mode) -> Option<Mode> {
    (released && last != Mode::Fallback).then_some(last)
}

/// What the overlay's Mouse line says, with the Automatic setting on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MouseLine {
    /// Automatic mode can run: its decision as [`effective`] reads it (Fallback until the PC's
    /// first state without a lock).
    Automatic(Decision),
    /// Automatic mode cannot run: Desktop pointer or Captured, and why.
    Plain { absolute: bool, why: Blocked },
}

impl MouseLine {
    /// Whether Statistics says it too, and not only Debug: the player locked a mode, or automatic mode
    /// cannot run. That it does what it always does is no news.
    pub(super) fn notable(self) -> bool {
        match self {
            MouseLine::Automatic(decision) => decision.source == Source::Locked,
            MouseLine::Plain { .. } => true,
        }
    }
}

/// The overlay's Mouse line for the screen or for a report.
pub(super) fn mouse_line(say: Wording, line: MouseLine) -> &'static str {
    say.word(match line {
        MouseLine::Automatic(Decision {
            mode: Mode::Fallback,
            ..
        }) => en("captured (waiting for the PC)"),
        MouseLine::Automatic(Decision {
            mode: Mode::Absolute,
            source: Source::Locked,
            ..
        }) => en("desktop pointer (locked)"),
        MouseLine::Automatic(Decision {
            mode: Mode::Relative,
            source: Source::Locked,
            ..
        }) => en("captured (locked)"),
        MouseLine::Automatic(Decision {
            mode: Mode::Absolute,
            ..
        }) => en("automatic, desktop pointer"),
        MouseLine::Automatic(Decision {
            mode: Mode::Relative,
            ..
        }) => en("automatic, captured"),
        MouseLine::Plain {
            absolute: false,
            why: Blocked::Pc,
        } => en("captured (this PC can't switch it)"),
        MouseLine::Plain {
            absolute: true,
            why: Blocked::Pc,
        } => en("desktop pointer (this PC can't switch it)"),
        MouseLine::Plain {
            absolute: false,
            why: Blocked::LocalCursorOff,
        } => en("captured (Local cursor is off)"),
        MouseLine::Plain {
            absolute: true,
            why: Blocked::LocalCursorOff,
        } => en("desktop pointer (Local cursor is off)"),
        MouseLine::Plain {
            absolute: false,
            why: Blocked::DirectScanout,
        } => en("captured (no cursor straight to the display)"),
        MouseLine::Plain {
            absolute: true,
            why: Blocked::DirectScanout,
        } => en("desktop pointer (no cursor straight to the display)"),
    })
}

/// The lock of a stream that reconnects on its own ("Recover interrupted streams"), for the
/// stream that takes over from it: `(host id, app id, lock)`.
static CARRIED_LOCK: Mutex<Option<(u64, i32, Mode)>> = Mutex::new(None);

/// Keeps `lock` for the automatic reconnect of the stream of `app` on `host`.
pub(super) fn carry_lock(host: u64, app: i32, lock: Option<Mode>) {
    *CARRIED_LOCK.lock().unwrap_or_else(|p| p.into_inner()) = lock.map(|mode| (host, app, mode));
}

/// The lock a stream starts with: the one carried for it when it is an automatic reconnect of
/// the same game. Every start takes the carried lock, so it never reaches another stream.
pub(super) fn take_carried_lock(host: u64, app: i32, reconnect: bool) -> Option<Mode> {
    let carried = CARRIED_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    carried
        .filter(|&(h, a, _)| reconnect && h == host && a == app)
        .map(|(_, _, mode)| mode)
}

#[cfg(test)]
mod tests;
