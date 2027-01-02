//! Mobile stream runtime helpers: touch input modes, virtual on-screen gamepad forwarding,
//! safe-area + picture-position + pinch-zoom viewport transforms, Audio-to-Haptics DSP bridge,
//! device rumble fallback, and CoreMotion gyro/accel fallback.

use std::sync::Arc;

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{motion_type, mouse_button};
use nightjar_policy::audio_haptics::{
    AudioHapticsConfig, AudioHapticsDsp, OutputTarget, RumblePriorityMixer, SpscPcmRing,
};
use nightjar_policy::onscreen_pad::{
    OnScreenPadRuntime, PadBounds, PadLayout, VirtualGamepadState,
};
use nightjar_policy::safe_area;
use nightjar_policy::touch_modes::{
    FingerTapAction, TouchAction, TouchConfig, TouchMouseButton, TouchStateMachine, VideoViewport,
};
use sdl3_sys::everything::*;

use crate::config::Settings;

/// Logical safe-area insets in window points (`SDL_GetWindowSafeArea` / `UIWindow.safeAreaInsets`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl SafeInsets {
    /// Queries SDL3's `SDL_GetWindowSafeArea` (converted to logical points) with iOS bridge fallback.
    ///
    /// # Safety
    /// `window` must be null or a live `SDL_Window` on the main thread.
    pub unsafe fn of_window(window: *mut SDL_Window) -> Self {
        if window.is_null() {
            return Self::default();
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            // SAFETY: live window on main thread.
            let ui_win = unsafe {
                SDL_GetPointerProperty(
                    SDL_GetWindowProperties(window),
                    SDL_PROP_WINDOW_UIKIT_WINDOW_POINTER,
                    std::ptr::null_mut(),
                )
            };
            if let Some(info) = crate::ios_bridge::display_info(ui_win) {
                return Self {
                    top: info.safe_top.max(0.0),
                    bottom: info.safe_bottom.max(0.0),
                    left: info.safe_left.max(0.0),
                    right: info.safe_right.max(0.0),
                };
            }
        }
        let (mut w, mut h) = (0, 0);
        let mut safe = SDL_Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        // SAFETY: live window on main thread.
        unsafe {
            SDL_GetWindowSize(window, &mut w, &mut h);
            if w > 0 && h > 0 && SDL_GetWindowSafeArea(window, &mut safe) {
                return Self {
                    left: (safe.x.max(0)) as f32,
                    top: (safe.y.max(0)) as f32,
                    right: (w - (safe.x + safe.w)).max(0) as f32,
                    bottom: (h - (safe.y + safe.h)).max(0) as f32,
                };
            }
        }
        Self::default()
    }
}

/// Safe-area shrinking only applies to [`crate::config::VideoScaling::Fit`]: explicit
/// `Fill`, `Stretch`, and `Native` modes always use the full display edge-to-edge.
pub fn effective_safe_area_fit(safe_area_fit: bool, scaling: crate::config::VideoScaling) -> bool {
    safe_area_fit && scaling == crate::config::VideoScaling::Fit
}

/// Applies mobile Safe-Area fit, manual Picture Position offsets (`nightjar_policy::safe_area`),
/// and Pinch-to-Zoom + Pan to a rendered video destination rectangle in render pixels.
#[allow(clippy::too_many_arguments)]
pub fn adjust_video_rect(
    dst: SDL_FRect,
    output_px: (i32, i32),
    safe_insets_pt: SafeInsets,
    pixel_density: f32,
    safe_area_fit: bool,
    // "Video at the top": the picture keeps to the safe area's upper edge.
    top: bool,
    pic_x_permille: i32,
    pic_y_permille: i32,
    zoom_scale: f32,
    pan_x: f32,
    pan_y: f32,
) -> SDL_FRect {
    let mut rect = dst;
    let out_w = output_px.0.max(1) as f32;
    let out_h = output_px.1.max(1) as f32;
    let density = pixel_density.clamp(1.0, 4.0);

    // 1. Safe-area fit: shrink aspect-preserving rect inside cutout/rounded-corner margins.
    if safe_area_fit {
        let sl = (safe_insets_pt.left * density).max(0.0);
        let sr = (safe_insets_pt.right * density).max(0.0);
        let st = (safe_insets_pt.top * density).max(0.0);
        let sb = (safe_insets_pt.bottom * density).max(0.0);
        let avail_w = (out_w - sl - sr).max(1.0);
        let avail_h = (out_h - st - sb).max(1.0);
        if (sl > 0.5 || sr > 0.5 || st > 0.5 || sb > 0.5) && rect.w > 0.0 && rect.h > 0.0 {
            let scale = (avail_w / rect.w).min(avail_h / rect.h).min(1.0);
            let nw = rect.w * scale;
            let nh = rect.h * scale;
            rect.w = nw;
            rect.h = nh;
            rect.x = sl + (avail_w - nw) * 0.5;
            rect.y = st + if top { 0.0 } else { (avail_h - nh) * 0.5 };
        }
    }

    // 2. Manual Picture Position offset using `nightjar_policy::safe_area::offset_px`.
    if pic_x_permille != 0 {
        let dx = safe_area::offset_px(
            pic_x_permille,
            output_px.0,
            rect.x.round() as i32,
            rect.w.round() as i32,
        );
        rect.x += dx as f32;
    }
    if pic_y_permille != 0 {
        let dy = safe_area::offset_px(
            pic_y_permille,
            output_px.1,
            rect.y.round() as i32,
            rect.h.round() as i32,
        );
        rect.y += dy as f32;
    }

    // 3. Pinch-to-zoom & pan transform around viewport center.
    if zoom_scale > 1.01 {
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        rect.w *= zoom_scale;
        rect.h *= zoom_scale;
        rect.x = cx - rect.w * 0.5 + pan_x * rect.w;
        rect.y = cy - rect.h * 0.5 + pan_y * rect.h;
    }

    rect
}

/// Whether the phone itself plays the game's rumble: the setting is on and none of the connected
/// controllers (`pads`: whether each can rumble) plays it.
pub fn device_rumbles(fallback: bool, mut pads: impl Iterator<Item = bool>) -> bool {
    fallback && !pads.any(|rumbles| rumbles)
}

/// The device's motion as a controller held in front of its picture reports it, whichever way
/// round the device is: turning rates in degrees per second and the acceleration in m/s².
fn as_controller_motion(motion: crate::ios_bridge::DeviceMotion) -> ([f32; 3], [f32; 3]) {
    use nightjar_policy::controller::haptics_sensor::apply_device_rotation;
    (
        apply_device_rotation(motion.gyro, motion.rotation).map(f32::to_degrees),
        apply_device_rotation(motion.accel, motion.rotation),
    )
}

