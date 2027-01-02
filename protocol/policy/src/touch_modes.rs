//! Mobile and touchscreen stream input modes, gestures, pinch-to-zoom, and stylus button mapping.
//! Pure state machine with no I/O or wall clock: callers pass monotonic milliseconds (`now_ms`)
//! and viewport dimensions, and emit the returned [`TouchAction`] values to the stream session.

use serde::{Deserialize, Serialize};

/// How single- and multi-finger screen touches map to host mouse or touch input.
/// The shape mirrors Android's `TouchMode` (`touch_mode` in `settings.toml`), but the
/// defaults intentionally diverge on desktop/iOS (pinch-to-zoom, the 3-/4-finger tap
/// actions and on-screen-controls opacity start elsewhere).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchMode {
    /// Relative swipe trackpad with pointer acceleration and flick momentum.
    #[default]
    Trackpad,
    /// Laptop-style touchpad: tap-to-click, tap-and-a-half drag, two-finger scroll/right-click.
    Touchpad,
    /// Direct absolute touch mouse emulation (tap to click, drag to move with button held).
    Direct,
    /// Relative trackpad driving a client-drawn display-refresh cursor synced with host shapes.
    LocalCursor,
    /// Forward raw multi-touch contacts directly to hosts that support native touch input.
    MultiTouch,
    /// Ignore screen touches for pointer input (useful with physical or on-screen controllers).
    Off,
}

impl TouchMode {
    pub const ALL: [Self; 6] = [
        Self::Trackpad,
        Self::Touchpad,
        Self::Direct,
        Self::LocalCursor,
        Self::MultiTouch,
        Self::Off,
    ];

    /// Cycles to the next mode in [`Self::ALL`].
    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

/// Action triggered by a 3-finger or 4-finger quick tap during a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FingerTapAction {
    #[default]
    None,
    ControlCenter,
    Keyboard,
    PcKeyboard,
    OnScreenControls,
    FloatingButton,
    RightClick,
    Escape,
}

impl FingerTapAction {
    pub const ALL: [Self; 8] = [
        Self::None,
        Self::ControlCenter,
        Self::Keyboard,
        Self::PcKeyboard,
        Self::OnScreenControls,
        Self::FloatingButton,
        Self::RightClick,
        Self::Escape,
    ];
}

/// Preferred screen orientation during a mobile stream (`stream_orientation` in `settings.toml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamOrientation {
    /// Landscape on phones; follows device orientation on tablets / iPads.
    #[default]
    Auto,
    Landscape,
    Portrait,
    Rotate,
    ReverseLandscape,
    LandscapeFlip,
}

impl StreamOrientation {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Landscape,
        Self::Portrait,
        Self::Rotate,
        Self::ReverseLandscape,
        Self::LandscapeFlip,
    ];
}

/// Mouse button identifiers emitted by [`TouchStateMachine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchMouseButton {
    Left,
    Right,
    Middle,
}

/// Concrete stream actions emitted by [`TouchStateMachine`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchAction {
    /// Relative mouse motion in logical pointer units.
    RelativeMouse { dx: f32, dy: f32 },
    /// Absolute mouse position normalized inside `[0.0, 1.0]` of the video frame.
    AbsoluteMouse { nx: f32, ny: f32 },
    /// Mouse button press or release.
    MouseButton {
        button: TouchMouseButton,
        pressed: bool,
    },
    /// Smooth mouse wheel scroll (positive `dy` scrolls up, positive `dx` scrolls right).
    Scroll { dx: f32, dy: f32 },
    /// Updated pinch-to-zoom scale (`1.0..=3.0`) and normalized pan offset.
    ZoomPan { scale: f32, pan_x: f32, pan_y: f32 },
    /// Multi-finger tap gesture fired.
    Gesture(FingerTapAction),
}

/// Configuration for [`TouchStateMachine`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchConfig {
    pub mode: TouchMode,
    /// Relative pointer sensitivity multiplier (`1.0` = default).
    pub sensitivity: f32,
    /// Allow 2-finger pinch to zoom and pan the video frame.
    pub pinch_to_zoom: bool,
    pub three_finger_tap: FingerTapAction,
    pub four_finger_tap: FingerTapAction,
    /// True when the connected host accepts native multi-touch contacts (`HostCapabilities`).
    pub host_supports_multi_touch: bool,
    /// Points one notch scrolls on the PC, for how far a flicked scroll runs on
    /// ([`WINDOWS_POINTS_PER_NOTCH`] where the PC does not say). None: it ends with the fingers,
    /// as in a game that holds the pointer and may switch weapons with the wheel.
    pub scroll_run_on: Option<f32>,
}

impl Default for TouchConfig {
    fn default() -> Self {
        Self {
            mode: TouchMode::Trackpad,
            sensitivity: 1.0,
            pinch_to_zoom: true,
            three_finger_tap: FingerTapAction::ControlCenter,
            four_finger_tap: FingerTapAction::Keyboard,
            host_supports_multi_touch: false,
            scroll_run_on: Some(WINDOWS_POINTS_PER_NOTCH),
        }
    }
}

/// Normalized rectangle of the video image inside the window (`[0.0, 1.0]` coordinates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoViewport {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Window size in logical points, used for tap-slop and scroll thresholds.
    pub window_w: f32,
    pub window_h: f32,
}

impl Default for VideoViewport {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            window_w: 1000.0,
            window_h: 600.0,
        }
    }
}

impl VideoViewport {
    /// Converts window-normalized `(wx, wy)` to video-normalized `(vx, vy)` clamped to `[0, 1]`.
    pub fn to_video_norm(self, wx: f32, wy: f32) -> (f32, f32) {
        let vx = if self.w > 1e-4 {
            ((wx - self.x) / self.w).clamp(0.0, 1.0)
        } else {
            wx.clamp(0.0, 1.0)
        };
        let vy = if self.h > 1e-4 {
            ((wy - self.y) / self.h).clamp(0.0, 1.0)
        } else {
            wy.clamp(0.0, 1.0)
        };
        (vx, vy)
    }

