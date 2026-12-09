//! Mobile stream runtime helpers: touch input modes, virtual on-screen gamepad forwarding,
//! safe-area + picture-position + pinch-zoom viewport transforms, Audio-to-Haptics DSP bridge,
//! device rumble fallback, and CoreMotion gyro/accel fallback.

use std::sync::Arc;

use nightjar_core::input::packets::{motion_type, mouse_button};
use nightjar_core::input::InputQueue;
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
        #[cfg(target_os = "ios")]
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
pub fn effective_safe_area_fit(
    safe_area_fit: bool,
    scaling: crate::config::VideoScaling,
) -> bool {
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
            rect.y = st + (avail_h - nh) * 0.5;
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

/// Applies mobile cellular/metered bitrate capping when `mobile_bitrate_kbps > 0`.
pub fn cap_mobile_bitrate(requested_kbps: u32, mobile_cap_kbps: u32, is_mobile_or_metered: bool) -> u32 {
    if is_mobile_or_metered && mobile_cap_kbps > 0 {
        requested_kbps.min(mobile_cap_kbps)
    } else {
        requested_kbps
    }
}

/// Per-stream mobile touch, virtual gamepad, and audio-to-haptics state.
pub struct MobileRuntime {
    pub touch_sm: TouchStateMachine,
    pub pad_runtime: OnScreenPadRuntime,
    pub pad_layout_landscape: PadLayout,
    pub pad_layout_portrait: PadLayout,
    pub last_pad_state: VirtualGamepadState,
    pub last_pad_sent: bool,
    pub osc_was_active: bool,
    pub zoom_scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    /// Last rendered (adjusted) video rect and render output size written by `render_flip`.
    pub last_video_rect: Option<(SDL_FRect, (i32, i32))>,
    /// Last egui zoom factor synced from `overlay.rs` so OSC hit-testing matches drawing 1:1.
    pub ui_zoom_factor: f32,
    /// Per-frame cached iOS safe-area insets in window points (avoids repeated ObjC queries).
    pub cached_safe_insets: SafeInsets,
    pub has_cached_safe_insets: bool,
    /// Reusable scratch buffer for `TouchStateMachine` output actions (zero alloc per motion).
    pub touch_actions_scratch: Vec<TouchAction>,
    pub pending_gestures: Vec<FingerTapAction>,
    pub pcm_ring: Arc<SpscPcmRing>,
    pub audio_haptics_dsp: AudioHapticsDsp,
    pub rumble_mixer: RumblePriorityMixer,
    pub audio_haptics_was_enabled: bool,
    pub audio_haptics_prev_target: OutputTarget,
    /// Last applied iOS `AVAudioSession` `(with_mic, allow_bluetooth)` configuration.
    pub ios_audio_mic_state: Option<(bool, bool)>,
    pub last_tick_ms: u64,
    pub last_motion_ms: u64,
    pub last_audio_route_gen: u64,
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
            touch_sm: TouchStateMachine::new(),
            pad_runtime: OnScreenPadRuntime::new(),
            pad_layout_landscape: PadLayout::default_landscape(),
            pad_layout_portrait: PadLayout::default_portrait(),
            last_pad_state: VirtualGamepadState::default(),
            last_pad_sent: false,
            osc_was_active: false,
            zoom_scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            last_video_rect: None,
            ui_zoom_factor: 1.0,
            cached_safe_insets: SafeInsets::default(),
            has_cached_safe_insets: false,
            touch_actions_scratch: Vec::new(),
            pending_gestures: Vec::new(),
            pcm_ring: Arc::new(SpscPcmRing::new()),
            audio_haptics_dsp: AudioHapticsDsp::new(48_000, AudioHapticsConfig::default()),
            rumble_mixer: RumblePriorityMixer::new(),
            audio_haptics_was_enabled: false,
            audio_haptics_prev_target: OutputTarget::Device,
            ios_audio_mic_state: None,
            last_tick_ms: 0,
            last_motion_ms: 0,
            last_audio_route_gen: crate::ios_bridge::audio_route_generation(),
            last_active_pads_mask: 0,
        }
    }

    pub fn active_layout(&self, portrait: bool) -> &PadLayout {
        if portrait {
            &self.pad_layout_portrait
        } else {
            &self.pad_layout_landscape
        }
    }

    pub fn active_layout_mut(&mut self, portrait: bool) -> &mut PadLayout {
        if portrait {
            &mut self.pad_layout_portrait
        } else {
            &mut self.pad_layout_landscape
        }
    }

    /// Split-borrows the virtual pad runtime alongside the active layout without cloning its `BTreeMap`.
    pub fn pad_parts_mut(&mut self, portrait: bool) -> (&mut OnScreenPadRuntime, &PadLayout) {
        let layout = if portrait {
            &self.pad_layout_portrait
        } else {
            &self.pad_layout_landscape
        };
        (&mut self.pad_runtime, layout)
    }

    /// Updates cached safe-area insets (in logical window points) from the per-frame iOS display query.
    pub fn set_cached_safe_insets(&mut self, insets: SafeInsets) {
        self.cached_safe_insets = insets;
        self.has_cached_safe_insets = true;
    }

    /// Returns cached iOS safe-area insets, falling back to [`SafeInsets::of_window`] on iOS if uncached.
    ///
    /// # Safety
    /// `window` must be null or a live `SDL_Window` on the main thread.
    pub unsafe fn safe_insets_for(&self, window: *mut SDL_Window) -> SafeInsets {
        if !cfg!(target_os = "ios") {
            return SafeInsets::default();
        }
        if self.has_cached_safe_insets {
            self.cached_safe_insets
        } else {
            // SAFETY: caller guarantees `window` is null or a live `SDL_Window` on the main thread.
            unsafe { SafeInsets::of_window(window) }
        }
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

    pub fn touch_config(settings: &Settings, host_supports_multi_touch: bool) -> TouchConfig {
        TouchConfig {
            mode: settings.touch_mode,
            sensitivity: (settings.mouse_speed as f32 / 100.0).clamp(0.25, 3.0),
            pinch_to_zoom: settings.pinch_to_zoom,
            three_finger_tap: settings.three_finger_tap,
            four_finger_tap: settings.four_finger_tap,
            host_supports_multi_touch,
        }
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
                    let ix = dx.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                    let iy = dy.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
                    if ix != 0 || iy != 0 {
                        let _ = q.send_mouse_move(ix, iy);
                    }
                }
                TouchAction::AbsoluteMouse { nx, ny } => {
                    let rw = ref_size.0.max(1);
                    let rh = ref_size.1.max(1);
                    let ax = (nx.clamp(0.0, 1.0) * f32::from(rw - 1)).round() as i16;
                    let ay = (ny.clamp(0.0, 1.0) * f32::from(rh - 1)).round() as i16;
                    let _ = q.send_mouse_position(ax, ay, rw, rh);
                }
                TouchAction::MouseButton { button, pressed } => {
                    let code = match button {
                        TouchMouseButton::Left => mouse_button::LEFT,
                        TouchMouseButton::Right => mouse_button::RIGHT,
                        TouchMouseButton::Middle => mouse_button::MIDDLE,
                    };
                    let _ = q.send_mouse_button(code, pressed);
                }
                TouchAction::Scroll { dx, dy } => {
                    if dy.abs() > 1e-4 {
                        let _ = q.send_high_res_scroll((dy * 120.0).round().clamp(-32767.0, 32767.0) as i16);
                    }
                    if dx.abs() > 1e-4 {
                        let _ = q.send_high_res_hscroll((dx * 120.0).round().clamp(-32767.0, 32767.0) as i16);
                    }
                }
                TouchAction::ZoomPan { scale, pan_x, pan_y } => {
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

    /// Returns true if host-authored device rumble is active or within its holdover cooldown.
    fn device_host_rumble_or_cooldown(&self, now_ms: u64) -> bool {
        self.rumble_mixer.is_device_authored_active(now_ms)
    }

    fn clear_controller_audio_haptics(
        &self,
        now_ms: u64,
        pads: &crate::gamepad::Gamepads,
    ) {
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
            if !self.rumble_mixer.is_authored_active(usize::from(slot), now_ms) {
                pads.rumble(u16::from(slot), 0, 0);
            }
        }
    }

    /// Advances momentum, Audio-to-Haptics DSP -> CoreHaptics / controllers, and CoreMotion gyro fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn tick(
        &mut self,
        now_ms: u64,
        settings: &Settings,
        viewport: VideoViewport,
        ref_size: (i16, i16),
        host_supports_multi_touch: bool,
        physical_pad_has_gyro: bool,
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

        // 1. Touch momentum and pending tap release pulses (reusing scratch buffer).
        let cfg = Self::touch_config(settings, host_supports_multi_touch);
        let mut actions = std::mem::take(&mut self.touch_actions_scratch);
        actions.clear();
        self.touch_sm.tick(now_ms, dt_ms, &cfg, viewport, &mut actions);
        if !actions.is_empty() {
            self.apply_touch_actions(&actions, ref_size, q);
        }
        actions.clear();
        self.touch_actions_scratch = actions;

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
                let frame = self.audio_haptics_dsp.process_mono(&samples[..n], sample_rate);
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
                        if !self.rumble_mixer.is_authored_active(usize::from(slot), now_ms) {
                            let (lo, hi) =
                                self.rumble_mixer.effective_motors(usize::from(slot), now_ms);
                            pads.rumble(u16::from(slot), lo, hi);
                        }
                    }
                }
            }
        }

        // 3. CoreMotion device gyro/accel fallback for grips without motion sensors.
        if settings.gamepad_motion_fallback
            && settings.controller_motion
            && !physical_pad_has_gyro
            && now_ms.saturating_sub(self.last_motion_ms) >= 10
        {
            self.last_motion_ms = now_ms;
            if let Some((gyro, accel)) = crate::ios_bridge::read_device_motion() {
                let _ = q.send_controller_motion(
                    0,
                    motion_type::GYRO,
                    gyro[0].to_degrees(),
                    gyro[1].to_degrees(),
                    gyro[2].to_degrees(),
                );
                let _ = q.send_controller_motion(
                    0,
                    motion_type::ACCEL,
                    accel[0],
                    accel[1],
                    accel[2],
                );
            }
        }
    }

    /// Computes normalized [`PadBounds`] inside `window_size` respecting `safe` insets.
    pub fn pad_bounds(window_size: (f32, f32), safe: SafeInsets) -> PadBounds {
        PadBounds {
            x: safe.left,
            y: safe.top,
            w: (window_size.0 - safe.left - safe.right).max(1.0),
            h: (window_size.1 - safe.top - safe.bottom).max(1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let fitted = adjust_video_rect(base, (2532, 1170), safe, 3.0, true, 0, 0, 1.0, 0.0, 0.0);
        assert!(fitted.x >= 59.0 * 3.0 - 0.5);
        assert!(fitted.w <= 2532.0 - 118.0 * 3.0 + 1.0);

        let zoomed = adjust_video_rect(base, (2532, 1170), SafeInsets::default(), 3.0, false, 0, 0, 2.0, 0.0, 0.0);
        assert!((zoomed.w - base.w * 2.0).abs() < 1.0);
        assert!(effective_safe_area_fit(true, crate::config::VideoScaling::Fit));
        assert!(!effective_safe_area_fit(true, crate::config::VideoScaling::Fill));
        assert!(!effective_safe_area_fit(true, crate::config::VideoScaling::Stretch));
        assert!(!effective_safe_area_fit(true, crate::config::VideoScaling::Native));
        assert!(!effective_safe_area_fit(false, crate::config::VideoScaling::Fit));
    }

    #[test]
    fn mobile_bitrate_cap_applies_only_on_mobile_or_metered() {
        assert_eq!(cap_mobile_bitrate(60_000, 15_000, true), 15_000);
        assert_eq!(cap_mobile_bitrate(60_000, 15_000, false), 60_000);
        assert_eq!(cap_mobile_bitrate(10_000, 15_000, true), 10_000);
        assert_eq!(cap_mobile_bitrate(60_000, 0, true), 60_000);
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
        assert_eq!((merged.right_stick_x, merged.right_stick_y), (-4_000, 6_000));

        // Releasing virtual input restores physical state cleanly rather than zeroing slot 0.
        let released =
            MobileRuntime::merge_virtual_with_physical(VirtualGamepadState::default(), phys);
        assert_eq!(released.buttons, 0x0010);
        assert_eq!(released.right_trigger, 200);
        assert_eq!((released.left_stick_x, released.left_stick_y), (12_000, -8_000));
    }

    #[test]
    fn audio_haptics_disable_resets_dsp_ring_and_mixer() {
        let mut mobile = MobileRuntime::new();
        let mut settings = Settings {
            audio_haptics: true,
            audio_haptics_target: OutputTarget::Both,
            ..Settings::default()
        };
        mobile.pcm_ring.try_push_interleaved(&[20_000i16; 960], 1, 48_000);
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
        mobile.tick(100, &settings, vp, (1920, 1080), false, false, true, &pads, &mut q);
        assert!(mobile.audio_haptics_was_enabled);

        settings.audio_haptics = false;
        mobile.pcm_ring.try_push_interleaved(&[20_000i16; 240], 1, 48_000);
        mobile.tick(120, &settings, vp, (1920, 1080), false, false, true, &pads, &mut q);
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
        assert!(mobile.device_host_rumble_or_cooldown(150), "within 150 ms cooldown");
        assert!(!mobile.device_host_rumble_or_cooldown(300), "after cooldown expires");
        assert_eq!(mobile.rumble_mixer.effective_device_amplitude(300), 0);
    }
}