/// Per-stream mobile touch, virtual gamepad, and audio-to-haptics state.
pub struct MobileRuntime {
    pub shortcuts: Option<Box<super::shortcut_panel::Shortcuts>>,
    pub touch_sm: TouchStateMachine,
    /// What a slow finger moved the pointer by less than a whole step: it goes with the next move.
    touch_move_rest: (f32, f32),
    pub pad_runtime: OnScreenPadRuntime,
    #[cfg(target_os = "ios")]
    pub awaiting_picture: bool,
    #[cfg(target_os = "ios")]
    pub retry_mouse: bool,
    #[cfg(target_os = "ios")]
    pub resize_at: Option<std::time::Instant>,
    pub game_pads: Option<crate::config::GamePads>,
    pub pad_layout_landscape: PadLayout,
    pub pad_layout_portrait: PadLayout,
    pub pad_layout_below: [PadLayout; 2],
    /// Fitted picture in window points, with logical points per millimetre for both thumbs.
    pub above_pad: Option<(nightjar_policy::panel_follow::Rect, f32)>,
    pub(super) outside_picture: Vec<u64>,
    /// See [`TouchConfig::scroll_run_on`].
    pub(super) scroll_run_on: Option<f32>,
    /// The clicks, wheel turns, keys and controller events counted so far.
    presses: u64,
    pub last_pad_state: VirtualGamepadState,
    pub last_pad_sent: bool,
    /// The PC knows the on-screen controller as player one's with a gyro.
    onscreen_motion_announced: bool,
    pub osc_was_active: bool,
    #[cfg(any(target_os = "ios", test))]
    pub(super) keyboard_pan: Option<super::text_field::KeyboardPan>,
    pub zoom_scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    /// iPhone and iPad: the picture is on a connected monitor, and this screen is its touchpad.
    pub on_monitor: bool,
    /// Last rendered (adjusted) video rect and render output size written by `render_flip`.
    pub last_video_rect: Option<(SDL_FRect, (i32, i32))>,
    /// Last egui zoom factor synced from `overlay.rs` so OSC hit-testing matches drawing 1:1.
    pub ui_zoom_factor: f32,
    /// Per-frame cached iOS safe-area insets in window points (avoids repeated ObjC queries).
    pub cached_safe_insets: SafeInsets,
    pub has_cached_safe_insets: bool,
    /// Whether the window may turn upright during the stream, on an iPhone Duo.
    pub turn_lock: super::orientation::TurnLock,
    /// Insets in window points for the pane below an active fold, where the on-screen
    /// controls go (`nightjar_policy::panel_follow::pane_below_fold`).
    pub controls_pane: Option<SafeInsets>,
    /// iPhone Duo: since when the stream is without the focus (`Streaming::keep_focus_on_duo`).
    pub unfocused_since: Option<std::time::Instant>,
    /// The screen is turned all the way up for HDR (`Streaming::follow_monitor`).
    pub brightness_boosted: bool,
    /// When the app last came back to the front (`Streaming::reconnect_plan`).
    pub resumed_at: Option<std::time::Instant>,
    /// Reusable scratch buffer for `TouchStateMachine` output actions (zero alloc per motion).
    pub touch_actions_scratch: Vec<TouchAction>,
    pub pending_gestures: Vec<FingerTapAction>,
    /// Where the last finger tap was, in window points, for its right click (Windows and Linux).
    pub tapped_at: Option<(f32, f32)>,
    pub pcm_ring: Arc<SpscPcmRing>,
    pub audio_haptics_dsp: AudioHapticsDsp,
    pub rumble_mixer: RumblePriorityMixer,
    pub audio_haptics_was_enabled: bool,
    /// The device itself plays the game's rumble, which goes on until it is stopped.
    device_rumbling: bool,
    pub audio_haptics_prev_target: OutputTarget,
    /// Last applied iOS `AVAudioSession` `(with_mic, allow_bluetooth)` configuration.
    pub ios_audio_mic_state: Option<(bool, bool)>,
    pub last_tick_ms: u64,
    pub last_motion_ms: u64,
    /// The PC has a reading of the device's gyro that no zero has ended yet.
    device_turning: bool,
    pub last_audio_route_gen: u64,
    /// Last `ios_bridge::audio_route_generation()` forwarded to the active iOS microphone while
    /// audio was not interrupted, so a route change or interruption end always reopens recording.
    pub last_mic_route_gen: u64,
    /// Most recent active physical controller bitmask observed on this stream, preserved when
    /// `raise_all_keys` flushes the virtual pad without a direct `&Gamepads` handle.
    pub last_active_pads_mask: u16,
}

impl Default for MobileRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl MobileRuntime {
    pub fn new() -> Self {
        Self {
            shortcuts: None,
            touch_sm: TouchStateMachine::new(),
            touch_move_rest: (0.0, 0.0),
            pad_runtime: OnScreenPadRuntime::new(),
            #[cfg(target_os = "ios")]
            awaiting_picture: false,
            #[cfg(target_os = "ios")]
            retry_mouse: false,
            #[cfg(target_os = "ios")]
            resize_at: None,
            game_pads: None,
            pad_layout_landscape: PadLayout::default_landscape(),
            pad_layout_portrait: PadLayout::default_portrait(),
            pad_layout_below: std::array::from_fn(|_| PadLayout::default_below()),
            above_pad: None,
            outside_picture: Vec::new(),
            scroll_run_on: None,
            presses: 0,
            last_pad_state: VirtualGamepadState::default(),
            last_pad_sent: false,
            onscreen_motion_announced: false,
            osc_was_active: false,
            #[cfg(any(target_os = "ios", test))]
            keyboard_pan: None,
            zoom_scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            on_monitor: false,
            last_video_rect: None,
            ui_zoom_factor: 1.0,
            cached_safe_insets: SafeInsets::default(),
            has_cached_safe_insets: false,
            turn_lock: super::orientation::TurnLock::default(),
            controls_pane: None,
            unfocused_since: None,
            brightness_boosted: false,
            resumed_at: None,
            touch_actions_scratch: Vec::new(),
            pending_gestures: Vec::new(),
            tapped_at: None,
            pcm_ring: Arc::new(SpscPcmRing::new()),
            audio_haptics_dsp: AudioHapticsDsp::new(48_000, AudioHapticsConfig::default()),
            rumble_mixer: RumblePriorityMixer::new(),
            audio_haptics_was_enabled: false,
            device_rumbling: false,
            audio_haptics_prev_target: OutputTarget::Device,
            ios_audio_mic_state: None,
            last_tick_ms: 0,
            last_motion_ms: 0,
            device_turning: false,
            last_audio_route_gen: crate::ios_bridge::audio_route_generation(),
            last_mic_route_gen: crate::ios_bridge::audio_route_generation(),
            last_active_pads_mask: 0,
        }
    }

    pub fn active_layout(&self, portrait: bool) -> &PadLayout {
        if self.above_pad.is_some() {
            &self.pad_layout_below[usize::from(portrait)]
        } else if portrait {
            &self.pad_layout_portrait
        } else {
            &self.pad_layout_landscape
        }
    }

    pub fn active_layout_mut(&mut self, portrait: bool) -> &mut PadLayout {
        if self.above_pad.is_some() {
            &mut self.pad_layout_below[usize::from(portrait)]
        } else if portrait {
            &mut self.pad_layout_portrait
        } else {
            &mut self.pad_layout_landscape
        }
    }

    /// Split-borrows the virtual pad runtime alongside the active layout without cloning its `BTreeMap`.
    pub fn pad_parts_mut(&mut self, portrait: bool) -> (&mut OnScreenPadRuntime, &PadLayout) {
        let layout = if self.above_pad.is_some() {
            &self.pad_layout_below[usize::from(portrait)]
        } else if portrait {
            &self.pad_layout_portrait
        } else {
            &self.pad_layout_landscape
        };
        (&mut self.pad_runtime, layout)
    }

    /// Updates cached safe-area insets (in logical window points) from the per-frame iOS display
    /// query. Returns `true` when previously cached insets changed (e.g. 180° landscape rotation
    /// swapping the Dynamic Island / notch side without resizing the window) and invalidates
    /// `last_video_rect` so both rendering and touch hit-testing follow the new safe area.
    pub fn set_cached_safe_insets(&mut self, insets: SafeInsets) -> bool {
        let changed = self.has_cached_safe_insets && self.cached_safe_insets != insets;
        self.cached_safe_insets = insets;
        self.has_cached_safe_insets = true;
        if changed {
            self.last_video_rect = None;
        }
        changed
    }

    /// Returns cached iOS safe-area insets, falling back to [`SafeInsets::of_window`] on iOS if uncached.
    ///
    /// # Safety
    /// `window` must be null or a live `SDL_Window` on the main thread.
    pub unsafe fn safe_insets_for(&self, window: *mut SDL_Window) -> SafeInsets {
        if !cfg!(any(target_os = "ios", target_os = "tvos")) {
            return SafeInsets::default();
        }
        if self.has_cached_safe_insets {
            self.cached_safe_insets
        } else {
            // SAFETY: caller guarantees `window` is null or a live `SDL_Window` on the main thread.
            unsafe { SafeInsets::of_window(window) }
        }
    }

