//! Generated canonical Nightjar settings catalog shared by desktop and Android.
//! Generated from `client/protocol/policy/settings.toml` by `client/scripts/generate-settings.py`; do not edit by hand.

use std::ops::RangeInclusive;

/// Total Android settings rows documented in `settings.toml`.
pub const ANDROID_SETTING_COUNT: usize = 232;
/// Total Desktop `Settings` fields declared in `settings.toml`.
pub const DESKTOP_SETTING_COUNT: usize = 192;

/// Default Hold Guide to open the Control Center duration in milliseconds.
pub const DEFAULT_GUIDE_MENU_HOLD_MS: u32 = 1000;
/// The choices for holding Guide to open the Control Center, in milliseconds; 0 is off.
pub const GUIDE_HOLD_MS: [u32; 5] = [0, 500, 1000, 1500, 2000];
/// Windows virtual display scales offered in percent; 0 keeps the PC's own setting.
pub const DISPLAY_SCALES: [u32; 13] = [
    0,
    100,
    125,
    150,
    175,
    200,
    225,
    250,
    300,
    350,
    400,
    450,
    500,
];
/// Desktop launcher UI zoom steps in percent (0 is Auto).
pub const UI_ZOOM_STEPS: [u32; 9] = [85, 100, 115, 130, 150, 200, 250, 300, 400];
/// Control Center scale steps in percent (0 is Auto / follows UI scale).
pub const CONTROL_CENTER_SCALE_STEPS: [u32; 7] = [65, 75, 85, 100, 115, 130, 150];
/// What Auto's Control Center is on a computer, in percent of Interface scale.
pub const CONTROL_CENTER_AUTOMATIC: u32 = 80;
/// Overlay size steps in percent of the performance overlay's full text size (0 is Automatic).
pub const OVERLAY_SIZE_STEPS: [u32; 8] = [50, 65, 75, 85, 100, 115, 130, 150];
/// What Automatic's Overlay size is, in percent.
pub const OVERLAY_SIZE_AUTOMATIC: u32 = 85;
/// The same on a computer's screen that draws small text finely, such as 4K at 200 %.
pub const OVERLAY_SIZE_AUTOMATIC_DENSE: u32 = 75;
/// Fixed video FEC percentages offered in settings.
pub const ERROR_CORRECTION_PERCENTAGES: [u8; 4] = [10, 20, 30, 50];
/// Default decode unit queue bound in frames.
pub const DECODE_QUEUE_FRAMES_DEFAULT: u32 = 15;
/// Shared adaptive quality minimum short-edge resolution choices.
pub const QUALITY_MIN_SHORT_EDGES: [u32; 5] = [360, 540, 720, 1080, 1440];
/// Shared adaptive quality minimum FPS choices.
pub const QUALITY_MIN_FPS: [u32; 5] = [30, 45, 60, 90, 120];
/// Shared network dropout grace period choices in seconds.
pub const NETWORK_GRACE_CHOICES_S: [u32; 5] = [0, 15, 20, 30, 60];
/// The PC render resolution range in percent.
pub const RENDER_SCALE: RangeInclusive<u32> = 50..=200;
/// The global stick dead zone range in percent.
pub const DEADZONE: RangeInclusive<u32> = 0..=50;
/// The microphone gain range in percent.
pub const MIC_GAIN: RangeInclusive<u32> = 25..=400;
/// The microphone gain slider step in percent.
pub const MIC_GAIN_STEP: u32 = 5;
/// The desktop keys holding Sharper colored text.
pub const SHARP_COLOR_DESKTOP_KEYS: [&str; 1] = ["prefer_yuv444"];
/// The Android keys holding Sharper colored text.
pub const SHARP_COLOR_ANDROID_KEYS: [&str; 1] = ["checkbox_yuv444"];

/// A retired preference/config key that must never be reused with another meaning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetiredKey {
    pub key: &'static str,
    pub replacement: &'static str,
}

/// A setting present on both Android and Desktop clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedSetting {
    pub android_key: &'static str,
    pub desktop_key: &'static str,
    pub tier: &'static str,
    pub scope: &'static str,
}