    fn delta_points(self, dx_norm: f32, dy_norm: f32) -> (f32, f32) {
        (
            dx_norm * self.window_w.max(1.0),
            dy_norm * self.window_h.max(1.0),
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct Finger {
    id: u64,
    start_x: f32,
    start_y: f32,
    x: f32,
    y: f32,
    down_ms: u64,
    max_dist_pt: f32,
}

const TAP_MAX_MS: u64 = 260;
const TAP_SLOP_PT: f32 = 18.0;
const MULTI_TAP_SLOP_PT: f32 = 28.0;
const HOLD_DRAG_MS: u64 = 650;
const DOUBLE_TAP_WINDOW_MS: u64 = 280;
const DOUBLE_TAP_SLOP_PT: f32 = 36.0;
const MIN_ZOOM: f32 = 1.0;
const MAX_ZOOM: f32 = 3.0;
const PINCH_START_DELTA_PT: f32 = 16.0;
const MOMENTUM_DECAY_PER_SEC: f32 = 8.0;
const MOMENTUM_STOP_SPEED: f32 = 0.04;
/// Maximum age of the latest pointer move on lift before flick momentum is treated as stale.
const FLICK_FRESHNESS_MS: u64 = 80;
/// Notches a two-finger scroll turns for one point of finger travel.
const SCROLL_NOTCHES_PER_PT: f32 = 0.04;
/// What a page in a browser on Windows scrolls for one notch.
pub const WINDOWS_POINTS_PER_NOTCH: f32 = 100.0;
/// What a list on iPhone and iPad keeps of its speed each millisecond
/// (`UIScrollView.DecelerationRate.normal`).
const LIST_KEPT_PER_MS: f32 = 0.998;
/// Shortest time a scroll's speed is measured over.
const SCROLL_SAMPLE_MS: u64 = 4;
/// Slowest scroll that runs on, in points of finger travel per ms.
const SCROLL_STOP_SPEED: f32 = 0.02;

/// Stateful mobile touch processor emitting [`TouchAction`] values for each finger event.
#[derive(Clone, Debug)]
pub struct TouchStateMachine {
    fingers: Vec<Finger>,
    peak_fingers: usize,
    gesture_start_ms: u64,
    gesture_moved: bool,
    // Tap-and-a-half drag in Touchpad mode.
    last_single_tap_ms: Option<u64>,
    last_single_tap_pos: (f32, f32),
    tap_drag_active: bool,
    // Finger id holding the left button via 650 ms hold-then-drag in Trackpad / LocalCursor.
    hold_drag_finger: Option<u64>,
    direct_button_held: bool,
    /// This gesture's first finger stopped a scroll that ran on, and presses nothing.
    stops_scroll: bool,
    // Two-finger scroll / pinch tracking.
    pinch_initial_dist_pt: Option<f32>,
    pinch_initial_scale: f32,
    pinch_engaged: bool,
    // Zoom / pan state.
    zoom_scale: f32,
    pan_x: f32,
    pan_y: f32,
    // LocalCursor normalized coordinates.
    local_cursor_x: f32,
    local_cursor_y: f32,
    // Trackpad/Touchpad flick momentum (points per ms).
    vel_x: f32,
    vel_y: f32,
    last_move_ms: u64,
    // Two-finger scroll's speed, and what it runs on with after a flick (points per ms).
    scroll_x: f32,
    scroll_y: f32,
    // Travel since `last_scroll_ms`: both fingers report on their own, often at the same time.
    scroll_travel: (f32, f32),
    last_scroll_ms: u64,
    // Pending delayed click releases.
    pending_release: Option<(TouchMouseButton, u64)>,
}

impl Default for TouchStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl TouchStateMachine {
    pub fn new() -> Self {
        Self {
            fingers: Vec::new(),
            peak_fingers: 0,
            gesture_start_ms: 0,
            gesture_moved: false,
            last_single_tap_ms: None,
            last_single_tap_pos: (0.0, 0.0),
            tap_drag_active: false,
            hold_drag_finger: None,
            direct_button_held: false,
            stops_scroll: false,
            pinch_initial_dist_pt: None,
            pinch_initial_scale: 1.0,
            pinch_engaged: false,
            zoom_scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            local_cursor_x: 0.5,
            local_cursor_y: 0.5,
            vel_x: 0.0,
            vel_y: 0.0,
            last_move_ms: 0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            scroll_travel: (0.0, 0.0),
            last_scroll_ms: 0,
            pending_release: None,
        }
    }

    /// Current effective touch mode after applying host multi-touch fallback.
    pub fn effective_mode(config: &TouchConfig) -> TouchMode {
        if config.mode == TouchMode::MultiTouch && !config.host_supports_multi_touch {
            TouchMode::Direct
        } else {
            config.mode
        }
    }

    /// True if raw native multi-touch contacts should be sent straight to the host.
    pub fn forwards_native_multi_touch(config: &TouchConfig) -> bool {
        Self::effective_mode(config) == TouchMode::MultiTouch
    }

    /// Current client-drawn cursor position in normalized `[0.0, 1.0]` video coordinates.
    pub fn local_cursor(&self) -> (f32, f32) {
        (self.local_cursor_x, self.local_cursor_y)
    }

    /// True while a 650 ms hold-then-drag is keeping the left button pressed.
    pub fn hold_drag_active(&self) -> bool {
        self.hold_drag_finger.is_some()
    }

    /// Current zoom scale (`1.0..=3.0`) and normalized pan offset.
    pub fn zoom_state(&self) -> (f32, f32, f32) {
        (self.zoom_scale, self.pan_x, self.pan_y)
    }

    /// Resets pinch zoom back to `1.0` and centers pan.
    pub fn reset_zoom(&mut self) -> TouchAction {
        self.zoom_scale = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        TouchAction::ZoomPan {
            scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }

    /// Releases any held buttons and clears active fingers (e.g. on background / menu open).
    pub fn reset_contacts(&mut self, out: &mut Vec<TouchAction>) {
        if self.tap_drag_active || self.hold_drag_finger.is_some() || self.direct_button_held {
            out.push(TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            });
        }
        if let Some((btn, _)) = self.pending_release.take() {
            out.push(TouchAction::MouseButton {
                button: btn,
                pressed: false,
            });
        }
        self.fingers.clear();
        self.peak_fingers = 0;
        self.gesture_moved = false;
        self.tap_drag_active = false;
        self.hold_drag_finger = None;
        self.last_single_tap_ms = None;
        self.last_single_tap_pos = (0.0, 0.0);
        self.direct_button_held = false;
        self.stops_scroll = false;
        self.pinch_initial_dist_pt = None;
        self.pinch_engaged = false;
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.stop_scroll();
    }

    /// Ends a scroll that runs on, and forgets its speed.
    pub fn stop_scroll(&mut self) {
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        self.scroll_travel = (0.0, 0.0);
        self.last_scroll_ms = 0;
    }

    /// Advances flick momentum and releases pending click pulses.
    pub fn tick(
        &mut self,
        now_ms: u64,
        dt_ms: u64,
        config: &TouchConfig,
        viewport: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        if let Some((btn, release_at)) = self.pending_release
            && now_ms >= release_at
        {
            self.pending_release = None;
            out.push(TouchAction::MouseButton {
                button: btn,
                pressed: false,
            });
        }

        let mode = Self::effective_mode(config);
        if self.hold_drag_finger.is_some()
            && !matches!(mode, TouchMode::Trackpad | TouchMode::LocalCursor)
        {
            self.hold_drag_finger = None;
            out.push(TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            });
        }

        if !self.fingers.is_empty() {
            if self.hold_drag_finger.is_none()
                && !self.stops_scroll
                && !self.gesture_moved
                && self.fingers.len() == 1
                && self.peak_fingers == 1
                && matches!(mode, TouchMode::Trackpad | TouchMode::LocalCursor)
                && now_ms.saturating_sub(self.fingers[0].down_ms) >= HOLD_DRAG_MS
            {
                self.hold_drag_finger = Some(self.fingers[0].id);
                self.vel_x = 0.0;
                self.vel_y = 0.0;
                out.push(TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: true,
                });
            }
            if now_ms.saturating_sub(self.last_move_ms) > FLICK_FRESHNESS_MS {
                self.vel_x = 0.0;
                self.vel_y = 0.0;
            }
            return;
        }
        if dt_ms == 0 {
            return;
        }
        self.tick_scroll(dt_ms, config, out);
        let speed = (self.vel_x * self.vel_x + self.vel_y * self.vel_y).sqrt();
        if speed < MOMENTUM_STOP_SPEED {
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            return;
        }
        if !matches!(
            mode,
            TouchMode::Trackpad | TouchMode::Touchpad | TouchMode::LocalCursor
        ) {
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            return;
        }
        let dt_s = (dt_ms as f32 / 1000.0).min(0.05);
        let dx = self.vel_x * (dt_ms as f32).min(50.0);
        let dy = self.vel_y * (dt_ms as f32).min(50.0);
        self.emit_pointer_delta(mode, dx, dy, viewport, out);
        let decay = (-MOMENTUM_DECAY_PER_SEC * dt_s).exp();
        self.vel_x *= decay;
        self.vel_y *= decay;
    }

    /// Follows the speed of a two-finger scroll, smoothed.
    fn track_scroll(&mut self, dx_pt: f32, dy_pt: f32, now_ms: u64) {
        let dt_ms = now_ms.saturating_sub(self.last_scroll_ms);
        if dt_ms > FLICK_FRESHNESS_MS {
            // The first move after a rest has no time to measure its speed over.
            self.stop_scroll();
            self.last_scroll_ms = now_ms;
            return;
        }
        self.scroll_travel.0 += dx_pt;
        self.scroll_travel.1 += dy_pt;
        if dt_ms < SCROLL_SAMPLE_MS {
            return;
        }
        let (x, y) = std::mem::take(&mut self.scroll_travel);
        self.scroll_x = self.scroll_x * 0.6 + x / dt_ms as f32 * 0.4;
        self.scroll_y = self.scroll_y * 0.6 + y / dt_ms as f32 * 0.4;
        self.last_scroll_ms = now_ms;
    }

    /// A flicked two-finger scroll runs on from the speed it had, and ends where a list on this
    /// device would. A finger's point scrolls more than one there, so it slows down sooner.
    fn tick_scroll(&mut self, dt_ms: u64, config: &TouchConfig, out: &mut Vec<TouchAction>) {
        let points_per_notch = config.scroll_run_on.filter(|_| {
            self.scroll_x.hypot(self.scroll_y) >= SCROLL_STOP_SPEED
                && !matches!(
                    Self::effective_mode(config),
                    TouchMode::Off | TouchMode::MultiTouch
                )
        });
        let Some(points_per_notch) = points_per_notch else {
            self.stop_scroll();
            return;
        };
        // Both fingers scroll.
        let points_per_pt = (2.0 * SCROLL_NOTCHES_PER_PT * points_per_notch).max(1.0);
        let slowing = LIST_KEPT_PER_MS.ln() * points_per_pt;
        let kept = (slowing * dt_ms as f32).exp();
        // The way gone while slowing down, whatever the time between two ticks.
        let ms = (kept - 1.0) / slowing;
        out.push(TouchAction::Scroll {
            dx: -self.scroll_x * ms * SCROLL_NOTCHES_PER_PT,
            dy: self.scroll_y * ms * SCROLL_NOTCHES_PER_PT,
        });
        self.scroll_x *= kept;
        self.scroll_y *= kept;
    }

    /// Handles a finger-down event (`wx`, `wy` normalized `[0.0, 1.0]` in the window).
    #[allow(clippy::too_many_arguments)]
    pub fn finger_down(
        &mut self,
        id: u64,
        wx: f32,
        wy: f32,
        now_ms: u64,
        config: &TouchConfig,
        viewport: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        // Stop any running momentum as soon as a finger touches down.
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        if let Some((btn, _)) = self.pending_release.take() {
            out.push(TouchAction::MouseButton {
                button: btn,
                pressed: false,
            });
        }

        if self.fingers.is_empty() {
            self.peak_fingers = 0;
            self.gesture_start_ms = now_ms;
            // A touch that stops a scroll running on is no tap, and presses nothing.
            self.stops_scroll = self.scroll_x != 0.0 || self.scroll_y != 0.0;
            self.gesture_moved = self.stops_scroll;
            self.pinch_initial_dist_pt = None;
            self.pinch_engaged = false;
        }
        self.stop_scroll();

        // Remove stale contact with same id if OS dropped an up event.
        if self.hold_drag_finger == Some(id) {
            self.hold_drag_finger = None;
            out.push(TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            });
        }
        self.fingers.retain(|f| f.id != id);
        self.fingers.push(Finger {
            id,
            start_x: wx,
            start_y: wy,
            x: wx,
            y: wy,
            down_ms: now_ms,
            max_dist_pt: 0.0,
        });
        self.peak_fingers = self.peak_fingers.max(self.fingers.len());
        self.last_move_ms = now_ms;

        let mode = Self::effective_mode(config);
        if self.fingers.len() == 1 {
            match mode {
                _ if self.stops_scroll => {}
                TouchMode::Touchpad => {
                    if let Some(prev_ms) = self.last_single_tap_ms
                        && now_ms.saturating_sub(prev_ms) <= DOUBLE_TAP_WINDOW_MS
                    {
                        let (dx, dy) = viewport.delta_points(
                            wx - self.last_single_tap_pos.0,
                            wy - self.last_single_tap_pos.1,
                        );
                        if (dx * dx + dy * dy).sqrt() <= DOUBLE_TAP_SLOP_PT {
                            self.tap_drag_active = true;
                            self.last_single_tap_ms = None;
                            out.push(TouchAction::MouseButton {
                                button: TouchMouseButton::Left,
                                pressed: true,
                            });
                        }
                    }
                }
                TouchMode::Direct => {
                    let (vx, vy) = self.apply_zoom_inverse(viewport.to_video_norm(wx, wy));
                    out.push(TouchAction::AbsoluteMouse { nx: vx, ny: vy });
                    self.direct_button_held = true;
                    out.push(TouchAction::MouseButton {
                        button: TouchMouseButton::Left,
                        pressed: true,
                    });
                }
                _ => {}
            }
        } else {
            // Multi-finger touch cancels Direct single-finger left-button drag.
            if self.direct_button_held {
                self.direct_button_held = false;
                out.push(TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: false,
                });
            }
            if self.fingers.len() == 2 && config.pinch_to_zoom && self.hold_drag_finger.is_none() {
                self.pinch_initial_dist_pt = Some(self.two_finger_dist_pt(viewport));
                self.pinch_initial_scale = self.zoom_scale;
                self.pinch_engaged = false;
            }
        }
    }

    /// Handles a finger-motion event (`wx`, `wy` normalized `[0.0, 1.0]` in the window).
    #[allow(clippy::too_many_arguments)]
    pub fn finger_move(
        &mut self,
        id: u64,
        wx: f32,
        wy: f32,
        now_ms: u64,
        config: &TouchConfig,
        viewport: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        let Some(idx) = self.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        let prev_x = self.fingers[idx].x;
        let prev_y = self.fingers[idx].y;
        self.fingers[idx].x = wx;
        self.fingers[idx].y = wy;

        let (sx, sy) = viewport.delta_points(
            wx - self.fingers[idx].start_x,
            wy - self.fingers[idx].start_y,
        );
        let dist = (sx * sx + sy * sy).sqrt();
        if dist > self.fingers[idx].max_dist_pt {
            self.fingers[idx].max_dist_pt = dist;
        }
        let slop = if self.peak_fingers >= 3 {
            MULTI_TAP_SLOP_PT
        } else {
            TAP_SLOP_PT
        };
        if dist > slop {
            self.gesture_moved = true;
        }

        let mode = Self::effective_mode(config);
        if matches!(mode, TouchMode::Off | TouchMode::MultiTouch) {
            return;
        }

        let (dx_pt, dy_pt) = viewport.delta_points(wx - prev_x, wy - prev_y);
        let dt_ms = now_ms.saturating_sub(self.last_move_ms).max(1);
        self.last_move_ms = now_ms;

        if self.fingers.len() == 1
            && (self.peak_fingers == 1 || self.hold_drag_finger == Some(self.fingers[0].id))
        {
            match mode {
                TouchMode::Trackpad | TouchMode::Touchpad | TouchMode::LocalCursor => {
                    let accel = pointer_acceleration(dx_pt, dy_pt, dt_ms, config.sensitivity);
                    let mx = dx_pt * accel;
                    let my = dy_pt * accel;
                    self.emit_pointer_delta(mode, mx, my, viewport, out);
                    if self.hold_drag_finger.is_none() {
                        // Exponentially smoothed velocity for flick momentum.
                        let ivx = mx / dt_ms as f32;
                        let ivy = my / dt_ms as f32;
                        self.vel_x = self.vel_x * 0.6 + ivx * 0.4;
                        self.vel_y = self.vel_y * 0.6 + ivy * 0.4;
                    }
                }
                // The finger that stopped a scroll points at nothing.
                TouchMode::Direct if self.stops_scroll => {}
                TouchMode::Direct => {
                    let (vx, vy) = self.apply_zoom_inverse(viewport.to_video_norm(wx, wy));
                    out.push(TouchAction::AbsoluteMouse { nx: vx, ny: vy });
                }
                TouchMode::MultiTouch | TouchMode::Off => {}
            }
        } else if self.fingers.len() == 2
            && self.peak_fingers == 2
            && self.hold_drag_finger.is_none()
        {
            if config.pinch_to_zoom
                && let Some(init_dist) = self.pinch_initial_dist_pt
                && init_dist > 10.0
            {
                let cur_dist = self.two_finger_dist_pt(viewport);
                if !self.pinch_engaged && (cur_dist - init_dist).abs() >= PINCH_START_DELTA_PT {
                    self.pinch_engaged = true;
                    self.gesture_moved = true;
                }
                if self.pinch_engaged {
                    self.stop_scroll();
                    let next_scale = (self.pinch_initial_scale * (cur_dist / init_dist))
                        .clamp(MIN_ZOOM, MAX_ZOOM);
                    self.zoom_scale = next_scale;
                    let max_pan = ((self.zoom_scale - 1.0) / (2.0 * self.zoom_scale)).max(0.0);
                    if self.zoom_scale <= 1.01 {
                        self.zoom_scale = 1.0;
                        self.pan_x = 0.0;
                        self.pan_y = 0.0;
                    } else {
                        self.pan_x = (self.pan_x + (wx - prev_x) * 0.5).clamp(-max_pan, max_pan);
                        self.pan_y = (self.pan_y + (wy - prev_y) * 0.5).clamp(-max_pan, max_pan);
                    }
                    out.push(TouchAction::ZoomPan {
                        scale: self.zoom_scale,
                        pan_x: self.pan_x,
                        pan_y: self.pan_y,
                    });
                    return;
                }
            }
            // Two-finger smooth scroll when not pinching.
            if self.gesture_moved {
                out.push(TouchAction::Scroll {
                    dx: -dx_pt * SCROLL_NOTCHES_PER_PT,
                    dy: dy_pt * SCROLL_NOTCHES_PER_PT,
                });
                self.track_scroll(dx_pt, dy_pt, now_ms);
            }
        }
    }

    /// Handles a finger-up or finger-canceled event. Returns true only for the
    /// release that completes a single-finger tap in an enabled mode.
    #[allow(clippy::too_many_arguments)]
    pub fn finger_up(
        &mut self,
        id: u64,
        wx: f32,
        wy: f32,
        now_ms: u64,
        canceled: bool,
        config: &TouchConfig,
        out: &mut Vec<TouchAction>,
    ) -> bool {
        let removed = self
            .fingers
            .iter()
            .position(|f| f.id == id)
            .map(|i| self.fingers.remove(i));
        let Some(finger) = removed else {
            return false;
        };

        let mode = Self::effective_mode(config);
        if self.fingers.len() < 2 {
            self.pinch_initial_dist_pt = None;
            self.pinch_engaged = false;
        }

        // Either finger may lift first; the scroll runs on once both are up (`tick`).
        if canceled || now_ms.saturating_sub(self.last_scroll_ms) > FLICK_FRESHNESS_MS {
            self.stop_scroll();
        }

        let hold_dragged = self
            .hold_drag_finger
            .is_some_and(|drag_id| drag_id == id || canceled || self.fingers.is_empty());
        if hold_dragged {
            self.hold_drag_finger = None;
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            out.push(TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            });
        }

        if self.fingers.is_empty() {
            let duration = now_ms.saturating_sub(self.gesture_start_ms);
            let was_quick_tap =
                !canceled && !hold_dragged && !self.gesture_moved && duration <= TAP_MAX_MS;

            let tap_dragged = std::mem::take(&mut self.tap_drag_active);
            if tap_dragged {
                out.push(TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: false,
                });
            }
            if self.direct_button_held {
                self.direct_button_held = false;
                out.push(TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: false,
                });
            }

            if was_quick_tap {
                self.vel_x = 0.0;
                self.vel_y = 0.0;
                match self.peak_fingers {
                    1 if matches!(
                        mode,
                        TouchMode::Trackpad | TouchMode::Touchpad | TouchMode::LocalCursor
                    ) =>
                    {
                        self.last_single_tap_ms = Some(now_ms);
                        self.last_single_tap_pos = (wx, wy);
                        // The second tap of two pressed as its finger came down: that was its click.
                        if !tap_dragged {
                            out.push(TouchAction::MouseButton {
                                button: TouchMouseButton::Left,
                                pressed: true,
                            });
                            self.pending_release = Some((TouchMouseButton::Left, now_ms + 45));
                        }
                    }
                    2 if !matches!(mode, TouchMode::Off | TouchMode::MultiTouch) => {
                        out.push(TouchAction::MouseButton {
                            button: TouchMouseButton::Right,
                            pressed: true,
                        });
                        self.pending_release = Some((TouchMouseButton::Right, now_ms + 45));
                    }
                    3 if config.three_finger_tap != FingerTapAction::None => {
                        out.push(TouchAction::Gesture(config.three_finger_tap));
                    }
                    4 if config.four_finger_tap != FingerTapAction::None => {
                        out.push(TouchAction::Gesture(config.four_finger_tap));
                    }
                    _ => {}
                }
            } else if canceled
                || hold_dragged
                || now_ms.saturating_sub(self.last_move_ms) > FLICK_FRESHNESS_MS
                || (now_ms.saturating_sub(finger.down_ms) > 400
                    && self.vel_x.abs() + self.vel_y.abs() < 0.15)
            {
                self.vel_x = 0.0;
                self.vel_y = 0.0;
            }
            let single_tap = was_quick_tap && self.peak_fingers == 1 && mode != TouchMode::Off;
            self.peak_fingers = 0;
            self.gesture_moved = false;
            self.stops_scroll = false;
            return single_tap;
        }
        false
    }

    fn emit_pointer_delta(
        &mut self,
        mode: TouchMode,
        dx: f32,
        dy: f32,
        viewport: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        if mode == TouchMode::LocalCursor {
            let vw = (viewport.w * viewport.window_w).max(1.0);
            let vh = (viewport.h * viewport.window_h).max(1.0);
            self.local_cursor_x = (self.local_cursor_x + dx / vw).clamp(0.0, 1.0);
            self.local_cursor_y = (self.local_cursor_y + dy / vh).clamp(0.0, 1.0);
            out.push(TouchAction::AbsoluteMouse {
                nx: self.local_cursor_x,
                ny: self.local_cursor_y,
            });
        } else {
            out.push(TouchAction::RelativeMouse { dx, dy });
        }
    }

    fn two_finger_dist_pt(&self, viewport: VideoViewport) -> f32 {
        if self.fingers.len() < 2 {
            return 0.0;
        }
        let (dx, dy) = viewport.delta_points(
            self.fingers[1].x - self.fingers[0].x,
            self.fingers[1].y - self.fingers[0].y,
        );
        (dx * dx + dy * dy).sqrt()
    }

    fn apply_zoom_inverse(&self, (vx, vy): (f32, f32)) -> (f32, f32) {
        if self.zoom_scale <= 1.01 {
            return (vx, vy);
        }
        let nx = ((vx - 0.5) / self.zoom_scale + 0.5 - self.pan_x).clamp(0.0, 1.0);
        let ny = ((vy - 0.5) / self.zoom_scale + 0.5 - self.pan_y).clamp(0.0, 1.0);
        (nx, ny)
    }
}

