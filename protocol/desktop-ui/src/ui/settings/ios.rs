//! The settings an iOS / iPadOS device hides (`Launcher::ios`) and label helpers for mobile
//! touch, orientation, on-screen gamepad, and audio-to-haptics settings.

use nightjar_policy::audio_haptics::{OutputTarget, SceneMode};
use nightjar_policy::onscreen_pad::OscStickMode;
use nightjar_policy::touch_modes::{FingerTapAction, StreamOrientation, TouchMode};

use super::en;

/// Desktop-only setting rows hidden on iOS / iPadOS.
const HIDDEN: &[&str] = &[
    // Video
    "native_decoding",
    "hdr_screen_switch",
    "hdr_desktop_brightness",
    // Display & image
    "window_mode",
    // iOS puts the app to sleep with the screen, which ends the stream.
    "screen_timeout_minutes",
    // Controller: USB forwarding, wired DualSense HID audio, and background window input are desktop-only.
    "background_controllers",
    "local_steam_buttons",
    "steam_game_layout",
    "steam_controller_direct",
    "controller_audio",
    "usb_forwarding",
    "usb_auto_forwarding",
    // Mouse & keyboard: desktop window confinement, side mouse buttons, desktop hotkeys.
    "right_drag_camera",
    "pointer_region_lock",
    "mouse_nav_buttons",
    "native_touchpad",
    "stream_hotkeys",
    // Audio: CoreAudio routes automatically on iOS.
    "audio_output_device",
    "mic_input_device",
    "mute_on_focus_loss",
    "sound_period",
    // Streaming: desktop second-screen child process and Wake Relay background daemon.
    "dual_screen",
    "second_screen_width",
    "wake_relay",
    // Client commands are for desktop Nightjar only.
    "client_command_start",
    "client_command_end",
    "client_command_wait",
    // App: a backup's restore needs Nightjar to close by itself, which an iPhone app may not.
    "backup_and_sync",
    "backup_restore",
    // App: desktop window/tray/autostart controls.
    "sign_in",
    "windowed_launcher",
    "minimize_to_tray",
    // Advanced: Windows/Linux GPU & renderer pickers.
    "graphics_card",
    "renderer",
    "display_output",
    "amd_low_latency_decode",
    "amd_stable_clocks",
    "steamos_dock_vrr_recovery",
    // An agent's program would run on this device beside Nightjar, where no app can reach another's.
    "mcp_troubleshooting_enabled",
    "mcp_computer_use_enabled",
    "mcp_require_session_approval",
    "mcp_human_takeover_cooldown_ms",
    "mcp_max_actions_per_sec",
    // Debug: PyroWave GPU SDK and desktop latency benchmark tools.
    "pyrowave_decoder",
    "latency_benchmark",
    "export_latency_csv",
];

/// Setting rows exposed only on mobile/iOS devices (kept out of desktop `SECTION_KEYS` checks).
pub(super) const IOS_ONLY_KEYS: &[&str] = &[
    "mobile_bitrate_kbps",
    "hdr_max_brightness",
    "hdr_white_nits",
    "stream_orientation",
    "safe_area_fit",
    "flip_screen",
    "external_display",
    "home_button_home_screen",
    "floating_button_stick_clicks",
    "show_onscreen_controls",
    "osc_below",
    "osc_auto_hide",
    "osc_only_l3_r3",
    "osc_opacity",
    "osc_scale",
    "osc_stick_mode",
    "osc_haptics",
    "device_haptics_fallback",
    "gamepad_motion_fallback",
    "touch_mode",
    "three_finger_tap",
    "four_finger_tap",
    "pinch_to_zoom",
    "audio_haptics",
    "audio_haptics_scene",
    "audio_haptics_target",
    "audio_haptics_intensity",
    "mic_allow_bluetooth",
    "games_outside",
    "duo_rail_right",
];

pub(super) fn hides(id: &str) -> bool {
    HIDDEN.contains(&id)
}

pub(in crate::ui) fn is_ios_only(id: &str) -> bool {
    IOS_ONLY_KEYS.contains(&id)
}

pub fn touch_mode_name(mode: TouchMode) -> &'static str {
    match mode {
        TouchMode::Trackpad => en("Trackpad"),
        TouchMode::Touchpad => en("Touchpad"),
        TouchMode::Direct => en("Direct touch"),
        TouchMode::LocalCursor => en("Local cursor"),
        TouchMode::MultiTouch => en("Multi-touch"),
        TouchMode::Off => en("Off"),
    }
}

pub(super) fn finger_tap_name(action: FingerTapAction) -> &'static str {
    match action {
        FingerTapAction::None => en("Off"),
        FingerTapAction::ControlCenter => en("Control Center"),
        FingerTapAction::Keyboard => en("Keyboard"),
        FingerTapAction::PcKeyboard => en("PC keyboard"),
        FingerTapAction::OnScreenControls => en("On-screen controls"),
        FingerTapAction::FloatingButton => en("Floating Control Center button"),
        FingerTapAction::RightClick => en("Right-click"),
        FingerTapAction::Escape => en("Escape"),
    }
}

pub(super) fn orientation_name(orientation: StreamOrientation) -> &'static str {
    match orientation {
        StreamOrientation::Auto => en("Automatic"),
        StreamOrientation::Landscape => en("Landscape"),
        StreamOrientation::Portrait => en("Portrait"),
        StreamOrientation::Rotate => en("Rotate freely"),
        StreamOrientation::ReverseLandscape => en("Reverse landscape"),
        StreamOrientation::LandscapeFlip => en("Landscape (both ways)"),
    }
}

pub(super) fn osc_stick_mode_name(mode: OscStickMode) -> &'static str {
    match mode {
        OscStickMode::Floating => en("Floating"),
        OscStickMode::Fixed => en("Fixed"),
    }
}

pub(super) fn audio_haptics_scene_name(scene: SceneMode) -> &'static str {
    match scene {
        SceneMode::Auto => en("Automatic"),
        SceneMode::Game => en("Game"),
        SceneMode::Music => en("Music"),
    }
}

pub(super) fn audio_haptics_target_name(target: OutputTarget) -> &'static str {
    match target {
        OutputTarget::Device => en("Device"),
        OutputTarget::Controller => en("Controller"),
        OutputTarget::Both => en("Both"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ios_hides_desktop_only_and_marks_mobile_rows() {
        assert!(hides("window_mode"));
        assert!(hides("usb_forwarding"));
        assert!(hides("minimize_to_tray"));
        assert!(hides("native_decoding"));
        assert!(!hides("hdr"));
        // A sideloaded copy asks for new versions itself.
        for shown in ["check_updates", "beta_releases", "check_updates_now"] {
            assert!(!hides(shown), "{shown}");
        }
        assert!(!hides("touch_mode"));
        assert!(is_ios_only("touch_mode"));
        assert!(is_ios_only("games_outside"));
        assert!(is_ios_only("show_onscreen_controls"));
        assert!(!is_ios_only("hdr"));
    }
}