    /// iPhone Duo half open with the fold across the window: where the picture goes, in pixels
    /// (`panel_follow::picture_above_fold`). `None` in every other posture and on other devices.
    fn picture_above_fold(
        &self,
        picture: (i32, i32),
        area: (i32, i32),
        density: f32,
    ) -> Option<SDL_FRect> {
        let controls = self.controls_pane.filter(|_| self.has_cached_safe_insets)?;
        let safe = self.cached_safe_insets;
        let pane = nightjar_policy::panel_follow::Insets {
            top: safe.top * density,
            bottom: safe.bottom * density,
            left: safe.left * density,
            right: safe.right * density,
        };
        nightjar_policy::panel_follow::picture_above_fold(
            (picture.0 as f32, picture.1 as f32),
            (area.0 as f32, area.1 as f32),
            pane,
            controls.top * density,
        )
        .map(|r| SDL_FRect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        })
    }

    /// Rendering and input must agree even before the first frame after a fold.
    pub(super) fn video_rect(
        &self,
        picture: (i32, i32),
        area: (i32, i32),
        density: f32,
        safe: SafeInsets,
        settings: &Settings,
    ) -> SDL_FRect {
        if self.on_monitor {
            // The cutout, the fold, the keyboard and the picture's place are the device's own.
            return adjust_video_rect(
                super::viewport(picture, area, settings.video_scaling, false),
                area,
                SafeInsets::default(),
                1.0,
                false,
                false,
                0,
                0,
                self.zoom_scale,
                self.pan_x,
                self.pan_y,
            );
        }
        let above = self
            .above_pad
            .map(|(r, _)| SDL_FRect {
                x: (r.x * density).round(),
                y: (r.y * density).round(),
                w: (r.w * density).round(),
                h: (r.h * density).round(),
            })
            .or_else(|| self.picture_above_fold(picture, area, density));
        let base = above.unwrap_or_else(|| {
            super::viewport(
                picture,
                area,
                settings.video_scaling,
                settings.align_video_top,
            )
        });
        let fit = above.is_none()
            && (self.controls_pane.is_some()
                || effective_safe_area_fit(
                    cfg!(any(target_os = "ios", target_os = "tvos")) && settings.safe_area_fit,
                    settings.video_scaling,
                ));
        let dst = adjust_video_rect(
            base,
            area,
            safe,
            density,
            fit,
            settings.align_video_top,
            if self.above_pad.is_some() {
                0
            } else {
                settings.picture_position_x
            },
            if self.above_pad.is_some() {
                0
            } else {
                settings.picture_position_y
            },
            self.zoom_scale,
            self.pan_x,
            self.pan_y,
        );
        #[cfg(any(target_os = "ios", test))]
        if let Some(pan) = self.keyboard_pan {
            let mut dst = dst;
            pan.apply(&mut dst, area.1, density, safe.top, settings.flip_screen);
            return dst;
        }
        dst
    }

    /// Keeps where a frame placed its picture, for touches and the pen. A frame drawn without one
    /// is laid out over the whole window and keeps nothing: the frames before the first picture
    /// are the last the renderer draws when video planes show the stream, and every touch would
    /// land beside a letterboxed picture. Without a kept place, touches work it out themselves.
    pub(super) fn keep_video_rect(
        &mut self,
        picture: (i32, i32),
        rect: SDL_FRect,
        area: (i32, i32),
    ) {
        self.last_video_rect = (picture.0 > 0 && picture.1 > 0).then_some((rect, area));
    }

    /// SDL rotates the picture about its own centre. On a half-open phone the window
    /// centre is on the fold, so mirroring about it would send touches into the gamepad.
    pub(super) fn flipped_touch(&self, vp: VideoViewport, x: f32, y: f32) -> (f32, f32) {
        (2.0 * vp.x + vp.w - x, 2.0 * vp.y + vp.h - y)
    }

    /// Where the picture lies on this screen for a Pencil or an absolute mouse, of its place `rect`
    /// in the picture's output `area`: on a monitor the whole screen (`surface`, in pixels) stands
    /// for the whole monitor.
    pub(super) fn picture_on_surface(
        &self,
        (rect, area): (SDL_FRect, (i32, i32)),
        surface: (i32, i32),
    ) -> (SDL_FRect, (i32, i32)) {
        if !self.on_monitor {
            return (rect, area);
        }
        let (x, y, w, h) = nightjar_policy::monitor_output::on_surface(
            (rect.x, rect.y, rect.w, rect.h),
            area,
            (surface.0 as f32, surface.1 as f32),
        );
        (SDL_FRect { x, y, w, h }, surface)
    }

    /// Builds a normalized [`VideoViewport`] from the cached adjusted video rectangle, falling back
    /// to `fallback` or the full window if no frame has been rendered yet.
    pub fn video_viewport(
        &self,
        fallback: Option<(SDL_FRect, (i32, i32))>,
        window_size: (f32, f32),
    ) -> VideoViewport {
        let (rect, area) = self.last_video_rect.or(fallback).unwrap_or((
            SDL_FRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            (1, 1),
        ));
        let area_w = area.0.max(1) as f32;
        let area_h = area.1.max(1) as f32;
        VideoViewport {
            x: rect.x / area_w,
            y: rect.y / area_h,
            w: rect.w / area_w,
            h: rect.h / area_h,
            window_w: window_size.0.max(1.0),
            window_h: window_size.1.max(1.0),
        }
    }

    pub fn touch_config(
        &self,
        settings: &Settings,
        host_supports_multi_touch: bool,
    ) -> TouchConfig {
        let mode = self
            .shortcuts
            .as_ref()
            .map_or(settings.touch_mode, |p| p.state.touch);
        let tap_claimed = self.shortcuts.as_ref().is_some_and(|p| {
            p.state.panel.enabled()
                && p.state.panel.gesture == nightjar_policy::shortcut_panel::Gesture::Three
        });
        TouchConfig {
            mode: if self.on_monitor {
                nightjar_policy::monitor_output::touch_mode(mode)
            } else {
                mode
            },
            sensitivity: nightjar_policy::touch_modes::touch_sensitivity(settings.mouse_speed),
            pinch_to_zoom: settings.pinch_to_zoom,
            three_finger_tap: if tap_claimed {
                FingerTapAction::None
            } else {
                settings.three_finger_tap
            },
            four_finger_tap: settings.four_finger_tap,
            host_supports_multi_touch,
            scroll_run_on: self.scroll_run_on,
        }
    }

    pub fn touch_config_for_source(
        &self,
        settings: &Settings,
        host_supports_multi_touch: bool,
        is_pen: bool,
    ) -> TouchConfig {
        use nightjar_policy::touch_modes::TouchMode;
        let mut cfg = self.touch_config(settings, host_supports_multi_touch);
        if is_pen
            && !host_supports_multi_touch
            && cfg.mode == TouchMode::Off
            && self.shortcuts.is_some()
        {
            cfg.mode = if self.on_monitor {
                nightjar_policy::monitor_output::touch_mode(TouchMode::Direct)
            } else {
                TouchMode::Direct
            };
        }
        cfg
    }

    pub fn finger_tap_actions(
        &self,
        settings: &Settings,
    ) -> nightjar_policy::finger_taps::TapActions {
        let mut actions = super::finger_taps::actions(settings);
        if self.shortcuts.as_ref().is_some_and(|p| {
            p.state.panel.enabled()
                && p.state.panel.gesture == nightjar_policy::shortcut_panel::Gesture::Three
        }) {
            actions.three = FingerTapAction::None;
        }
        actions
    }

    /// Dispatches one Apple Pencil squeeze or double-tap event. Returns `(redraw, reset_fingers)`.
    pub fn dispatch_pencil_event(
        &mut self,
        allowed: bool,
        squeeze: bool,
        hover: Option<[f32; 2]>,
        now: u64,
    ) -> (bool, bool) {
        if !allowed {
            return (false, false);
        }
        let mut reset = false;
        let click = self.shortcuts.as_mut().is_none_or(|panel| {
            panel.active = true;
            let mode = panel.state.touch;
            let popup = panel.state.popup;
            let click = panel.state.pencil(squeeze, hover, now);
            reset |= mode != panel.state.touch || popup != panel.state.popup;
            click
        });
        if click {
            self.pending_gestures.push(FingerTapAction::RightClick);
        }
        (reset, reset)
    }

    /// A scroll that runs on ends with any other input, and when the stream is no longer in front.
    pub(super) fn heed_other_input(&mut self, presses: u64, focused: bool) {
        if std::mem::replace(&mut self.presses, presses) != presses || !focused {
            self.touch_sm.stop_scroll();
        }
    }

    /// A finger on the black beside the picture: it only stops a scroll that runs on.
    pub(super) fn touch_beside_picture(&mut self, finger: u64) {
        self.touch_sm.stop_scroll();
        self.outside_picture.push(finger);
    }

    /// Direct mode in the shared gesture engine inverts zoom assuming a plain
    /// viewport. Here the displayed viewport already includes zoom and pan.
    #[cfg(any(target_os = "ios", test))]
    pub(super) fn map_direct_touch(
        &self,
        config: &TouchConfig,
        vp: VideoViewport,
        point: (f32, f32),
        actions: &mut [TouchAction],
    ) {
        if self.touch_sm.zoom_state().0 > 1.01
            && TouchStateMachine::effective_mode(config)
                == nightjar_policy::touch_modes::TouchMode::Direct
        {
            for action in actions {
                if let TouchAction::AbsoluteMouse { nx, ny } = action {
                    (*nx, *ny) = vp.to_video_norm(point.0, point.1);
                }
            }
        }
    }

    /// Lets go of every finger and button (e.g. on background / menu open).
    pub(super) fn reset_touch(&mut self, out: &mut Vec<TouchAction>) -> bool {
        // A centred stick owns a finger even when its report is neutral. Drop its old
        // origin on rotation/fold, but only send a release if the PC needs one.
        let flush_pad =
            self.pad_runtime.state != VirtualGamepadState::default() || self.last_pad_sent;
        self.pad_runtime.clear();
        self.touch_sm.reset_contacts(out);
        self.outside_picture.clear();
        self.touch_move_rest = (0.0, 0.0);
        flush_pad
    }

    /// Touch configuration for Linux/Windows Direct-mouse fallback when the host lacks native
    /// multi-touch. Three- and four-finger taps stay owned by `finger_taps::follow_taps`.
    pub fn desktop_direct_touch_config(
        settings: &Settings,
        scroll_run_on: Option<f32>,
    ) -> TouchConfig {
        TouchConfig {
            mode: nightjar_policy::touch_modes::TouchMode::Direct,
            sensitivity: nightjar_policy::touch_modes::touch_sensitivity(settings.mouse_speed),
            pinch_to_zoom: false,
            three_finger_tap: FingerTapAction::None,
            four_finger_tap: FingerTapAction::None,
            host_supports_multi_touch: false,
            scroll_run_on,
        }
    }

    /// Feeds one direct `SDL_EVENT_FINGER_*` event through the shared `TouchStateMachine` in
    /// Direct mouse mode for desktop hosts without native multi-touch.
    pub fn handle_desktop_direct_finger(
        &mut self,
        event: &SDL_Event,
        now_ms: u64,
        settings: &Settings,
        scroll_run_on: Option<f32>,
        vp: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        // SAFETY: caller passes only `SDL_EVENT_FINGER_*` events.
        let (kind, f) = unsafe { (SDL_EventType(event.r#type), event.tfinger) };
        let cfg = Self::desktop_direct_touch_config(settings, scroll_run_on);
        match kind {
            SDL_EVENT_FINGER_DOWN => {
                self.touch_sm
                    .finger_down(f.fingerID.0, f.x, f.y, now_ms, &cfg, vp, out);
            }
            SDL_EVENT_FINGER_MOTION => {
                self.touch_sm
                    .finger_move(f.fingerID.0, f.x, f.y, now_ms, &cfg, vp, out);
            }
            SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED => {
                let _ = self.touch_sm.finger_up(
                    f.fingerID.0,
                    f.x,
                    f.y,
                    now_ms,
                    kind == SDL_EVENT_FINGER_CANCELED,
                    &cfg,
                    out,
                );
            }
            _ => {}
        }
    }

    /// Advances pending tap button releases and flicked two-finger scroll momentum for the
    /// desktop Direct-mouse fallback.
    pub fn tick_desktop_direct(
        &mut self,
        now_ms: u64,
        settings: &Settings,
        scroll_run_on: Option<f32>,
        vp: VideoViewport,
        out: &mut Vec<TouchAction>,
    ) {
        let dt_ms = if self.last_tick_ms == 0 {
            16
        } else {
            now_ms.saturating_sub(self.last_tick_ms).min(100)
        };
        self.last_tick_ms = now_ms;
        let cfg = Self::desktop_direct_touch_config(settings, scroll_run_on);
        self.touch_sm.tick(now_ms, dt_ms, &cfg, vp, out);
    }

    /// Converts normalized `[0.0, 1.0]` video coordinates to Moonlight `send_mouse_position`
    /// `(x, y, ref_w, ref_h)` values.
    pub(super) fn absolute_mouse_ref(
        nx: f32,
        ny: f32,
        ref_size: (i16, i16),
    ) -> (i16, i16, i16, i16) {
        let rw = ref_size.0.max(1);
        let rh = ref_size.1.max(1);
        let ax = (nx.clamp(0.0, 1.0) * f32::from(rw - 1)).round() as i16;
        let ay = (ny.clamp(0.0, 1.0) * f32::from(rh - 1)).round() as i16;
        (ax, ay, rw, rh)
    }

    /// Dispatches a list of [`TouchAction`] values into the Moonlight [`InputQueue`].
    pub fn apply_touch_actions(
        &mut self,
        actions: &[TouchAction],
        ref_size: (i16, i16),
        q: &mut InputQueue,
    ) {
        for &action in actions {
            match action {
                TouchAction::RelativeMouse { dx, dy } => {
                    if let Some((x, y)) =
                        super::direct_motion::scale(&mut self.touch_move_rest, dx, dy, 1.0)
                    {
                        let _ = q.send_mouse_move(x, y);
                    }
                }
                TouchAction::AbsoluteMouse { nx, ny } => {
                    let (ax, ay, rw, rh) = Self::absolute_mouse_ref(nx, ny, ref_size);
                    let _ = q.send_mouse_position(ax, ay, rw, rh);
                }
                TouchAction::MouseButton { button, pressed } => {
                    let code = match button {
                        TouchMouseButton::Left => mouse_button::LEFT,
                        TouchMouseButton::Right => mouse_button::RIGHT,
                        TouchMouseButton::Middle => mouse_button::MIDDLE,
                    };
                    if !self
                        .shortcuts
                        .as_ref()
                        .is_some_and(|p| p.holds_button(code))
                    {
                        let _ = q.send_mouse_button(code, pressed);
                    }
                }
                TouchAction::Scroll { dx, dy } => {
                    let _ = q.send_wheel_turn(f64::from(dx), f64::from(dy));
                }
                TouchAction::ZoomPan {
                    scale,
                    pan_x,
                    pan_y,
                } => {
                    self.zoom_scale = scale;
                    self.pan_x = pan_x;
                    self.pan_y = pan_y;
                }
                TouchAction::Gesture(gesture) => {
                    self.pending_gestures.push(gesture);
                }
            }
        }
    }

    /// Merges virtual on-screen pad input with a physical gamepad report occupying slot 0 so
    /// virtual controls (e.g. `osc_only_l3_r3`) never clobber held physical buttons, triggers,
    /// or analog sticks with zeroes.
    pub fn merge_virtual_with_physical(
        virt: VirtualGamepadState,
        phys: crate::gamepad_types::Report,
    ) -> VirtualGamepadState {
        VirtualGamepadState {
            buttons: phys.buttons | virt.buttons,
            left_trigger: phys.lt.max(virt.left_trigger),
            right_trigger: phys.rt.max(virt.right_trigger),
            left_stick_x: if virt.left_stick_x != 0 {
                virt.left_stick_x
            } else {
                phys.ls.0
            },
            left_stick_y: if virt.left_stick_y != 0 {
                virt.left_stick_y
            } else {
                phys.ls.1
            },
            right_stick_x: if virt.right_stick_x != 0 {
                virt.right_stick_x
            } else {
                phys.rs.0
            },
            right_stick_y: if virt.right_stick_y != 0 {
                virt.right_stick_y
            } else {
                phys.rs.1
            },
        }
    }

    /// Snapshots the merged live physical state of any non-refused physical pad on host slot 0.
    pub fn physical_slot0_report(
        pads: &crate::gamepad::Gamepads,
        settings: &Settings,
    ) -> Option<crate::gamepad_types::Report> {
        let pad_settings = crate::gamepad_types::PadSettings::from(settings);
        let mut merged: Option<crate::gamepad_types::Report> = None;
        for pad in &pads.pads {
            if pad.slot() != Some(0) {
                continue;
            }
            let report = pad.preview(&pad.mapping, pad_settings);
            merged = Some(match merged {
                None => report,
                Some(acc) => crate::gamepad_types::Report {
                    buttons: acc.buttons | report.buttons,
                    lt: acc.lt.max(report.lt),
                    rt: acc.rt.max(report.rt),
                    ls: (
                        if report.ls.0 != 0 {
                            report.ls.0
                        } else {
                            acc.ls.0
                        },
                        if report.ls.1 != 0 {
                            report.ls.1
                        } else {
                            acc.ls.1
                        },
                    ),
                    rs: (
                        if report.rs.0 != 0 {
                            report.rs.0
                        } else {
                            acc.rs.0
                        },
                        if report.rs.1 != 0 {
                            report.rs.1
                        } else {
                            acc.rs.1
                        },
                    ),
                },
            });
        }
        merged
    }

    /// Tells the PC once that the on-screen controller has a gyro, while it is `shown` with the
    /// device's own. A controller that is player one announces itself and takes this one's place
    /// on the PC, so the on-screen one is new again after it left.
    pub fn announce_onscreen_motion(
        &mut self,
        shown: bool,
        pads: &crate::gamepad::Gamepads,
        q: &mut InputQueue,
    ) {
        if pads.has_player_one() {
            self.onscreen_motion_announced = false;
        } else if shown && !self.onscreen_motion_announced {
            self.onscreen_motion_announced = true;
            pads.announce_onscreen_motion(q);
            // An announced controller starts at rest on the PC; held controls go again.
            self.last_pad_state = VirtualGamepadState::default();
            self.last_pad_sent = false;
            self.flush_virtual_pad(pads.active_mask(), None, q);
        }
    }

    /// Sends updated virtual on-screen gamepad state to slot 0 if changed, merging with
    /// `phys_slot0` whenever a physical controller occupies slot 0 so it is never clobbered.
    pub fn flush_virtual_pad(
        &mut self,
        active_pads_mask: u16,
        phys_slot0: Option<crate::gamepad_types::Report>,
        q: &mut InputQueue,
    ) {
        let st = self.pad_runtime.state;
        let non_zero = st != VirtualGamepadState::default();
        if st != self.last_pad_state || (non_zero != self.last_pad_sent) {
            self.last_pad_state = st;
            self.last_pad_sent = non_zero;
            let out = match phys_slot0 {
                Some(phys) => Self::merge_virtual_with_physical(st, phys),
                None => st,
            };
            let mask = active_pads_mask | 1;
            let _ = q.send_controller(
                0,
                mask,
                out.buttons,
                out.left_trigger,
                out.right_trigger,
                (out.left_stick_x, out.left_stick_y),
                (out.right_stick_x, out.right_stick_y),
            );
        }
    }

    /// Whether the device itself plays the game's rumble now: no controller does, and
    /// **Vibration** is not off.
    fn device_plays_rumble(settings: &Settings, pads: &crate::gamepad::Gamepads) -> bool {
        !settings.rumble_feel.is_off()
            && device_rumbles(
                settings.device_haptics_fallback,
                pads.pads.iter().map(|pad| pad.rumble_supported()),
            )
    }

    /// The game's rumble, motor speeds 0-65535, for the device itself. A zero always ends what
    /// it plays, also when a controller has taken over since.
    pub fn host_rumble(
        &mut self,
        low: u16,
        high: u16,
        settings: &Settings,
        pads: &crate::gamepad::Gamepads,
    ) {
        use nightjar_policy::rumble::shape;
        let (low, high) = (
            shape(low, settings.rumble_feel),
            shape(high, settings.rumble_feel),
        );
        if (low != 0 || high != 0) && Self::device_plays_rumble(settings, pads) {
            self.device_rumbling = true;
            crate::ios_bridge::set_haptics_rumble(
                f32::from(low) / 65535.0,
                f32::from(high) / 65535.0,
            );
        } else {
            self.stop_host_rumble();
        }
    }

    fn stop_host_rumble(&mut self) {
        if std::mem::take(&mut self.device_rumbling) {
            crate::ios_bridge::set_haptics_rumble(0.0, 0.0);
        }
    }

    /// Returns true if host-authored device rumble is active or within its holdover cooldown.
    fn device_host_rumble_or_cooldown(&self, now_ms: u64) -> bool {
        self.rumble_mixer.is_device_authored_active(now_ms)
    }

    fn clear_controller_audio_haptics(&self, now_ms: u64, pads: &crate::gamepad::Gamepads) {
        let mut seen = 0u16;
        for pad in &pads.pads {
            let Some(slot) = pad.slot() else {
                continue;
            };
            let bit = 1u16 << u16::from(slot);
            if seen & bit != 0 {
                continue;
            }
            seen |= bit;
            if !self
                .rumble_mixer
                .is_authored_active(usize::from(slot), now_ms)
            {
                pads.rumble(u16::from(slot), 0, 0);
            }
        }
    }

    /// Advances momentum, Audio-to-Haptics DSP -> CoreHaptics / controllers, and CoreMotion gyro fallback.
    /// `device_gyro`: the device's gyro plays, for a controller without one and outside the menu.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        now_ms: u64,
        settings: &Settings,
        viewport: VideoViewport,
        ref_size: (i16, i16),
        host_supports_multi_touch: bool,
        device_gyro: bool,
        rumble_allowed: bool,
        pads: &crate::gamepad::Gamepads,
        q: &mut InputQueue,
    ) {
        let dt_ms = if self.last_tick_ms == 0 {
            16
        } else {
            now_ms.saturating_sub(self.last_tick_ms).min(100)
        };
        self.last_tick_ms = now_ms;
        self.last_active_pads_mask = pads.active_mask();

        // 1. Touch momentum, hold-then-drag press, and pending tap release pulses (reusing scratch buffer).
        let cfg = self.touch_config(settings, host_supports_multi_touch);
        let mut actions = std::mem::take(&mut self.touch_actions_scratch);
        actions.clear();
        let was_hold_dragging = self.touch_sm.hold_drag_active();
        self.touch_sm
            .tick(now_ms, dt_ms, &cfg, viewport, &mut actions);
        if !was_hold_dragging && self.touch_sm.hold_drag_active() && settings.osc_haptics {
            crate::ios_bridge::tap_haptic(0);
        }
        if !actions.is_empty() {
            self.apply_touch_actions(&actions, ref_size, q);
        }
        actions.clear();
        self.touch_actions_scratch = actions;

        // The menu, a pause, a lost connection, a controller that rumbles itself or Vibration off
        // end the device's rumble: the game's own stop may never come.
        if self.device_rumbling && !(rumble_allowed && Self::device_plays_rumble(settings, pads)) {
            self.stop_host_rumble();
        }

        // 2. Audio-to-Haptics DSP -> CoreHaptics device Taptic Engine and/or connected controllers.
        let haptics_active = settings.audio_haptics && rumble_allowed;
        if !haptics_active {
            if self.audio_haptics_was_enabled {
                self.audio_haptics_was_enabled = false;
                let host_busy = self.device_host_rumble_or_cooldown(now_ms);
                self.audio_haptics_dsp.reset();
                self.pcm_ring.clear();
                self.rumble_mixer.set_device_audio_amplitude(0);
                self.rumble_mixer.set_all_audio_haptics(0, 0);
                if !host_busy || !rumble_allowed {
                    crate::ios_bridge::set_haptics_rumble(0.0, 0.0);
                }
                if self.audio_haptics_prev_target.routes_to_controller() {
                    self.clear_controller_audio_haptics(now_ms, pads);
                }
            }
        } else {
            if self.audio_haptics_was_enabled
                && self.audio_haptics_prev_target != settings.audio_haptics_target
            {
                let host_busy = self.device_host_rumble_or_cooldown(now_ms);
                if self.audio_haptics_prev_target.routes_to_device()
                    && !settings.audio_haptics_target.routes_to_device()
                    && !host_busy
                {
                    self.rumble_mixer.set_device_audio_amplitude(0);
                    crate::ios_bridge::set_haptics_rumble(0.0, 0.0);
                }
                if self.audio_haptics_prev_target.routes_to_controller()
                    && !settings.audio_haptics_target.routes_to_controller()
                {
                    self.rumble_mixer.set_all_audio_haptics(0, 0);
                    self.clear_controller_audio_haptics(now_ms, pads);
                }
            }
            self.audio_haptics_was_enabled = true;
            self.audio_haptics_prev_target = settings.audio_haptics_target;
            let dsp_cfg = AudioHapticsConfig {
                enabled: true,
                scene: settings.audio_haptics_scene,
                target: settings.audio_haptics_target,
                intensity_pct: settings.audio_haptics_intensity.clamp(10, 200) as u16,
                ..AudioHapticsConfig::default()
            };
            self.audio_haptics_dsp.set_config(dsp_cfg);
            let mut samples = [0i16; 960];
            let (n, sample_rate) = self.pcm_ring.pop_into(&mut samples);
            if n > 0 {
                let frame = self
                    .audio_haptics_dsp
                    .process_mono(&samples[..n], sample_rate);
                let host_busy = self.device_host_rumble_or_cooldown(now_ms);
                self.rumble_mixer
                    .set_device_audio_amplitude(frame.device_amplitude);
                self.rumble_mixer
                    .set_all_audio_haptics(frame.gamepad_low, frame.gamepad_high);
                if settings.audio_haptics_target.routes_to_device() && !host_busy {
                    let eff = self.rumble_mixer.effective_device_amplitude(now_ms);
                    if eff == 0 {
                        crate::ios_bridge::set_haptics_rumble(0.0, 0.0);
                    } else {
                        let lo = f32::from(frame.gamepad_low) / 65535.0;
                        let hi = f32::from(frame.gamepad_high) / 65535.0;
                        crate::ios_bridge::set_haptics_rumble(lo, hi);
                    }
                }
                if settings.audio_haptics_target.routes_to_controller() {
                    let mut seen = 0u16;
                    for pad in &pads.pads {
                        let Some(slot) = pad.slot() else {
                            continue;
                        };
                        let bit = 1u16 << u16::from(slot);
                        if seen & bit != 0 {
                            continue;
                        }
                        seen |= bit;
                        if !self
                            .rumble_mixer
                            .is_authored_active(usize::from(slot), now_ms)
                        {
                            let (lo, hi) = self
                                .rumble_mixer
                                .effective_motors(usize::from(slot), now_ms);
                            pads.rumble(u16::from(slot), lo, hi);
                        }
                    }
                }
            }
        }

        // 3. CoreMotion device gyro/accel fallback for grips without motion sensors.
        if !(device_gyro && settings.gamepad_motion_fallback && settings.controller_motion) {
            if std::mem::take(&mut self.device_turning) {
                // The game would go on turning with the last reading.
                let _ = q.send_controller_motion(0, motion_type::GYRO, 0.0, 0.0, 0.0);
            }
        } else if now_ms.saturating_sub(self.last_motion_ms) >= 10 {
            self.last_motion_ms = now_ms;
            if let Some(motion) = crate::ios_bridge::read_device_motion() {
                self.device_turning = true;
                let (gyro, accel) = as_controller_motion(motion);
                let _ = q.send_controller_motion(0, motion_type::GYRO, gyro[0], gyro[1], gyro[2]);
                let _ =
                    q.send_controller_motion(0, motion_type::ACCEL, accel[0], accel[1], accel[2]);
            }
        }
    }

    /// Computes normalized [`PadBounds`] inside `window_size` respecting `safe` insets.
    pub fn pad_bounds(window_size: (f32, f32), safe: SafeInsets) -> PadBounds {
        PadBounds {
            x: safe.left,
            below_mm: 0.,
            y: safe.top,
            w: (window_size.0 - safe.left - safe.right).max(1.0),
            h: (window_size.1 - safe.top - safe.bottom).max(1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::input::packets::InputWire;

    /// The Control Center opens while the phone itself steers: one zero ends the turn.
    #[test]
    fn the_phones_gyro_comes_to_rest_with_the_menu() {
        let mut mobile = MobileRuntime::new();
        let pads = crate::gamepad::Gamepads::default();
        let mut q = InputQueue::new(&nightjar_core::control::HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        let empty = q.len();
        let mut tick = |mobile: &mut MobileRuntime, now_ms, device_gyro| {
            mobile.tick(
                now_ms,
                &Settings {
                    gamepad_motion_fallback: true,
                    ..Default::default()
                },
                VideoViewport::default(),
                (1920, 1080),
                false,
                device_gyro,
                true,
                &pads,
                &mut q,
            );
            q.len()
        };
        mobile.device_turning = true;
        assert_eq!(tick(&mut mobile, 100, true), empty, "still playing");
        assert_eq!(tick(&mut mobile, 120, false), empty + 1);
        assert_eq!(tick(&mut mobile, 140, false), empty + 1, "said once");
    }

    /// The device's rumble goes on until it is stopped, and the game's stop may never come or
    /// belong to a controller by then.
    #[test]
    fn the_phones_rumble_ends_with_whatever_ends_the_controllers() {
        use nightjar_policy::rumble::RumbleFeel;
        let pads = crate::gamepad::Gamepads::default();
        let mut q = InputQueue::new(&nightjar_core::control::HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        });
        let on = Settings {
            device_haptics_fallback: true,
            rumble_feel: RumbleFeel::Standard,
            ..Default::default()
        };
        let off = Settings {
            rumble_feel: RumbleFeel::Off,
            ..on.clone()
        };
        // As when a controller that rumbles itself takes over.
        let taken_over = Settings {
            device_haptics_fallback: false,
            ..on.clone()
        };
        let mut mobile = MobileRuntime::new();
        let mut tick = |mobile: &mut MobileRuntime, settings: &Settings, allowed| {
            mobile.tick(
                100,
                settings,
                VideoViewport::default(),
                (1920, 1080),
                false,
                false,
                allowed,
                &pads,
                &mut q,
            );
            mobile.device_rumbling
        };
        for (settings, allowed) in [(&on, false), (&off, true), (&taken_over, true)] {
            mobile.host_rumble(30_000, 0, &on, &pads);
            assert!(tick(&mut mobile, &on, true), "it plays on in the game");
            assert!(!tick(&mut mobile, settings, allowed));
        }
        // The game's stop counts whoever plays now, and Off starts nothing.
        mobile.host_rumble(30_000, 0, &on, &pads);
        mobile.host_rumble(0, 0, &taken_over, &pads);
        assert!(!mobile.device_rumbling);
        mobile.host_rumble(30_000, 0, &off, &pads);
        assert!(!mobile.device_rumbling);
    }

    /// "when no rumble-capable controller is connected": a controller without motors leaves the
    /// rumble to the phone.
    #[test]
    fn the_phone_rumbles_unless_a_controller_can() {
        assert!(device_rumbles(true, [].into_iter()));
        assert!(device_rumbles(true, [false, false].into_iter()));
        assert!(!device_rumbles(true, [false, true].into_iter()));
        assert!(!device_rumbles(false, [].into_iter()));
    }

    #[test]
    fn folding_releases_even_a_centred_stick_and_keeps_controls_round() {
        use nightjar_policy::onscreen_pad::ControlId::LeftStick;
        let mut mobile = MobileRuntime::new();
        let settings = Settings::default();
        for size in [
            (390., 844.),
            (320., 850.),
            (780., 840.),
            (840., 780.),
            (320., 850.),
        ] {
            let safe = SafeInsets {
                top: 24.,
                bottom: 20.,
                ..Default::default()
            };
            let bounds = MobileRuntime::pad_bounds(size, safe);
            let (pad, layout) = mobile.pad_parts_mut(size.1 > size.0);
            let (x, y, w, h) = bounds.control_rect(LeftStick, layout.controls[&LeftStick], 1.);
            assert_eq!(w, h);
            assert!(
                pad.touch_down(
                    7,
                    x,
                    y,
                    bounds,
                    layout,
                    1.,
                    false,
                    settings.osc_stick_mode,
                    8,
                    false
                )
                .0
            );
            assert!(pad.is_pressed(LeftStick));
            assert!(!mobile.reset_touch(&mut Vec::new()));
            assert!(!mobile.pad_runtime.is_pressed(LeftStick));
            assert!(!mobile.pad_runtime.left_stick.active);
        }
        mobile.last_pad_sent = true;
        assert!(mobile.reset_touch(&mut Vec::new()));
    }

    #[test]
    fn lower_controls_have_their_own_layout_and_the_picture_owns_direct_touch() {
        let mut mobile = MobileRuntime::new();
        let original = mobile.active_layout(false).clone();
        let area = (1800, 1800);
        let settings = Settings {
            picture_position_y: 1000,
            ..Settings::default()
        };
        let (rect, _) = nightjar_policy::panel_follow::controls_below(
            (900., 900.),
            Default::default(),
            None,
            (16., 9.),
            6.,
        )
        .unwrap();
        mobile.above_pad = Some((rect, 6.));
        let video = mobile.video_rect((1920, 1080), area, 2., SafeInsets::default(), &settings);
        assert_eq!((video.x, video.y, video.w, video.h), (0., 0., 1800., 1013.));
        let vp = mobile.video_viewport(Some((video, area)), (900., 900.));
        assert_eq!(vp.to_video_norm(0.5, vp.h / 2.), (0.5, 0.5));
        mobile.active_layout_mut(false).controls.clear();
        assert!(!mobile.active_layout(true).controls.is_empty());
        assert!(mobile.active_layout(false).controls.is_empty());
        mobile.above_pad = None;
        assert_eq!(mobile.active_layout(false), &original);
    }

    #[test]
    fn half_open_touch_matches_the_picture_before_and_after_a_redraw() {
        let mut mobile = MobileRuntime::new();
        let area = (1200, 1800);
        let safe = SafeInsets {
            bottom: 470.0,
            ..Default::default()
        };
        mobile.set_cached_safe_insets(safe);
        mobile.controls_pane = Some(SafeInsets {
            top: 470.0,
            ..Default::default()
        });
        let rect = mobile.video_rect((1920, 1080), area, 2.0, safe, &Settings::default());
        let before = mobile.video_viewport(Some((rect, area)), (600.0, 900.0));
        mobile.last_video_rect = Some((rect, area));
        assert_eq!(before, mobile.video_viewport(None, (600.0, 900.0)));
        assert!(before.y + before.h < 0.5);
        let (x, y) = mobile.flipped_touch(before, before.x, before.y);
        assert!((x - before.x - before.w).abs() < 0.0001);
        assert!((y - before.y - before.h).abs() < 0.0001);
        mobile.controls_pane = None;
        assert_eq!(
            mobile.flipped_touch(VideoViewport::default(), 0.25, 0.5),
            (0.75, 0.5)
        );
    }

    /// On video planes the renderer draws only the frames before the first picture. Their place,
    /// the whole window, was once kept for the stream, and touches missed a letterboxed picture.
    #[test]
    fn a_frame_without_a_picture_keeps_no_place_for_touches() {
        let mut mobile = MobileRuntime::new();
        let area = (1280, 800);
        let settings = Settings::default();
        let empty = mobile.video_rect((0, 0), area, 1.0, SafeInsets::default(), &settings);
        assert_eq!((empty.w, empty.h), (1280.0, 800.0));
        mobile.keep_video_rect((0, 0), empty, area);
        // A touch then works out the letterboxed picture's place itself.
        let rect = mobile.video_rect((1920, 1080), area, 1.0, SafeInsets::default(), &settings);
        let shown = mobile.video_viewport(Some((rect, area)), (1280.0, 800.0));
        assert_eq!((shown.y, shown.h), (0.05, 0.9));
        // A drawn picture's place is kept, and goes with the picture.
        mobile.keep_video_rect((1920, 1080), rect, area);
        assert_eq!(shown, mobile.video_viewport(None, (1280.0, 800.0)));
        mobile.keep_video_rect((0, 0), empty, area);
        assert!(mobile.last_video_rect.is_none());
    }

    #[test]
    fn safe_area_fit_keeps_the_picture_at_the_top_when_asked() {
        let base = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 2048.0,
            h: 1152.0,
        };
        let safe = SafeInsets {
            top: 12.0,
            bottom: 10.0,
            left: 0.0,
            right: 0.0,
        };
        let y = |top| {
            adjust_video_rect(
                base,
                (2048, 1536),
                safe,
                2.0,
                true,
                top,
                0,
                0,
                1.0,
                0.0,
                0.0,
            )
            .y
        };
        assert_eq!(y(true), 24.0);
        assert_eq!(y(false), 24.0 + (1536.0 - 44.0 - 1152.0) / 2.0);
    }

    #[test]
    fn adjust_video_rect_applies_safe_area_offset_and_zoom() {
        let base = SDL_FRect {
            x: 0.0,
            y: 0.0,
            w: 2532.0,
            h: 1170.0,
        };
        let safe = SafeInsets {
            top: 0.0,
            bottom: 21.0,
            left: 59.0,
            right: 59.0,
        };
        let fitted = adjust_video_rect(
            base,
            (2532, 1170),
            safe,
            3.0,
            true,
            false,
            0,
            0,
            1.0,
            0.0,
            0.0,
        );
        assert!(fitted.x >= 59.0 * 3.0 - 0.5);
        assert!(fitted.w <= 2532.0 - 118.0 * 3.0 + 1.0);

        let zoomed = adjust_video_rect(
            base,
            (2532, 1170),
            SafeInsets::default(),
            3.0,
            false,
            false,
            0,
            0,
            2.0,
            0.0,
            0.0,
        );
        assert!((zoomed.w - base.w * 2.0).abs() < 1.0);
        assert!(effective_safe_area_fit(
            true,
            crate::config::VideoScaling::Fit
        ));
        assert!(!effective_safe_area_fit(
            true,
            crate::config::VideoScaling::Fill
        ));
        assert!(!effective_safe_area_fit(
            true,
            crate::config::VideoScaling::Stretch
        ));
        assert!(!effective_safe_area_fit(
            true,
            crate::config::VideoScaling::Native
        ));
        assert!(!effective_safe_area_fit(
            false,
            crate::config::VideoScaling::Fit
        ));
    }

    #[test]
    fn changing_safe_insets_without_resize_invalidates_cached_video_rect() {
        let mut mobile = MobileRuntime::new();
        let rect = SDL_FRect {
            x: 100.0,
            y: 0.0,
            w: 2200.0,
            h: 1170.0,
        };
        mobile.keep_video_rect((1920, 1080), rect, (2532, 1170));

        let left_notch = SafeInsets {
            top: 0.0,
            bottom: 21.0,
            left: 59.0,
            right: 0.0,
        };
        // Initial population seeds the cache without falsely flagging a change.
        assert!(!mobile.set_cached_safe_insets(left_notch));
        assert!(mobile.last_video_rect.is_some());
        // Identical insets keep the cached rect untouched.
        assert!(!mobile.set_cached_safe_insets(left_notch));
        assert!(mobile.last_video_rect.is_some());

        // 180° landscape flip swaps left/right safe-area margins without changing window dimensions.
        let right_notch = SafeInsets {
            top: 0.0,
            bottom: 21.0,
            left: 0.0,
            right: 59.0,
        };
        assert!(mobile.set_cached_safe_insets(right_notch));
        assert!(
            mobile.last_video_rect.is_none(),
            "stale video rect from the previous notch side must be invalidated"
        );
    }

    fn rubylight_queue() -> InputQueue {
        let mut q = InputQueue::new(&nightjar_core::control::HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        });
        // The packet that opens every stream's input.
        q.drain(std::time::Instant::now(), false, &mut Vec::new());
        q
    }

    /// What the PC gets for touch movement of `(dx, dy)`, one entry per packet.
    fn moves_sent(
        mobile: &mut MobileRuntime,
        q: &mut InputQueue,
        d: &[(f32, f32)],
    ) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        for &(dx, dy) in d {
            mobile.apply_touch_actions(&[TouchAction::RelativeMouse { dx, dy }], (1920, 1080), q);
            q.drain(std::time::Instant::now(), false, &mut packets);
        }
        packets.into_iter().map(|p| p.data).collect()
    }

    /// At 25 percent mouse speed one point of a slow finger is a quarter of a step.
    #[test]
    fn slow_touch_movement_adds_up() {
        use nightjar_core::input::packets::InputEvent::MouseMove;
        let mut mobile = MobileRuntime::new();
        let mut q = rubylight_queue();
        let step = |dx, dy| MouseMove { dx, dy }.encode(true);
        let sent = moves_sent(&mut mobile, &mut q, &[(0.25, -0.5); 40]);
        // Every second event completes a step upwards, every fourth one to the right.
        assert_eq!(sent.len(), 20);
        for pair in sent.chunks(2) {
            assert_eq!(pair, [step(0, -1), step(1, -1)]);
        }
        // Back and forth ends where it began.
        assert!(moves_sent(&mut mobile, &mut q, &[(0.75, 0.0), (-0.75, 0.0)].repeat(4)).is_empty());
        // What was left over does not move the pointer after the menu or another app was open.
        assert!(moves_sent(&mut mobile, &mut q, &[(0.75, 0.75)]).is_empty());
        mobile.reset_touch(&mut Vec::new());
        assert!(moves_sent(&mut mobile, &mut q, &[(0.5, 0.5)]).is_empty());
    }

    #[test]
    fn a_click_a_lost_focus_and_a_touch_beside_the_picture_end_a_scroll() {
        let (vp, settings) = (VideoViewport::default(), Settings::default());
        type Way = fn(&mut MobileRuntime);
        let ways: [(&str, Way); 4] = [
            ("a tick", |m| m.heed_other_input(7, true)),
            ("a click", |m| m.heed_other_input(8, true)),
            ("the focus", |m| m.heed_other_input(7, false)),
            ("beside", |m| m.touch_beside_picture(9)),
        ];
        for (name, way) in ways {
            let mut mobile = MobileRuntime::new();
            mobile.heed_other_input(7, true);
            mobile.scroll_run_on = Some(30.0);
            let cfg = mobile.touch_config(&settings, false);
            let (sm, mut out) = (&mut mobile.touch_sm, Vec::new());
            for finger in [1, 2] {
                sm.finger_down(finger, 0.5, 0.8, 90, &cfg, vp, &mut out);
            }
            for step in 1..=20 {
                let (y, now) = (0.8 - 0.01 * step as f32, 90 + 8 * step);
                for finger in [1, 2] {
                    sm.finger_move(finger, 0.5, y, now, &cfg, vp, &mut out);
                }
            }
            for finger in [1, 2] {
                sm.finger_up(finger, 0.5, 0.6, 252, false, &cfg, &mut out);
            }
            way(&mut mobile);
            out.clear();
            mobile.touch_sm.tick(268, 16, &cfg, vp, &mut out);
            assert_eq!(out.is_empty(), name != "a tick", "{name}: {out:?}");
        }
    }

    /// Two fingers that move slowly scroll as far as ones that move the same way fast.
    #[test]
    fn slow_two_finger_scrolling_adds_up() {
        use nightjar_core::input::packets::InputEvent::Scroll;
        let mut mobile = MobileRuntime::new();
        let mut q = rubylight_queue();
        let mut packets = Vec::new();
        // A tenth of a point per event, as `TouchStateMachine` scales it: 25 points in all.
        for _ in 0..250 {
            let action = TouchAction::Scroll { dx: 0.0, dy: 0.004 };
            mobile.apply_touch_actions(&[action], (1920, 1080), &mut q);
            q.drain(std::time::Instant::now(), false, &mut packets);
        }
        let step = Scroll { amount: 1 }.encode(true);
        assert_eq!(packets.len(), 120, "one click of the wheel");
        assert!(packets.iter().all(|p| p.data == step));
    }

    #[test]
    fn merge_virtual_with_physical_preserves_slot0_state() {
        let phys = crate::gamepad_types::Report {
            buttons: 0x0010,
            lt: 120,
            rt: 200,
            ls: (12_000, -8_000),
            rs: (-4_000, 6_000),
        };
        let virt = VirtualGamepadState {
            buttons: 0x0040,
            ..Default::default()
        };
        let merged = MobileRuntime::merge_virtual_with_physical(virt, phys);
        assert_eq!(merged.buttons, 0x0050);
        assert_eq!(merged.left_trigger, 120);
        assert_eq!(merged.right_trigger, 200);
        assert_eq!((merged.left_stick_x, merged.left_stick_y), (12_000, -8_000));
        assert_eq!(
            (merged.right_stick_x, merged.right_stick_y),
            (-4_000, 6_000)
        );

        // Releasing virtual input restores physical state cleanly rather than zeroing slot 0.
        let released =
            MobileRuntime::merge_virtual_with_physical(VirtualGamepadState::default(), phys);
        assert_eq!(released.buttons, 0x0010);
        assert_eq!(released.right_trigger, 200);
        assert_eq!(
            (released.left_stick_x, released.left_stick_y),
            (12_000, -8_000)
        );
    }

    /// nightjar#235: the PC plugged an Xbox controller for the on-screen one and dropped the
    /// phone's motion, as nothing had told it of a gyro.
    #[test]
    fn the_onscreen_controller_arrives_once_with_the_phones_gyro() {
        use nightjar_core::input::packets::{capability, magic};
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        let caps = nightjar_core::control::HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        };
        let mut q = InputQueue::new(&caps);
        // The type and capabilities of each arrival waiting in the queue.
        let arrivals = |q: &mut InputQueue| {
            let mut out = Vec::new();
            q.poll(std::time::Instant::now(), false, &mut out);
            out.iter()
                .map(|p| &p.data)
                .filter(|d| {
                    u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::CONTROLLER_ARRIVAL
                })
                .map(|d| (d[8], d[9], u16::from_le_bytes([d[10], d[11]])))
                .collect::<Vec<_>>()
        };
        let motion = capability::ACCEL | capability::GYRO;
        let playstation = (0, crate::gamepad_types::CTYPE_PS, motion);

        let mut mobile = MobileRuntime::new();
        let mut pads = crate::gamepad::Gamepads::default();
        mobile.announce_onscreen_motion(false, &pads, &mut q);
        assert!(arrivals(&mut q).is_empty(), "hidden, or without the gyro");
        mobile.announce_onscreen_motion(true, &pads, &mut q);
        mobile.announce_onscreen_motion(true, &pads, &mut q);
        assert_eq!(arrivals(&mut q), [playstation]);

        // One player keeps player one in the mask with no controller connected.
        pads.configure(&Settings {
            multi_controller: false,
            ..Default::default()
        });
        let mut mobile = MobileRuntime::new();
        mobile.announce_onscreen_motion(true, &pads, &mut q);
        assert_eq!(arrivals(&mut q), [playstation]);

        // Pinned to Xbox there is no motion to announce.
        pads.configure(&Settings {
            emulated_controller: "vhf_xbox_one".into(),
            ..Default::default()
        });
        let mut mobile = MobileRuntime::new();
        mobile.announce_onscreen_motion(true, &pads, &mut q);
        assert!(arrivals(&mut q).is_empty());
    }

    /// nightjar#235: the phone's axes went to the PC as they were, so sideways a turn to the side
    /// tipped the view, and gravity pointed the wrong way.
    #[test]
    fn the_phones_motion_follows_the_way_it_is_held() {
        let motion = |gyro, accel, rotation| crate::ios_bridge::DeviceMotion {
            gyro,
            accel,
            rotation,
        };
        let turn = std::f32::consts::PI;
        // Flat on a table: a controller there is held up along its Y axis, turned or not.
        for rotation in 0..4 {
            let flat = as_controller_motion(motion([0.0; 3], [0.0, 0.0, 9.8], rotation));
            assert_eq!(flat.1, [0.0, 9.8, 0.0], "{rotation}");
            // Turning it on the table turns the controller around the same axis.
            let spin = as_controller_motion(motion([0.0, 0.0, turn], [0.0; 3], rotation));
            assert_eq!(spin.0, [0.0, 180.0, 0.0], "{rotation}");
        }
        // Upright in front of the eyes, the top to the left: the screen's right is the phone's
        // bottom. Tilting the picture back is a turn around that axis, a controller's X.
        let tilt = as_controller_motion(motion([0.0, -turn, 0.0], [9.8, 0.0, 0.0], 1));
        assert_eq!(tilt.0, [180.0, 0.0, 0.0]);
        assert_eq!(tilt.1, [0.0, 0.0, -9.8], "up is away from the player");
        // The top to the right, both the other way around.
        let tilt = as_controller_motion(motion([0.0, turn, 0.0], [-9.8, 0.0, 0.0], 3));
        assert_eq!(tilt, ([180.0, 0.0, 0.0], [0.0, 0.0, -9.8]));
    }

    #[test]
    fn audio_haptics_disable_resets_dsp_ring_and_mixer() {
        let mut mobile = MobileRuntime::new();
        let mut settings = Settings {
            audio_haptics: true,
            audio_haptics_target: OutputTarget::Both,
            ..Settings::default()
        };
        mobile
            .pcm_ring
            .try_push_interleaved(&[20_000i16; 960], 1, 48_000);
        let pads = crate::gamepad::Gamepads::default();
        let mut q = InputQueue::new(&nightjar_core::control::HostCapabilities::default());
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            window_w: 844.0,
            window_h: 390.0,
        };
        mobile.tick(
            100,
            &settings,
            vp,
            (1920, 1080),
            false,
            false,
            true,
            &pads,
            &mut q,
        );
        assert!(mobile.audio_haptics_was_enabled);

        settings.audio_haptics = false;
        mobile
            .pcm_ring
            .try_push_interleaved(&[20_000i16; 240], 1, 48_000);
        mobile.tick(
            120,
            &settings,
            vp,
            (1920, 1080),
            false,
            false,
            true,
            &pads,
            &mut q,
        );
        assert!(!mobile.audio_haptics_was_enabled);
        assert_eq!(mobile.pcm_ring.buffered_len(), 0);
        assert_eq!(mobile.rumble_mixer.effective_device_amplitude(120), 0);
        assert_eq!(mobile.rumble_mixer.effective_motors(0, 120), (0, 0));
    }

    #[test]
    fn device_cooldown_query_does_not_mutate_audio_amplitude() {
        let mut mobile = MobileRuntime::new();
        assert!(!mobile.device_host_rumble_or_cooldown(100));
        // Must stay 0 instead of leaking a probe amplitude of 1.
        assert_eq!(mobile.rumble_mixer.effective_device_amplitude(100), 0);

        mobile.rumble_mixer.set_device_host_amplitude(180, 100);
        assert!(mobile.device_host_rumble_or_cooldown(100));
        mobile.rumble_mixer.set_device_host_amplitude(0, 120);
        assert!(
            mobile.device_host_rumble_or_cooldown(150),
            "within 150 ms cooldown"
        );
        assert!(
            !mobile.device_host_rumble_or_cooldown(300),
            "after cooldown expires"
        );
        assert_eq!(mobile.rumble_mixer.effective_device_amplitude(300), 0);
    }

    #[test]
    fn hold_drag_releases_left_button_on_every_exit_path() {
        use nightjar_core::input::packets::InputEvent::MouseButton;
        use nightjar_policy::touch_modes::TouchMode;

        let vp = VideoViewport::default();
        let pads = crate::gamepad::Gamepads::default();
        let button_packets = |q: &mut InputQueue| {
            let mut packets = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut packets);
            packets.into_iter().map(|p| p.data).collect::<Vec<_>>()
        };
        let down = MouseButton {
            button: mouse_button::LEFT,
            down: true,
        }
        .encode(true);
        let up = MouseButton {
            button: mouse_button::LEFT,
            down: false,
        }
        .encode(true);

        let ways = [
            "finger_cancel",
            "reset_touch",
            "reset_contacts",
            "mode_change_off",
            "mode_change_direct",
        ];
        for way in ways {
            let mut mobile = MobileRuntime::new();
            let mut settings = Settings {
                touch_mode: TouchMode::Trackpad,
                osc_haptics: false,
                ..Settings::default()
            };
            let mut q = rubylight_queue();
            let cfg = mobile.touch_config(&settings, false);
            let mut out = Vec::new();
            mobile
                .touch_sm
                .finger_down(1, 0.5, 0.5, 100, &cfg, vp, &mut out);
            mobile.apply_touch_actions(&out, (1920, 1080), &mut q);
            assert!(button_packets(&mut q).is_empty(), "{way}: down too early");

            mobile.tick(
                750,
                &settings,
                vp,
                (1920, 1080),
                false,
                false,
                true,
                &pads,
                &mut q,
            );
            assert_eq!(button_packets(&mut q), vec![down.clone()], "{way}: down");

            out.clear();
            match way {
                "finger_cancel" => {
                    mobile
                        .touch_sm
                        .finger_up(1, 0.5, 0.5, 800, true, &cfg, &mut out);
                    mobile.apply_touch_actions(&out, (1920, 1080), &mut q);
                }
                "reset_touch" => {
                    mobile.reset_touch(&mut out);
                    mobile.apply_touch_actions(&out, (1920, 1080), &mut q);
                }
                "reset_contacts" => {
                    mobile.touch_sm.reset_contacts(&mut out);
                    mobile.apply_touch_actions(&out, (1920, 1080), &mut q);
                }
                "mode_change_off" => {
                    settings.touch_mode = TouchMode::Off;
                    mobile.tick(
                        766,
                        &settings,
                        vp,
                        (1920, 1080),
                        false,
                        false,
                        true,
                        &pads,
                        &mut q,
                    );
                }
                "mode_change_direct" => {
                    settings.touch_mode = TouchMode::Direct;
                    mobile.tick(
                        766,
                        &settings,
                        vp,
                        (1920, 1080),
                        false,
                        false,
                        true,
                        &pads,
                        &mut q,
                    );
                }
                _ => unreachable!(),
            }
            assert_eq!(button_packets(&mut q), vec![up.clone()], "{way}: up");
        }
    }
}