/// What Mouse speed multiplies a finger's movement by: all of the setting's 25 to 400 percent.
pub fn touch_sensitivity(mouse_speed_percent: u32) -> f32 {
    (mouse_speed_percent as f32 / 100.0).clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
}

const MIN_SENSITIVITY: f32 = 0.25;
const MAX_SENSITIVITY: f32 = 4.0;

/// Velocity-sensitive pointer acceleration curve matching mobile trackpad ergonomics:
/// slow drags stay 1:1 for precision; fast flicks accelerate smoothly up to 2.4×.
fn pointer_acceleration(dx_pt: f32, dy_pt: f32, dt_ms: u64, sensitivity: f32) -> f32 {
    let dist = (dx_pt * dx_pt + dy_pt * dy_pt).sqrt();
    let speed = dist / dt_ms.max(1) as f32; // points per ms
    let gain = if speed < 0.25 {
        1.0
    } else if speed < 1.5 {
        1.0 + (speed - 0.25) * 0.9
    } else {
        (2.125 + (speed - 1.5) * 0.25).min(2.4)
    };
    gain * sensitivity.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The slider's last quarter moves the pointer faster too.
    #[test]
    fn mouse_speed_reaches_400_percent() {
        let at = |percent| pointer_acceleration(1.0, 0.0, 16, touch_sensitivity(percent));
        assert_eq!(at(25), 0.25);
        assert_eq!(at(100), 1.0);
        assert_eq!(at(400), 4.0);
        assert!(at(350) > at(300));
    }

    #[test]
    fn trackpad_tap_and_two_finger_right_click() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig::default();
        let vp = VideoViewport::default();
        let mut out = Vec::new();

        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.finger_up(1, 0.5, 0.5, 180, false, &cfg, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: true,
            }]
        );
        out.clear();
        sm.tick(230, 16, &cfg, vp, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            }]
        );

        out.clear();
        sm.finger_down(1, 0.4, 0.5, 500, &cfg, vp, &mut out);
        sm.finger_down(2, 0.6, 0.5, 510, &cfg, vp, &mut out);
        sm.finger_up(1, 0.4, 0.5, 580, false, &cfg, &mut out);
        sm.finger_up(2, 0.6, 0.5, 590, false, &cfg, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Right,
                pressed: true,
            }]
        );
    }

    #[test]
    fn touchpad_tap_and_a_half_holds_left_button_for_drag() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig {
            mode: TouchMode::Touchpad,
            ..TouchConfig::default()
        };
        let vp = VideoViewport::default();
        let mut out = Vec::new();

        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.finger_up(1, 0.5, 0.5, 150, false, &cfg, &mut out);
        sm.tick(200, 16, &cfg, vp, &mut out);
        out.clear();

        sm.finger_down(2, 0.5, 0.5, 250, &cfg, vp, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: true,
            }]
        );
        out.clear();
        sm.finger_move(2, 0.55, 0.5, 270, &cfg, vp, &mut out);
        assert!(
            out.iter()
                .any(|a| matches!(a, TouchAction::RelativeMouse { dx, .. } if *dx > 0.0))
        );
        out.clear();
        sm.finger_up(2, 0.55, 0.5, 320, false, &cfg, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            }]
        );
    }

    /// The left button's presses and releases while a finger taps at each `(down, up)`.
    fn left_clicks(taps: &[(u64, u64)]) -> Vec<bool> {
        let cfg = TouchConfig {
            mode: TouchMode::Touchpad,
            ..TouchConfig::default()
        };
        let vp = VideoViewport::default();
        let (mut sm, mut out) = (TouchStateMachine::new(), Vec::new());
        for now in 0..1000 {
            for &(down, up) in taps {
                if now == down {
                    sm.finger_down(1, 0.5, 0.5, now, &cfg, vp, &mut out);
                } else if now == up {
                    sm.finger_up(1, 0.5, 0.5, now, false, &cfg, &mut out);
                }
            }
            sm.tick(now, 1, &cfg, vp, &mut out);
        }
        out.iter()
            .map(|action| match action {
                TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed,
                } => *pressed,
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn every_tap_on_the_touchpad_is_one_click() {
        assert_eq!(left_clicks(&[(100, 150)]), [true, false]);
        assert_eq!(
            left_clicks(&[(100, 150), (250, 300)]),
            [true, false].repeat(2)
        );
        // The second finger comes down before the first click's own release.
        assert_eq!(
            left_clicks(&[(100, 150), (170, 220)]),
            [true, false].repeat(2)
        );
        assert_eq!(
            left_clicks(&[(100, 150), (250, 300), (400, 450)]),
            [true, false].repeat(3)
        );
    }

    #[test]
    fn three_and_four_finger_taps_fire_configured_gestures() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig::default();
        let vp = VideoViewport::default();
        let mut out = Vec::new();

        for i in 1..=3 {
            sm.finger_down(
                i,
                0.3 + i as f32 * 0.1,
                0.5,
                100 + i * 5,
                &cfg,
                vp,
                &mut out,
            );
        }
        for i in 1..=3 {
            sm.finger_up(
                i,
                0.3 + i as f32 * 0.1,
                0.5,
                170 + i * 5,
                false,
                &cfg,
                &mut out,
            );
        }
        assert_eq!(
            out,
            vec![TouchAction::Gesture(FingerTapAction::ControlCenter)]
        );

        out.clear();
        for i in 1..=4 {
            sm.finger_down(
                i,
                0.2 + i as f32 * 0.1,
                0.5,
                500 + i * 5,
                &cfg,
                vp,
                &mut out,
            );
        }
        for i in 1..=4 {
            sm.finger_up(
                i,
                0.2 + i as f32 * 0.1,
                0.5,
                570 + i * 5,
                false,
                &cfg,
                &mut out,
            );
        }
        assert_eq!(out, vec![TouchAction::Gesture(FingerTapAction::Keyboard)]);
    }

    #[test]
    fn pinch_to_zoom_scales_within_bounds_and_resets() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig::default();
        let vp = VideoViewport::default();
        let mut out = Vec::new();

        sm.finger_down(1, 0.45, 0.5, 100, &cfg, vp, &mut out);
        sm.finger_down(2, 0.55, 0.5, 105, &cfg, vp, &mut out);
        sm.finger_move(1, 0.35, 0.5, 130, &cfg, vp, &mut out);
        sm.finger_move(2, 0.65, 0.5, 135, &cfg, vp, &mut out);
        let (scale, _, _) = sm.zoom_state();
        assert!(scale > 1.5 && scale <= MAX_ZOOM, "scale={scale}");
        assert_eq!(
            sm.reset_zoom(),
            TouchAction::ZoomPan {
                scale: 1.0,
                pan_x: 0.0,
                pan_y: 0.0,
            }
        );
    }

    #[test]
    fn local_cursor_clamps_inside_viewport() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig {
            mode: TouchMode::LocalCursor,
            sensitivity: 2.0,
            ..TouchConfig::default()
        };
        let vp = VideoViewport::default();
        let mut out = Vec::new();

        sm.finger_down(1, 0.1, 0.1, 10, &cfg, vp, &mut out);
        sm.finger_move(1, 0.9, 0.9, 30, &cfg, vp, &mut out);
        let (cx, cy) = sm.local_cursor();
        assert!((0.0..=1.0).contains(&cx) && (0.0..=1.0).contains(&cy));
        assert!(
            out.iter()
                .any(|a| matches!(a, TouchAction::AbsoluteMouse { .. }))
        );
    }

    #[test]
    fn multi_touch_falls_back_to_direct_when_host_lacks_capability() {
        let mut cfg = TouchConfig {
            mode: TouchMode::MultiTouch,
            host_supports_multi_touch: false,
            ..TouchConfig::default()
        };
        assert_eq!(TouchStateMachine::effective_mode(&cfg), TouchMode::Direct);
        assert!(!TouchStateMachine::forwards_native_multi_touch(&cfg));

        cfg.host_supports_multi_touch = true;
        assert_eq!(
            TouchStateMachine::effective_mode(&cfg),
            TouchMode::MultiTouch
        );
        assert!(TouchStateMachine::forwards_native_multi_touch(&cfg));
    }

    #[test]
    fn reset_contacts_clears_the_pending_double_tap() {
        let mut sm = TouchStateMachine::new();
        let cfg = TouchConfig {
            mode: TouchMode::Touchpad,
            ..TouchConfig::default()
        };
        let vp = VideoViewport::default();
        let mut out = Vec::new();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.finger_up(1, 0.5, 0.5, 150, false, &cfg, &mut out);
        sm.tick(200, 16, &cfg, vp, &mut out);
        out.clear();
        sm.reset_contacts(&mut out);
        out.clear();
        // Within the double-tap window, this is a fresh tap, not tap-and-a-half drag.
        sm.finger_down(2, 0.5, 0.5, 250, &cfg, vp, &mut out);
        assert!(out.is_empty(), "a tap after reset starts fresh: {out:?}");
        sm.finger_up(2, 0.5, 0.5, 280, false, &cfg, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: true,
            }]
        );
        assert!(
            sm.pending_release.is_some(),
            "the tap's delayed release is still a normal one"
        );
    }

    #[test]
    fn stationary_pause_before_lift_clears_flick_momentum_while_quick_flick_keeps_it() {
        let vp = VideoViewport::default();
        for mode in [
            TouchMode::Trackpad,
            TouchMode::Touchpad,
            TouchMode::LocalCursor,
        ] {
            let cfg = TouchConfig {
                mode,
                ..TouchConfig::default()
            };
            let mut sm = TouchStateMachine::new();
            let mut out = Vec::new();
            // Brisk drag then pause stationary for 500 ms before lifting.
            sm.finger_down(1, 0.2, 0.5, 100, &cfg, vp, &mut out);
            sm.finger_move(1, 0.5, 0.5, 120, &cfg, vp, &mut out);
            sm.finger_move(1, 0.7, 0.5, 140, &cfg, vp, &mut out);
            sm.tick(640, 16, &cfg, vp, &mut out);
            out.clear();
            sm.finger_up(1, 0.7, 0.5, 650, false, &cfg, &mut out);
            sm.tick(666, 16, &cfg, vp, &mut out);
            assert!(
                !out.iter().any(|a| matches!(
                    a,
                    TouchAction::RelativeMouse { .. } | TouchAction::AbsoluteMouse { .. }
                )),
                "{mode:?}: stationary pause must not emit flick momentum: {out:?}"
            );

            // Quick flick (lift shortly after last move) retains momentum.
            let mut sm_flick = TouchStateMachine::new();
            let mut out_flick = Vec::new();
            sm_flick.finger_down(1, 0.2, 0.5, 100, &cfg, vp, &mut out_flick);
            sm_flick.finger_move(1, 0.5, 0.5, 120, &cfg, vp, &mut out_flick);
            sm_flick.finger_move(1, 0.7, 0.5, 140, &cfg, vp, &mut out_flick);
            sm_flick.finger_up(1, 0.7, 0.5, 155, false, &cfg, &mut out_flick);
            out_flick.clear();
            sm_flick.tick(171, 16, &cfg, vp, &mut out_flick);
            assert!(
                out_flick.iter().any(|a| matches!(
                    a,
                    TouchAction::RelativeMouse { .. } | TouchAction::AbsoluteMouse { .. }
                )),
                "{mode:?}: quick flick must emit momentum"
            );
        }
    }

    /// Two fingers go up the screen by `steps` of 1/100 of its height, one every 8 ms from 100 ms.
    fn two_finger_flick(cfg: &TouchConfig, vp: VideoViewport, steps: u64) -> TouchStateMachine {
        let mut sm = TouchStateMachine::new();
        let mut out = Vec::new();
        sm.finger_down(1, 0.4, 0.8, 90, cfg, vp, &mut out);
        sm.finger_down(2, 0.6, 0.8, 92, cfg, vp, &mut out);
        for step in 1..=steps {
            let (y, now) = (0.8 - 0.01 * step as f32, 92 + 8 * step);
            sm.finger_move(1, 0.4, y, now, cfg, vp, &mut out);
            sm.finger_move(2, 0.6, y, now, cfg, vp, &mut out);
        }
        sm
    }

    fn scrolled(actions: &[TouchAction]) -> f32 {
        actions
            .iter()
            .map(|a| match a {
                TouchAction::Scroll { dy, .. } => *dy,
                _ => 0.0,
            })
            .sum()
    }

    #[test]
    fn a_flicked_two_finger_scroll_runs_on_and_slows_down_alike_at_any_frame_rate() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig {
            mode: TouchMode::Trackpad,
            ..TouchConfig::default()
        };
        let run = |tick_ms: u64| {
            let mut sm = two_finger_flick(&cfg, vp, 30);
            let mut out = Vec::new();
            sm.finger_up(2, 0.6, 0.5, 340, false, &cfg, &mut out);
            sm.finger_up(1, 0.4, 0.5, 348, false, &cfg, &mut out);
            out.clear();
            let mut ticks = Vec::new();
            for tick in 1..=(5000 / tick_ms) {
                sm.tick(348 + tick * tick_ms, tick_ms, &cfg, vp, &mut out);
                ticks.push(scrolled(&out));
                out.clear();
            }
            ticks
        };
        let (at_60, at_120) = (run(16), run(8));
        assert!(at_60[0] < 0.0, "it goes on the way the fingers went");
        assert!(at_60.windows(2).all(|w| w[0] <= w[1]), "it only slows down");
        assert_eq!(at_60.last(), Some(&0.0), "it ends");
        let (far_60, far_120) = (at_60.iter().sum::<f32>(), at_120.iter().sum::<f32>());
        assert!((far_60 / far_120 - 1.0).abs() < 0.02, "{far_60} {far_120}");
    }

    #[test]
    fn a_rest_a_cancel_or_a_touch_ends_a_two_finger_scroll() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig {
            mode: TouchMode::Trackpad,
            ..TouchConfig::default()
        };
        // (when the fingers lift, canceled, a finger comes down again)
        for (lift, canceled, touch) in [(600, false, false), (340, true, false), (340, false, true)]
        {
            let mut sm = two_finger_flick(&cfg, vp, 30);
            let mut out = Vec::new();
            sm.finger_up(1, 0.4, 0.5, lift, canceled, &cfg, &mut out);
            sm.finger_up(2, 0.6, 0.5, lift, canceled, &cfg, &mut out);
            if touch {
                sm.tick(lift + 16, 16, &cfg, vp, &mut out);
                assert!(scrolled(&out) < 0.0);
                sm.finger_down(3, 0.5, 0.5, lift + 20, &cfg, vp, &mut out);
                out.clear();
                assert!(!sm.finger_up(3, 0.5, 0.5, lift + 60, false, &cfg, &mut out));
            }
            sm.tick(lift + 100, 16, &cfg, vp, &mut out);
            assert!(out.is_empty(), "{lift} {canceled} {touch}: {out:?}");
        }
    }

    /// A flick lifted at 348 ms that has run on for one tick.
    fn running_on(cfg: &TouchConfig, vp: VideoViewport) -> TouchStateMachine {
        let mut sm = two_finger_flick(cfg, vp, 30);
        let mut out = Vec::new();
        sm.finger_up(2, 0.6, 0.5, 340, false, cfg, &mut out);
        sm.finger_up(1, 0.4, 0.5, 348, false, cfg, &mut out);
        out.clear();
        sm.tick(364, 16, cfg, vp, &mut out);
        assert!(scrolled(&out) < 0.0, "{cfg:?}");
        sm
    }

    #[test]
    fn a_touch_that_stops_a_scroll_presses_nothing_even_when_it_drags() {
        let vp = VideoViewport::default();
        for mode in [
            TouchMode::Direct,
            TouchMode::MultiTouch,
            TouchMode::Trackpad,
            TouchMode::Touchpad,
            TouchMode::LocalCursor,
        ] {
            let cfg = TouchConfig {
                mode,
                ..TouchConfig::default()
            };
            let direct = TouchStateMachine::effective_mode(&cfg) == TouchMode::Direct;
            let mut sm = running_on(&cfg, vp);
            let mut out = Vec::new();
            sm.finger_down(3, 0.5, 0.5, 370, &cfg, vp, &mut out);
            sm.finger_move(3, 0.5, 0.7, 400, &cfg, vp, &mut out);
            assert!(!sm.finger_up(3, 0.5, 0.7, 420, false, &cfg, &mut out));
            let press = |a: &TouchAction| matches!(a, TouchAction::MouseButton { .. });
            assert!(!out.iter().any(press), "{mode:?}: {out:?}");
            assert!(!direct || out.is_empty(), "{mode:?}: {out:?}");
            // The next touch is an ordinary one again.
            sm.finger_down(4, 0.5, 0.5, 900, &cfg, vp, &mut out);
            sm.finger_up(4, 0.5, 0.5, 950, false, &cfg, &mut out);
            assert!(out.iter().any(press), "{mode:?}");
        }
    }

    #[test]
    fn a_stopped_scroll_leaves_no_speed_and_a_game_gets_none() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig::default();
        let mut out = Vec::new();
        let mut sm = running_on(&cfg, vp);
        sm.stop_scroll();
        sm.tick(380, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "{out:?}");
        // A new gesture starts from nothing, however soon it comes.
        let mut sm = two_finger_flick(&cfg, vp, 30);
        sm.stop_scroll();
        assert_eq!((sm.scroll_travel, sm.last_scroll_ms), ((0.0, 0.0), 0));
        // The game takes the pointer while the scroll runs on.
        let held = TouchConfig {
            scroll_run_on: None,
            ..cfg
        };
        let mut sm = running_on(&cfg, vp);
        sm.tick(380, 16, &held, vp, &mut out);
        sm.tick(396, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "{out:?}");
    }

    #[test]
    fn a_flick_runs_on_no_further_than_a_page_on_the_device() {
        let vp = VideoViewport::default();
        for points_per_notch in [WINDOWS_POINTS_PER_NOTCH, 30.0] {
            let cfg = TouchConfig {
                scroll_run_on: Some(points_per_notch),
                ..TouchConfig::default()
            };
            let mut sm = two_finger_flick(&cfg, vp, 30);
            let mut out = Vec::new();
            sm.finger_up(2, 0.6, 0.5, 340, false, &cfg, &mut out);
            sm.finger_up(1, 0.4, 0.5, 348, false, &cfg, &mut out);
            out.clear();
            for tick in 1..=300 {
                sm.tick(348 + tick * 16, 16, &cfg, vp, &mut out);
            }
            let page = 0.75 / -LIST_KEPT_PER_MS.ln(); // 6 points every 8 ms.
            let way = -scrolled(&out) * points_per_notch;
            assert!((0.9..=1.01).contains(&(way / page)), "{way} of {page}");
        }
    }

    #[test]
    fn trackpad_hold_then_drag_presses_at_650ms_moves_and_releases_without_glide() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig {
            mode: TouchMode::Trackpad,
            ..TouchConfig::default()
        };
        let mut sm = TouchStateMachine::new();
        let mut out = Vec::new();

        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        assert!(out.is_empty());

        // 1 ms before threshold: still not pressed.
        sm.tick(749, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "too early: {out:?}");

        // At exactly 650 ms (even with dt_ms == 0 and no finger move): left button down.
        sm.tick(750, 0, &cfg, vp, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: true,
            }]
        );

        // Subsequent ticks do not press again.
        out.clear();
        sm.tick(766, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "must not repeat press: {out:?}");

        // Moving drags relatively while held.
        sm.finger_move(1, 0.56, 0.5, 780, &cfg, vp, &mut out);
        sm.finger_move(1, 0.64, 0.5, 796, &cfg, vp, &mut out);
        assert!(
            out.iter()
                .any(|a| matches!(a, TouchAction::RelativeMouse { dx, .. } if *dx > 0.0)),
            "expected relative drag movement: {out:?}"
        );
        assert!(
            !out.iter()
                .any(|a| matches!(a, TouchAction::MouseButton { .. })),
            "button must stay held during drag: {out:?}"
        );

        // Lifting right after a fast drag releases the button and emits no flick glide.
        out.clear();
        assert!(!sm.finger_up(1, 0.64, 0.5, 804, false, &cfg, &mut out));
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            }]
        );
        out.clear();
        sm.tick(820, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "must not glide after a drag: {out:?}");
    }

    #[test]
    fn local_cursor_hold_then_drag_continues_from_drawn_pointer() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig {
            mode: TouchMode::LocalCursor,
            ..TouchConfig::default()
        };
        let mut sm = TouchStateMachine::new();
        let mut out = Vec::new();

        // Move the drawn cursor away from centre first.
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.finger_move(1, 0.7, 0.3, 120, &cfg, vp, &mut out);
        sm.finger_up(1, 0.7, 0.3, 300, false, &cfg, &mut out);
        let (start_x, start_y) = sm.local_cursor();
        assert!(start_x > 0.65 && start_y < 0.35, "{start_x},{start_y}");

        // Rest a finger at an unrelated screen spot; hold-drag must press at the drawn pointer.
        out.clear();
        sm.finger_down(2, 0.15, 0.8, 500, &cfg, vp, &mut out);
        assert!(out.is_empty());
        sm.tick(1150, 16, &cfg, vp, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: true,
            }]
        );

        out.clear();
        sm.finger_move(2, 0.2, 0.8, 1170, &cfg, vp, &mut out);
        let moved = out.iter().find_map(|a| match *a {
            TouchAction::AbsoluteMouse { nx, ny } => Some((nx, ny)),
            _ => None,
        });
        let (nx, ny) = moved.expect("expected AbsoluteMouse drag");
        assert!(
            nx > start_x && (ny - start_y).abs() < 1e-4,
            "drag must continue from ({start_x},{start_y}), got ({nx},{ny})"
        );

        out.clear();
        sm.finger_up(2, 0.2, 0.8, 1180, false, &cfg, &mut out);
        assert_eq!(
            out,
            vec![TouchAction::MouseButton {
                button: TouchMouseButton::Left,
                pressed: false,
            }]
        );
        out.clear();
        sm.tick(1196, 16, &cfg, vp, &mut out);
        assert!(out.is_empty(), "must not glide after drag: {out:?}");
    }

    #[test]
    fn hold_drag_skips_slop_escape_second_finger_and_other_modes() {
        let vp = VideoViewport::default();
        let trackpad = TouchConfig::default();

        // Moving past tap slop before 650 ms (even returning to origin) cancels hold-drag.
        let mut sm = TouchStateMachine::new();
        let mut out = Vec::new();
        sm.finger_down(1, 0.5, 0.5, 100, &trackpad, vp, &mut out);
        sm.finger_move(1, 0.53, 0.5, 200, &trackpad, vp, &mut out); // 30 pt > 18 pt slop
        sm.finger_move(1, 0.5, 0.5, 250, &trackpad, vp, &mut out);
        out.clear();
        sm.tick(800, 16, &trackpad, vp, &mut out);
        assert!(out.is_empty(), "moved finger must not hold-drag: {out:?}");

        // Second finger before 650 ms cancels hold-drag (matches Android maxPointerCountInGesture).
        let mut sm = TouchStateMachine::new();
        out.clear();
        sm.finger_down(1, 0.5, 0.5, 100, &trackpad, vp, &mut out);
        sm.finger_down(2, 0.6, 0.5, 200, &trackpad, vp, &mut out);
        sm.finger_up(2, 0.6, 0.5, 300, false, &trackpad, &mut out);
        out.clear();
        sm.tick(800, 16, &trackpad, vp, &mut out);
        assert!(
            out.is_empty(),
            "gesture with second finger must not hold-drag: {out:?}"
        );

        // Other modes do not start hold-drag.
        for mode in [
            TouchMode::Touchpad,
            TouchMode::Direct,
            TouchMode::MultiTouch,
            TouchMode::Off,
        ] {
            let cfg = TouchConfig {
                mode,
                host_supports_multi_touch: mode == TouchMode::MultiTouch,
                ..TouchConfig::default()
            };
            let mut sm = TouchStateMachine::new();
            out.clear();
            sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
            out.clear();
            sm.tick(800, 16, &cfg, vp, &mut out);
            assert!(out.is_empty(), "{mode:?} must not hold-drag: {out:?}");
        }
    }

    #[test]
    fn hold_drag_second_finger_cancel_reset_and_mode_change_never_stick() {
        let vp = VideoViewport::default();
        let cfg = TouchConfig::default();
        let left_up = TouchAction::MouseButton {
            button: TouchMouseButton::Left,
            pressed: false,
        };
        let left_down = TouchAction::MouseButton {
            button: TouchMouseButton::Left,
            pressed: true,
        };

        // 1. Second finger during active drag: button stays held, no scroll/pinch; lifting
        //    second finger lets finger 1 keep dragging; lifting finger 1 releases button.
        let mut sm = TouchStateMachine::new();
        let mut out = Vec::new();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.tick(750, 16, &cfg, vp, &mut out);
        assert_eq!(out, vec![left_down]);
        out.clear();
        sm.finger_down(2, 0.6, 0.5, 800, &cfg, vp, &mut out);
        sm.finger_move(1, 0.4, 0.5, 820, &cfg, vp, &mut out);
        sm.finger_move(2, 0.7, 0.5, 820, &cfg, vp, &mut out);
        assert!(
            out.is_empty(),
            "second finger during hold-drag must not release/scroll/pinch: {out:?}"
        );
        sm.finger_up(2, 0.7, 0.5, 850, false, &cfg, &mut out);
        assert!(out.is_empty(), "releasing finger 2 must keep drag: {out:?}");
        sm.finger_move(1, 0.45, 0.5, 870, &cfg, vp, &mut out);
        assert!(
            out.iter()
                .any(|a| matches!(a, TouchAction::RelativeMouse { dx, .. } if *dx > 0.0)),
            "finger 1 must resume dragging: {out:?}"
        );
        out.clear();
        sm.finger_up(1, 0.45, 0.5, 900, false, &cfg, &mut out);
        assert_eq!(out, vec![left_up]);

        // 2. Lifting finger 1 while finger 2 is still down releases the button immediately.
        let mut sm = TouchStateMachine::new();
        out.clear();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.tick(750, 16, &cfg, vp, &mut out);
        sm.finger_down(2, 0.6, 0.5, 800, &cfg, vp, &mut out);
        out.clear();
        sm.finger_up(1, 0.5, 0.5, 850, false, &cfg, &mut out);
        assert_eq!(out, vec![left_up]);
        out.clear();
        sm.finger_up(2, 0.6, 0.5, 900, false, &cfg, &mut out);
        assert!(out.is_empty(), "must not double-release: {out:?}");

        // 3. Cancel releases button.
        let mut sm = TouchStateMachine::new();
        out.clear();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.tick(750, 16, &cfg, vp, &mut out);
        out.clear();
        sm.finger_up(1, 0.5, 0.5, 800, true, &cfg, &mut out);
        assert_eq!(out, vec![left_up]);

        // 4. reset_contacts releases button.
        let mut sm = TouchStateMachine::new();
        out.clear();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.tick(750, 16, &cfg, vp, &mut out);
        out.clear();
        sm.reset_contacts(&mut out);
        assert_eq!(out, vec![left_up]);

        // 5. Mode switch in tick releases button.
        let mut sm = TouchStateMachine::new();
        out.clear();
        sm.finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
        sm.tick(750, 16, &cfg, vp, &mut out);
        out.clear();
        let off = TouchConfig {
            mode: TouchMode::Off,
            ..cfg
        };
        sm.tick(766, 16, &off, vp, &mut out);
        assert_eq!(out, vec![left_up]);
    }
}
