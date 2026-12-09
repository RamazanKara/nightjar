//! The settings a TV leaves out (`Launcher::tv`, the webOS app): rows for what only the desktop
//! app does with a stream (its windows, decoders, presentation, upscaling, desktop-only mouse and
//! keyboard options, microphone, network tuning, updates and diagnostics). The TV's own decoder
//! and panel take care of the picture, so these would change nothing there.

use super::{en, tr};

/// Row ids (a row's first settings key, or its action id) that a TV does not draw.
const HIDDEN: &[&str] = &[
    // Recommended
    "simple_smoothness",
    "simple_screen",
    "mobile_bitrate",
    // Video
    "lower_bitrate",
    "hdr_format",
    "hdr_calibration",
    "prefer_yuv444",
    "sdr_10bit",
    "frame_warp",
    "adaptive_quality",
    "quality_min_short_edge",
    "quality_min_fps",
    "hdr_desktop_brightness",
    "rtx_hdr",
    "rtx_video",
    // Display & image
    "window_mode",
    "video_scaling",
    "vrr",
    "frame_pacing",
    "vsync",
    "upscaling",
    "upscale_sharpness",
    "align_video_top",
    "full_range",
    "host_display",
    "virtual_display_scale",
    "virtual_display_dpi",
    // Mouse & keyboard (Mouse mode and Send system keys apply on webOS TVs too)
    "pointer_region_lock",
    "keyboard_follows_text_fields",
    "clipboard_sync",
    "mouse_speed",
    "mouse_nav_buttons",
    "native_touchpad",
    "stream_hotkeys",
    "keyboard_shortcuts",
    "right_alt_as_meta",
    "swap_macos_modifiers",
    // Controller: the TV's app is always in front, its USB devices stay its own, and the Control
    // Center is driven with the D-pad.
    "emulated_controller",
    "background_controllers",
    "disable_ui_gamepad",
    "stream_menu_buttons",
    "controller_audio",
    "usb_forwarding",
    // Audio
    "audio_output_device",
    "microphone",
    "mic_echo_cancel",
    "mic_noise_suppression",
    "mic_auto_gain",
    "mic_gain",
    "mute_audio",
    // Always in front on the TV.
    "mute_on_focus_loss",
    "audio_passthrough",
    // Streaming
    "overlay_position",
    "auto_reconnect",
    "connection_test",
    "client_roaming",
    "network_grace_ms",
    "jumbo_frames",
    "internet_play",
    "wake_on_lan",
    "hide_connection_warnings",
    "compact_overlay_device_info",
    "floating_stream_button",
    "dual_screen",
    "second_screen_width",
    "input_only_any_host",
    "wake_relay",
    // App
    "pin_lock",
    "report_problem",
    "check_updates_now",
    "check_updates",
    "sign_in",
    "windowed_launcher",
    "minimize_to_tray",
    "show_debug_settings",
    "logs",
    // Advanced
    "graphics_card",
    "renderer",
    "display_output",
    "steamos_dock_vrr_recovery",
    "steamgriddb_key",
    "igdb_client_id",
    "igdb_client_secret",
    // Debug
    "error_correction",
    "pyrowave_decoder",
    "decoder",
    "cursor_shapes",
    "pyrowave_pace",
    "latency_benchmark",
    "export_latency_csv",
];

/// Sections with no row left on a TV, left out of its section list.
const HIDDEN_SECTIONS: &[&str] = &[en("Display & image"), en("Advanced"), en("Debug")];

pub(super) fn hides(id: &str) -> bool {
    HIDDEN.contains(&id)
}

pub(super) fn hides_section(name: &str) -> bool {
    HIDDEN_SECTIONS.contains(&name)
}

/// Whether a TV stream of `width`×`height` at `fps` asks more than 4K at 60 fps: the most a TV's
/// decoder has been seen to keep up with. NDL sets an LG B2's decoder up for 60 fps (its resource
/// manager logs `max-frame-rate=60, hfr=false`), and there 120 fps fell further behind every
/// second at 1440p and 4K, while 90 fps at 1440p and 60 fps at 4K held steady. Other TVs'
/// decoders differ, so the stream follows the panel and the player is told, not held back.
pub fn stream_may_fall_behind(width: u32, height: u32, fps: u32) -> bool {
    u64::from(width) * u64::from(height) > 3840 * 2160 || fps > 60
}

/// What a TV says of such a stream, in the player's language.
pub fn fall_behind_warning() -> &'static str {
    tr("This may be more than the TV can decode in time. If the stream falls behind, choose a lower frame rate or resolution.")
}

/// Live warning shown once per stream when the TV's decoder falls behind during playback.
pub fn decoder_falling_behind_warning() -> &'static str {
    tr("The TV’s decoder is falling behind. Lower the frame rate or resolution for smoother streaming.")
}

/// Note shown under Send system keys on a TV, explaining Esc/Windows forwarding and how to open
/// the Control Center when short BACK goes to the PC as Esc.
pub fn system_keys_note() -> &'static str {
    tr("On a TV, Always sends Esc and the Windows key to the PC; hold BACK on the remote or press Ctrl+Alt+Shift+Tab for the Control Center.")
}

/// On a TV (webOS), `MouseMode::Automatic` falls back to `MouseMode::Capture` at runtime;
/// map it consistently for display, summaries, and dependent-row notes.
pub(in crate::ui) fn effective_tv_mouse_mode(tv: bool, mode: crate::config::MouseMode) -> crate::config::MouseMode {
    if tv && mode == crate::config::MouseMode::Automatic {
        crate::config::MouseMode::Capture
    } else {
        mode
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_hides_unimplemented_hdr_calibration() {
        assert!(hides("hdr_calibration"));
    }
}