/// Retired Android preference keys.
pub const ANDROID_RETIRED_KEYS: &[RetiredKey] = &[
    RetiredKey { key: "checkbox_gl_render", replacement: "checkbox_vulkan_render" },
    RetiredKey { key: "performance_overlay_opacity", replacement: "performance_overlay_panel_opacity" },
    RetiredKey { key: "checkbox_auto_bitrate", replacement: "adaptive_bitrate" },
    RetiredKey { key: "adaptive_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "checkbox_rate_change_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "keep_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "checkbox_trackpad_acceleration", replacement: "list_trackpad_acceleration_curve" },
    RetiredKey { key: "checkbox_disable_rumble", replacement: "list_rumble_feel" },
    RetiredKey { key: "checkbox_trackpad_acceleration_v2", replacement: "list_trackpad_acceleration_curve" },
    RetiredKey { key: "checkbox_trackpad_momentum", replacement: "list_trackpad_momentum_glide" },
    RetiredKey { key: "checkbox_always_dark", replacement: "theme" },
    RetiredKey { key: "checkbox_oled_black", replacement: "theme" },
    RetiredKey { key: "list_osc_style", replacement: "" },
    RetiredKey { key: "checkbox_rust_engine", replacement: "" },
    RetiredKey { key: "rust_engine_default_on", replacement: "" },
    RetiredKey { key: "checkbox_experimental_chipset_tuning", replacement: "checkbox_vendor_low_latency" },
    RetiredKey { key: "checkbox_pyrowave_front_buffer", replacement: "" },
    RetiredKey { key: "list_auto_bitrate_min_kbps", replacement: "" },
    RetiredKey { key: "list_auto_bitrate_max_kbps", replacement: "" },
    RetiredKey { key: "checkbox_pyrowave_preacquire", replacement: "" },
    RetiredKey { key: "checkbox_link_probe", replacement: "" },
    RetiredKey { key: "experimental_packed_444", replacement: "checkbox_yuv444" },
    RetiredKey { key: "checkbox_receive_coalescing", replacement: "" },
    RetiredKey { key: "checkbox_tell_host_wireless", replacement: "" },
    RetiredKey { key: "checkbox_tell_host_link_speed", replacement: "" },
    RetiredKey { key: "checkbox_unbatched_input", replacement: "" },
    RetiredKey { key: "checkbox_network_priority", replacement: "" },
    RetiredKey { key: "list_decode_queue_frames", replacement: "" },
    RetiredKey { key: "checkbox_enable_sops", replacement: "" },
    RetiredKey { key: "checkbox_enable_post_stream_toast", replacement: "" },
    RetiredKey { key: "checkbox_drop_late_frames", replacement: "" },
    RetiredKey { key: "checkbox_host_frame_times", replacement: "" },
    RetiredKey { key: "checkbox_immediate_release", replacement: "list_low_latency_release_mode" },
    RetiredKey { key: "checkbox_fast_vsync", replacement: "list_low_latency_release_mode" },
    RetiredKey { key: "checkbox_real_vrr", replacement: "checkbox_vrr" },
    RetiredKey { key: "checkbox_codec_low_latency", replacement: "" },
    RetiredKey { key: "checkbox_vendor_low_latency", replacement: "" },
    RetiredKey { key: "checkbox_codec_performance", replacement: "" },
    RetiredKey { key: "checkbox_submit_hint", replacement: "" },
    RetiredKey { key: "checkbox_codec_direct", replacement: "" },
    RetiredKey { key: "checkbox_receive_decode_priority", replacement: "" },
    RetiredKey { key: "checkbox_display_queue_recovery", replacement: "" },
    RetiredKey { key: "checkbox_covering_decoder_size", replacement: "" },
    RetiredKey { key: "checkbox_arr_fixed_timing", replacement: "" },
    RetiredKey { key: "checkbox_texture_view", replacement: "" },
    RetiredKey { key: "checkbox_gpu_max_clocks", replacement: "" },
    RetiredKey { key: "checkbox_tv_display_compatibility", replacement: "" },
    RetiredKey { key: "receive_decode_priority_default_on", replacement: "" },
    RetiredKey { key: "submit_hint_default_on", replacement: "" },
    RetiredKey { key: "codec_low_latency_corruption_off", replacement: "" },
];

/// Retired Desktop JSON setting keys.
pub const DESKTOP_RETIRED_KEYS: &[RetiredKey] = &[
    RetiredKey { key: "adaptive_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "client_hint_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "keep_bitrate", replacement: "lower_bitrate" },
    RetiredKey { key: "software_slices", replacement: "" },
    RetiredKey { key: "pyrowave_async_compute", replacement: "" },
    RetiredKey { key: "link_probe", replacement: "" },
    RetiredKey { key: "beam_race", replacement: "" },
    RetiredKey { key: "beam_race_margin_ms", replacement: "" },
    RetiredKey { key: "experimental_packed_444", replacement: "prefer_yuv444" },
    RetiredKey { key: "receive_coalescing", replacement: "" },
    RetiredKey { key: "tell_host_wireless", replacement: "" },
    RetiredKey { key: "tell_host_link_speed", replacement: "" },
    RetiredKey { key: "unbatched_input", replacement: "" },
    RetiredKey { key: "network_priority", replacement: "" },
    RetiredKey { key: "decode_queue_frames", replacement: "" },
    RetiredKey { key: "sops", replacement: "" },
    RetiredKey { key: "post_stream_decode_time", replacement: "" },
    RetiredKey { key: "drop_late_frames", replacement: "" },
    RetiredKey { key: "host_frame_times", replacement: "" },
    RetiredKey { key: "present_at_host_times", replacement: "vrr" },
    RetiredKey { key: "vrr_wait", replacement: "" },
    RetiredKey { key: "early_decode", replacement: "" },
    RetiredKey { key: "vulkan_video_first", replacement: "" },
    RetiredKey { key: "vulkan_rfi", replacement: "" },
    RetiredKey { key: "videotoolbox_rfi", replacement: "" },
    RetiredKey { key: "video_planes", replacement: "" },
    RetiredKey { key: "high_performance_gpu_power", replacement: "" },
    RetiredKey { key: "auto_reconnect_default_on", replacement: "settings_version" },
    RetiredKey { key: "real_vrr_default_on", replacement: "" },
    RetiredKey { key: "kept_settings_checked", replacement: "" },
    RetiredKey { key: "ui_zoom_auto_migrated", replacement: "settings_version" },
    RetiredKey { key: "overlay_opacity", replacement: "overlay_panel_opacity" },
];

/// Renamed Android preference keys `(old, new)`.
pub const ANDROID_RENAMED_KEYS: &[(&str, &str)] = &[
    ("performance_overlay_opacity", "performance_overlay_panel_opacity"),
    ("checkbox_auto_bitrate", "adaptive_bitrate"),
];

/// Cross-platform settings shared between Android and Desktop.
pub const SHARED_SETTINGS: &[SharedSetting] = &[
    SharedSetting {
        android_key: "simple_smoothness",
        desktop_key: "simple_smoothness",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "simple_picture",
        desktop_key: "simple_picture",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "simple_hdr",
        desktop_key: "simple_hdr",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_console_home",
        desktop_key: "console_home",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_resolution",
        desktop_key: "width",
        tier: "main",
        scope: "layer",
    },
    SharedSetting { android_key: "list_fps", desktop_key: "fps", tier: "main", scope: "layer" },
    SharedSetting {
        android_key: "seekbar_bitrate_kbps",
        desktop_key: "bitrate_kbps",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "lower_bitrate",
        desktop_key: "lower_bitrate",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_mobile_bitrate_kbps",
        desktop_key: "mobile_bitrate_kbps",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "video_format",
        desktop_key: "codec",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_enable_hdr",
        desktop_key: "hdr",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_hdr_format",
        desktop_key: "hdr_format",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_hdr_max_brightness",
        desktop_key: "hdr_max_brightness",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "sharp_color",
        desktop_key: "prefer_yuv444",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_enable_sdr_10bit",
        desktop_key: "sdr_10bit",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_frame_warp",
        desktop_key: "frame_warp",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_motion_cover",
        desktop_key: "motion_cover",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_rtx_hdr",
        desktop_key: "rtx_hdr",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_rtx_video",
        desktop_key: "rtx_video",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "adaptive_quality_mode",
        desktop_key: "adaptive_quality",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "adaptive_quality_min_resolution",
        desktop_key: "quality_min_short_edge",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "adaptive_quality_min_fps",
        desktop_key: "quality_min_fps",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "video_scaling",
        desktop_key: "video_scaling",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "stream_orientation",
        desktop_key: "stream_orientation",
        tier: "main",
        scope: "global",
    },
    SharedSetting { android_key: "checkbox_vrr", desktop_key: "vrr", tier: "main", scope: "layer" },
    SharedSetting {
        android_key: "frame_pacing",
        desktop_key: "frame_pacing",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_fractional_vsync",
        desktop_key: "fractional_vsync",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_phase_lock",
        desktop_key: "phase_lock",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "upscaling_mode",
        desktop_key: "upscaling",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "upscaling_sharpness",
        desktop_key: "upscale_sharpness",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "video_alignment",
        desktop_key: "align_video_top",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_full_range",
        desktop_key: "full_range",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "host_display_location",
        desktop_key: "host_display",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "seekbar_virtual_display_scale",
        desktop_key: "virtual_display_scale",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_virtual_display_dpi",
        desktop_key: "virtual_display_dpi",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "touch_mode",
        desktop_key: "touch_mode",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_absolute_mouse_mode",
        desktop_key: "mouse_mode",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "controllers",
        desktop_key: "controllers",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_show_onscreen_controls",
        desktop_key: "show_onscreen_controls",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_keyboard_follows_text_fields",
        desktop_key: "keyboard_follows_text_fields",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_clipboard_sync",
        desktop_key: "clipboard_sync",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_flip_face_buttons",
        desktop_key: "swap_face_buttons",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_gamepad_quit_combo",
        desktop_key: "gamepad_quit_combo",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_deadzone",
        desktop_key: "deadzone",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_stick_outer_deadzone",
        desktop_key: "stick_outer_deadzone",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_trigger_deadzone",
        desktop_key: "trigger_deadzone",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_gamepad_motion_sensors",
        desktop_key: "controller_motion",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_gamepad_motion_fallback",
        desktop_key: "gamepad_motion_fallback",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_gyro_button",
        desktop_key: "gyro_button",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_rumble_feel",
        desktop_key: "rumble_feel",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_vibrate_fallback",
        desktop_key: "device_haptics_fallback",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mouse_emulation",
        desktop_key: "controller_mouse",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "gamepad_radial_wheel",
        desktop_key: "gamepad_radial_wheel",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "radial_wheel_places",
        desktop_key: "radial_wheel_slots",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "analog_scrolling",
        desktop_key: "analog_scrolling",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mouse_emulation_fixed_step",
        desktop_key: "mouse_fixed_step",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_mouse_emulation_sensitivity",
        desktop_key: "mouse_emulation_sensitivity",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_gamepad_touchpad_as_mouse",
        desktop_key: "gamepad_touchpad_as_mouse",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_emulated_controller",
        desktop_key: "emulated_controller",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "list_gamepad_menu_combo",
        desktop_key: "gamepad_menu_combo",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_control_center_scale",
        desktop_key: "control_center_scale",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_guide_menu_hold",
        desktop_key: "guide_hold_ms",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "back_button",
        desktop_key: "back_opens_menu",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_mouse_speed",
        desktop_key: "mouse_speed",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mouse_nav_buttons",
        desktop_key: "mouse_nav_buttons",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_three_finger_tap",
        desktop_key: "three_finger_tap",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_four_finger_tap",
        desktop_key: "four_finger_tap",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_pinch_to_zoom",
        desktop_key: "pinch_to_zoom",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_native_touchpad",
        desktop_key: "native_touchpad",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_capture_system_keys",
        desktop_key: "capture_system_keys",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_right_alt_as_meta",
        desktop_key: "right_alt_as_meta",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_work_shortcut_mode",
        desktop_key: "work_shortcut_mode",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_pc_keyboard_function_keys",
        desktop_key: "pc_keyboard_function_keys",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_pc_keyboard_number_row",
        desktop_key: "pc_keyboard_number_row",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_pc_keyboard_navigation_keys",
        desktop_key: "pc_keyboard_navigation_keys",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_osc_stick_mode",
        desktop_key: "osc_stick_mode",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_vibrate_osc",
        desktop_key: "osc_haptics",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_osc_auto_hide",
        desktop_key: "osc_auto_hide",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_only_show_L3R3",
        desktop_key: "osc_only_l3_r3",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_osc_opacity",
        desktop_key: "osc_opacity",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_usb_dualsense_haptics",
        desktop_key: "controller_audio",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_usb_forwarding",
        desktop_key: "usb_forwarding",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_audio_config",
        desktop_key: "audio",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_spatial_sound",
        desktop_key: "spatial_sound",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_host_audio",
        desktop_key: "play_audio_on_host",
        tier: "main",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_enable_mic",
        desktop_key: "microphone",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_mic_echo_cancel",
        desktop_key: "mic_echo_cancel",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mic_noise_suppression",
        desktop_key: "mic_noise_suppression",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mic_auto_gain",
        desktop_key: "mic_auto_gain",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_mic_gain",
        desktop_key: "mic_gain",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mic_allow_bluetooth",
        desktop_key: "mic_allow_bluetooth",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "audio_output_device",
        desktop_key: "audio_output_device",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_mute_audio",
        desktop_key: "mute_audio",
        tier: "more",
        scope: "layer",
    },
    SharedSetting {
        android_key: "checkbox_mute_on_focus_loss",
        desktop_key: "mute_on_focus_loss",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_audio_passthrough",
        desktop_key: "audio_passthrough",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_audio_haptics",
        desktop_key: "audio_haptics",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_audio_haptics_scene",
        desktop_key: "audio_haptics_scene",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_audio_haptics_target",
        desktop_key: "audio_haptics_target",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "seekbar_audio_haptics_intensity",
        desktop_key: "audio_haptics_intensity",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_enable_perf_overlay",
        desktop_key: "overlay",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "performance_overlay_position",
        desktop_key: "overlay_position",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "performance_overlay_size",
        desktop_key: "overlay_size",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "performance_overlay_panel_opacity",
        desktop_key: "overlay_panel_opacity",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_auto_reconnect",
        desktop_key: "auto_reconnect",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_client_roaming",
        desktop_key: "client_roaming",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_network_grace",
        desktop_key: "network_grace_ms",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "jumbo_frames",
        desktop_key: "jumbo_frames",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_wifi_keepawake",
        desktop_key: "wifi_keepawake",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_internet_play",
        desktop_key: "internet_play",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_wake_on_lan",
        desktop_key: "wake_on_lan",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_disable_warnings",
        desktop_key: "hide_connection_warnings",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_dual_screen",
        desktop_key: "dual_screen",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_resolution_screen2",
        desktop_key: "second_screen_width",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_input_only_any_host",
        desktop_key: "input_only_any_host",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_compact_overlay_device_info",
        desktop_key: "compact_overlay_device_info",
        tier: "more",
        scope: "global",
    },
    SharedSetting { android_key: "theme", desktop_key: "theme", tier: "main", scope: "global" },
    SharedSetting {
        android_key: "list_languages",
        desktop_key: "language",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_open_on_start",
        desktop_key: "open_on_start",
        tier: "main",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_quick_resume",
        desktop_key: "quick_resume",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_ui_sounds",
        desktop_key: "ui_sounds",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_games_outside",
        desktop_key: "games_outside",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_check_updates",
        desktop_key: "check_updates",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_small_icon_mode",
        desktop_key: "home_card_size",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_home_artwork",
        desktop_key: "home_artwork",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "stream_tips",
        desktop_key: "stream_tips",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_show_debug_settings",
        desktop_key: "show_debug_settings",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_ui_scale",
        desktop_key: "ui_zoom",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "checkbox_high_contrast",
        desktop_key: "high_contrast",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_reduce_motion",
        desktop_key: "reduce_motion",
        tier: "more",
        scope: "global",
    },
    SharedSetting {
        android_key: "list_fec_choice",
        desktop_key: "error_correction",
        tier: "main",
        scope: "global",
    },
];

/// Words a settings search ignores as long as another word is left.
pub const SEARCH_FILLER: &[&str] = &[
    "a",
    "an",
    "and",
    "are",
    "at",
    "be",
    "can",
    "change",
    "do",
    "does",
    "for",
    "from",
    "get",
    "how",
    "i",
    "in",
    "into",
    "is",
    "it",
    "make",
    "me",
    "my",
    "no",
    "not",
    "of",
    "off",
    "on",
    "or",
    "please",
    "set",
    "setting",
    "settings",
    "so",
    "that",
    "the",
    "to",
    "too",
    "turn",
    "use",
    "when",
    "why",
    "with",
    "without",
];

/// What people type for an Android setting, by preference key.
pub const ANDROID_SEARCH_WORDS: &[(&str, &[&str])] = &[
    ("simple_smoothness", &["stutter", "judder", "input lag", "latency", "vsync"]),
    ("simple_picture", &["blurry", "blocky picture", "compression"]),
    ("list_resolution", &["4k", "1440p", "1080p", "ultrawide", "wrong resolution", "aspect ratio"]),
    ("list_fps", &["120 fps", "60 fps", "120 hz", "144 hz"]),
    ("seekbar_bitrate_kbps", &["blocky picture", "blurry", "compression", "bandwidth", "mbps"]),
    ("lower_bitrate", &["dynamic bitrate", "unstable wifi", "lag spikes"]),
    ("list_mobile_bitrate_kbps", &["data usage", "5g", "lte", "cellular", "roaming"]),
    ("video_format", &["h265", "h264", "hevc", "av1", "pyrowave"]),
    (
        "hdr_calibration",
        &["hdr too dark", "washed out colors", "nits", "brightness", "tone mapping"],
    ),
    ("checkbox_hdr_max_brightness", &["hdr too dark", "dim screen"]),
    ("sharp_color", &["blurry text", "chroma", "yuv444", "remote desktop", "text clarity"]),
    ("checkbox_enable_sdr_10bit", &["banding", "gradient", "stripes in the sky", "10 bit"]),
    ("checkbox_thermal_protection", &["overheating", "hot phone", "throttling"]),
    (
        "video_scaling",
        &["black bars", "stretch", "letterbox", "crop", "aspect ratio", "fill screen"],
    ),
    ("stream_orientation", &["portrait", "landscape", "rotate screen"]),
    ("checkbox_vrr", &["gsync", "freesync", "screen tearing", "adaptive sync"]),
    (
        "frame_pacing",
        &["vsync", "input lag", "stutter", "screen tearing", "judder", "lowest latency"],
    ),
    ("checkbox_reduce_refresh_rate", &["battery life", "power saving", "60 hz"]),
    ("upscaling_mode", &["fsr", "sharpen image", "super resolution", "sgsr"]),
    ("upscaling_sharpness", &["sharpen image", "cas", "soft picture"]),
    (
        "checkbox_full_range",
        &["washed out colors", "crushed blacks", "grey blacks", "limited range"],
    ),
    (
        "host_display_location",
        &[
            "turn off monitor",
            "black screen on pc",
            "virtual display",
            "headless",
            "dummy plug",
            "privacy",
        ],
    ),
    ("seekbar_virtual_display_scale", &["supersampling", "downscaling", "render scale"]),
    ("list_virtual_display_dpi", &["small text", "dpi", "windows scaling", "text size"]),
    ("touch_mode", &["touchscreen", "direct touch", "trackpad"]),
    (
        "checkbox_absolute_mouse_mode",
        &["relative mouse", "captured mouse", "mouse stuck", "camera spins", "remote desktop"],
    ),
    ("controllers", &["gamepad", "multiplayer", "second player", "local coop"]),
    ("controller_button_mapping", &["remap", "rebind", "back buttons", "paddles", "swap buttons"]),
    ("controller_test", &["controller not working", "button test"]),
    (
        "checkbox_show_onscreen_controls",
        &["virtual gamepad", "touch controls", "virtual controller", "onscreen buttons"],
    ),
    ("checkbox_keyboard_follows_text_fields", &["soft keyboard", "virtual keyboard", "typing"]),
    ("checkbox_clipboard_sync", &["copy paste", "shared clipboard", "ctrl v"]),
    (
        "checkbox_flip_face_buttons",
        &["swap a and b", "wrong buttons", "xy swapped", "switch controller"],
    ),
    (
        "list_gamepad_quit_combo",
        &["quit stream", "leave game", "disconnect", "close stream", "button combo"],
    ),
    ("seekbar_deadzone", &["stick drift", "deadzone", "joystick"]),
    ("controller_stick_calibration", &["stick drift", "joystick"]),
    ("checkbox_gamepad_motion_sensors", &["gyro", "motion aim", "gyroscope", "tilt"]),
    ("checkbox_gamepad_motion_fallback", &["phone gyro", "tilt", "motion aim", "gyroscope"]),
    ("gyro_mapping_profiles", &["gyro", "motion aim"]),
    ("list_rumble_feel", &["rumble", "haptics", "force feedback"]),
    ("checkbox_mouse_emulation", &["controller as mouse", "mouse with stick", "virtual mouse"]),
    ("checkbox_gamepad_touchpad_as_mouse", &["controller as mouse", "ps5 touchpad"]),
    (
        "list_emulated_controller",
        &["ps5 controller", "ps4 controller", "xinput", "controller type", "vigem"],
    ),
    ("list_gamepad_menu_combo", &["button combo"]),
    ("controller_shortcut_combos", &["button combo", "key combo", "windows key"]),
    ("list_guide_menu_hold", &["button combo", "ps button"]),
    ("seekbar_mouse_speed", &["mouse sensitivity", "cursor speed", "pointer speed", "dpi"]),
    ("checkbox_local_mouse_cursor", &["mouse lag", "invisible cursor", "two cursors"]),
    ("checkbox_pinch_to_zoom", &["magnify", "small text", "zoom in"]),
    ("stream_hotkeys", &["quit stream", "shortcuts", "key combo"]),
    ("checkbox_capture_system_keys", &["alt tab", "windows key", "super key", "keyboard grab"]),
    ("list_work_shortcut_mode", &["alt tab", "ctrl c"]),
    ("checkbox_usb_dualsense", &["ps5 controller", "adaptive triggers", "wired controller"]),
    (
        "checkbox_usb_dualsense_haptics",
        &["ps5 controller", "adaptive triggers", "controller speaker"],
    ),
    (
        "checkbox_usb_forwarding",
        &["steering wheel", "racing wheel", "flight stick", "usb passthrough"],
    ),
    ("list_audio_config", &["surround sound", "5.1", "7.1", "stereo", "home theater"]),
    (
        "checkbox_spatial_sound",
        &["3d sound", "3d audio", "head tracking", "virtual surround", "airpods", "galaxy buds"],
    ),
    ("checkbox_host_audio", &["no sound on pc", "mute pc", "pc speakers", "sound on both"]),
    ("checkbox_enable_mic", &["voice chat", "headset", "discord", "talk"]),
    ("checkbox_sound_as_media", &["bluetooth", "earbuds", "sound quality", "le audio"]),
    ("list_mic_echo_cancel", &["hear myself", "feedback"]),
    ("checkbox_mic_noise_suppression", &["background noise", "fan noise", "keyboard noise"]),
    ("audio_output_device", &["headphones", "speakers", "wrong speaker", "bluetooth audio"]),
    ("checkbox_audio_passthrough", &["dolby", "dts", "atmos", "av receiver", "soundbar"]),
    ("checkbox_enable_perf_overlay", &["fps counter", "ping", "stats", "latency", "frame time"]),
    ("performance_overlay_size", &["smaller overlay", "overlay too large", "text size"]),
    (
        "performance_overlay_panel_opacity",
        &["solid overlay", "transparent overlay", "game shines through"],
    ),
    ("checkbox_auto_reconnect", &["wifi drops", "connection lost", "disconnects"]),
    ("network_tests", &["speed test", "wifi speed", "ping", "lag"]),
    ("checkbox_client_roaming", &["mesh wifi", "switch wifi", "access point"]),
    ("list_network_grace", &["wifi drops", "connection lost", "disconnects"]),
    ("jumbo_frames", &["mtu", "packet size"]),
    ("checkbox_wifi_keepawake", &["wifi drops", "lag spikes", "power saving"]),
    (
        "checkbox_internet_play",
        &["away from home", "remote access", "vpn", "port forwarding", "outside network"],
    ),
    (
        "checkbox_wake_on_lan",
        &["wake up pc", "turn on pc", "magic packet", "start computer", "sleeping pc"],
    ),
    (
        "checkbox_dual_screen",
        &["second monitor", "multi monitor", "two displays", "extended desktop"],
    ),
    ("checkbox_enable_pip", &["small window", "pip", "multitasking"]),
    ("checkbox_input_only_any_host", &["controller only", "no video", "remote control"]),
    ("theme", &["dark mode", "light mode", "oled black", "colors"]),
    ("list_open_on_start", &["autostart", "skip home", "open game directly"]),
    ("pin_lock", &["password", "parental control", "kids", "child lock"]),
    ("backup_and_sync", &["export settings", "new phone", "import"]),
    ("list_ui_scale", &["small text", "font size", "text size", "bigger"]),
    ("list_reduce_motion", &["animations", "motion sickness"]),
    ("gpu_driver", &["turnip", "adreno", "mesa"]),
    ("list_fec_choice", &["packet loss", "glitches", "artifacts", "lost packets"]),
    ("latency_benchmark", &["input lag", "measure delay"]),
];

/// What people type for a desktop row, by its first key or action name.
pub const DESKTOP_SEARCH_WORDS: &[(&str, &[&str])] = &[
    ("width", &["4k", "1440p", "1080p", "ultrawide", "wrong resolution", "aspect ratio"]),
    ("fps", &["120 fps", "60 fps", "120 hz", "144 hz"]),
    ("bitrate_kbps", &["blocky picture", "blurry", "compression", "bandwidth", "mbps"]),
    ("lower_bitrate", &["dynamic bitrate", "unstable wifi", "lag spikes"]),
    ("codec", &["h265", "h264", "hevc", "av1", "pyrowave"]),
    ("prefer_yuv444", &["blurry text", "chroma", "yuv444", "remote desktop", "text clarity"]),
    ("sdr_10bit", &["banding", "gradient", "stripes in the sky", "10 bit"]),
    ("audio", &["surround sound", "5.1", "7.1", "stereo", "home theater"]),
    ("audio_output_device", &["headphones", "speakers", "wrong speaker", "bluetooth audio"]),
    (
        "spatial_sound",
        &["3d sound", "3d audio", "head tracking", "virtual surround", "airpods", "galaxy buds"],
    ),
    ("play_audio_on_host", &["no sound on pc", "mute pc", "pc speakers", "sound on both"]),
    ("audio_passthrough", &["dolby", "dts", "atmos", "av receiver", "soundbar"]),
    ("window_mode", &["full screen", "borderless", "exclusive fullscreen", "windowed"]),
    (
        "video_scaling",
        &["black bars", "stretch", "letterbox", "crop", "aspect ratio", "fill screen"],
    ),
    ("vrr", &["gsync", "freesync", "screen tearing", "adaptive sync"]),
    ("vsync", &["vsync", "screen tearing", "input lag", "torn picture"]),
    ("frame_pacing", &["input lag", "stutter", "judder", "lowest latency"]),
    ("overlay", &["fps counter", "ping", "stats", "latency", "frame time"]),
    ("overlay_size", &["smaller overlay", "overlay too large", "text size"]),
    ("overlay_panel_opacity", &["solid overlay", "transparent overlay", "game shines through"]),
    (
        "mouse_mode",
        &["relative mouse", "captured mouse", "mouse stuck", "camera spins", "remote desktop"],
    ),
    ("mouse_speed", &["mouse sensitivity", "cursor speed", "pointer speed", "dpi"]),
    ("swap_macos_modifiers", &["cmd key", "command key"]),
    ("shift_wheel_vertical", &["shift scroll", "horizontal scroll", "scroll wheel"]),
    ("raw_mouse", &["pointer acceleration", "mouse acceleration", "raw mouse", "raw input"]),
    ("capture_system_keys", &["alt tab", "windows key", "super key", "keyboard grab"]),
    ("controllers", &["gamepad", "multiplayer", "second player", "local coop"]),
    (
        "emulated_controller",
        &["ps5 controller", "ps4 controller", "xinput", "controller type", "vigem"],
    ),
    ("swap_face_buttons", &["swap a and b", "wrong buttons", "xy swapped", "switch controller"]),
    ("controller_motion", &["gyro", "motion aim", "gyroscope", "tilt"]),
    ("controller_audio", &["ps5 controller", "adaptive triggers", "controller speaker"]),
    ("guide_hold_ms", &["button combo", "ps button"]),
    (
        "gamepad_quit_combo",
        &["quit stream", "leave game", "disconnect", "close stream", "button combo"],
    ),
    ("gamepad_menu_combo", &["button combo"]),
    ("controller_mouse", &["controller as mouse", "mouse with stick", "virtual mouse"]),
    ("gamepad_touchpad_as_mouse", &["controller as mouse", "ps5 touchpad"]),
    ("deadzone", &["stick drift", "deadzone", "joystick"]),
    ("rumble_feel", &["rumble", "haptics", "force feedback"]),
    ("background_controllers", &["alt tab", "unfocused window"]),
    ("decoder", &["hardware decoding", "software decoding", "gpu decoding"]),
    ("renderer", &["vulkan", "directx", "d3d11", "metal"]),
    ("graphics_card", &["gpu", "integrated graphics", "dedicated gpu", "laptop graphics"]),
    ("microphone", &["voice chat", "headset", "discord", "talk"]),
    ("mic_echo_cancel", &["hear myself", "feedback"]),
    ("mic_noise_suppression", &["background noise", "fan noise", "keyboard noise"]),
    ("cursor_shapes", &["mouse lag", "invisible cursor", "two cursors"]),
    ("network_grace_ms", &["wifi drops", "connection lost", "disconnects"]),
    ("client_roaming", &["mesh wifi", "switch wifi", "access point"]),
    ("jumbo_frames", &["mtu", "packet size"]),
    ("wifi_keepawake", &["wifi drops", "lag spikes", "power saving"]),
    (
        "internet_play",
        &["away from home", "remote access", "vpn", "port forwarding", "outside network"],
    ),
    ("wake_on_lan", &["wake up pc", "turn on pc", "magic packet", "start computer", "sleeping pc"]),
    ("usb_forwarding", &["steering wheel", "racing wheel", "flight stick", "usb passthrough"]),
    ("clipboard_sync", &["copy paste", "shared clipboard", "ctrl v"]),
    ("keyboard_follows_text_fields", &["soft keyboard", "virtual keyboard", "typing"]),
    ("dual_screen", &["second monitor", "multi monitor", "two displays", "extended desktop"]),
    ("auto_reconnect", &["wifi drops", "connection lost", "disconnects"]),
    ("virtual_display_scale", &["supersampling", "downscaling", "render scale"]),
    ("virtual_display_dpi", &["small text", "dpi", "windows scaling", "text size"]),
    (
        "host_display",
        &[
            "turn off monitor",
            "black screen on pc",
            "virtual display",
            "headless",
            "dummy plug",
            "privacy",
        ],
    ),
    ("error_correction", &["packet loss", "glitches", "artifacts", "lost packets"]),
    ("full_range", &["washed out colors", "crushed blacks", "grey blacks", "limited range"]),
    ("upscaling", &["fsr", "sharpen image", "super resolution", "sgsr"]),
    ("upscale_sharpness", &["sharpen image", "cas", "soft picture"]),
    ("open_on_start", &["autostart", "skip home", "open game directly"]),
    ("simple_smoothness", &["stutter", "judder", "input lag", "latency", "vsync"]),
    ("simple_picture", &["blurry", "blocky picture", "compression"]),
    ("input_only_any_host", &["controller only", "no video", "remote control"]),
    ("ui_zoom", &["small text", "font size", "text size", "bigger"]),
    ("theme", &["dark mode", "light mode", "oled black", "colors"]),
    ("reduce_motion", &["animations", "motion sickness"]),
    ("minimize_to_tray", &["background", "close to tray"]),
    ("pointer_region_lock", &["mouse leaves window", "second monitor", "confine cursor"]),
    ("touch_mode", &["touchscreen", "direct touch", "trackpad"]),
    ("pinch_to_zoom", &["magnify", "small text", "zoom in"]),
    (
        "show_onscreen_controls",
        &["virtual gamepad", "touch controls", "virtual controller", "onscreen buttons"],
    ),
    ("stream_orientation", &["portrait", "landscape", "rotate screen"]),
    ("mobile_bitrate_kbps", &["data usage", "5g", "lte", "cellular", "roaming"]),
    ("hdr_max_brightness", &["hdr too dark", "dim screen"]),
    ("gamepad_motion_fallback", &["phone gyro", "tilt", "motion aim", "gyroscope"]),
    ("work_shortcut_mode", &["alt tab", "ctrl c"]),
    ("mcp_computer_use_enabled", &["ai agent", "claude"]),
    ("sign_in", &["start with windows", "autostart", "startup", "run at boot"]),
];

/// Returns whether `key` is a retired Android preference key.
pub fn is_android_retired(key: &str) -> bool {
    ANDROID_RETIRED_KEYS.iter().any(|r| r.key == key)
}

/// Returns whether `key` is a retired Desktop JSON setting key.
pub fn is_desktop_retired(key: &str) -> bool {
    DESKTOP_RETIRED_KEYS.iter().any(|r| r.key == key)
}
