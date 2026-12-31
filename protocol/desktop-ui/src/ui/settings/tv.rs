//! The settings a TV leaves out (`Launcher::tv`, the webOS app): rows for what only the desktop
//! app does with a stream (its windows, decoders, presentation, upscaling, desktop-only mouse and
//! keyboard options, microphone, network tuning, updates and diagnostics). The TV's own decoder
//! and panel take care of the picture, so these would change nothing there.

use super::*;
use crate::config::{AudioChannels, OverlayMode};
use crate::platform_hooks::TvRoot;

/// Row ids (a row's first settings key, or its action id) that a TV does not draw.
const HIDDEN: &[&str] = &[
    // Quick settings
    "simple_smoothness",
    "simple_screen",
    "mobile_bitrate",
    // Video
    "lower_bitrate",
    "hdr_format",
    "color_lut",
    "prefer_yuv444",
    "native_decoding",
    "frame_warp",
    "motion_cover",
    "frame_generation",
    "frame_generation_pacing",
    "adaptive_quality",
    "quality_min_short_edge",
    "quality_min_fps",
    "hdr_screen_switch",
    "hdr_desktop_brightness",
    "rtx_hdr",
    "rtx_video",
    // Display & image, which keeps the PC's own display
    // The TV shows a stream as its own video, and only its remote is sure to wake the screen.
    "screen_timeout_minutes",
    "window_mode",
    "video_scaling",
    "vrr",
    "frame_pacing",
    "vsync",
    "fractional_vsync",
    "upscaling",
    "upscale_sharpness",
    "align_video_top",
    "full_range",
    "fractional_vsync",
    // Mouse & keyboard (Mouse mode, Mouse speed, the side buttons and Send system keys apply on
    // webOS TVs too)
    "right_drag_camera",
    "pointer_region_lock",
    "scroll_speed",
    "clipboard_sync",
    "native_touchpad",
    "stream_hotkeys",
    "keyboard_shortcuts",
    "controller_combos",
    "right_alt_as_meta",
    "swap_macos_modifiers",
    "shift_wheel_vertical",
    "raw_mouse",
    // The TV's app has no PC keyboard.
    "pc_keyboard_function_keys",
    "pc_keyboard_number_row",
    "pc_keyboard_navigation_keys",
    // Work, whose shortcuts it routes, is not in the TV's app.
    "work_shortcut_mode",
    // Controller: the TV's app is always in front, its USB devices stay its own, and the Control
    // Center is driven with the D-pad, always at the interface's size.
    "control_center_scale",
    "background_controllers",
    "local_steam_buttons",
    "steam_game_layout",
    "steam_controller_direct",
    "disable_ui_gamepad",
    // The webOS app has no Hold Start wheel.
    "gamepad_radial_wheel",
    "gamepad_radial_wheel_button",
    "radial_wheel_slots",
    "stream_menu_buttons",
    "controller_audio",
    "usb_forwarding",
    "usb_auto_forwarding",
    // Audio
    // The TV can't place sound itself, and its speakers want none that is made for headphones.
    "spatial_sound",
    "audio_output_device",
    "microphone",
    "mic_input_device",
    "mic_echo_cancel",
    "mic_noise_suppression",
    "mic_auto_gain",
    "mic_gain",
    "mute_audio",
    // Always in front on the TV.
    "mute_on_focus_loss",
    "audio_passthrough",
    "sound_buffer",
    "sound_period",
    // Streaming
    "overlay_position",
    "client_command_start",
    "client_command_end",
    "client_command_wait",
    "connection_test",
    "client_roaming",
    "jumbo_frames",
    "wifi_keepawake",
    "wake_on_lan",
    "compact_overlay_metrics",
    "compact_overlay_device_info",
    "floating_stream_button",
    "dual_screen",
    "second_screen_width",
    "input_only_any_host",
    "wake_relay",
    // App
    "pin_lock",
    "backup_and_sync",
    "backup_restore",
    "report_problem",
    "check_updates_now",
    "check_updates",
    "beta_releases",
    "sign_in",
    "windowed_launcher",
    "minimize_to_tray",
    // The TV's app plays the stream's sound only.
    "ui_sounds",
    "logs",
    // Expert. The desktop's local tools are unavailable on this TV.
    "graphics_card",
    "renderer",
    "display_output",
    "amd_low_latency_decode",
    "amd_stable_clocks",
    "steamos_dock_vrr_recovery",
    "mcp_troubleshooting_enabled",
    "mcp_computer_use_enabled",
    "mcp_require_session_approval",
    "mcp_human_takeover_cooldown_ms",
    "mcp_max_actions_per_sec",
    "steamgriddb_key",
    "igdb_client_id",
    "igdb_client_secret",
    // Debug (Error correction is kept so TVs can opt into adaptive or fixed FEC)
    "pyrowave_decoder",
    "decoder",
    "pyrowave_pace",
    "latency_benchmark",
    "export_latency_csv",
];

/// Sections with no row left on a TV, left out of its section list.
const HIDDEN_SECTIONS: &[&str] = &[];

/// An Apple TV streams with the iPhone's media engine, so it keeps what webOS leaves out (picture,
/// pacing, upscaling, HDR) and leaves out what an iPhone does (`ios::hides`, `ios::is_ios_only`)
/// and what this box has no part for: a desktop mouse, a pasteboard, a
/// microphone, a cellular link, files, and a touch screen for the floating button.
const APPLE_TV_HIDDEN: &[&str] = &[
    // tvOS can suspend the app behind its screensaver, which would end the stream.
    "screen_timeout_minutes",
    // There is no file picker on Apple TV to import a .cube file, or to keep a backup.
    "color_lut",
    "backup_and_sync",
    "backup_restore",
    "disable_ui_gamepad",
    "mouse_mode",
    "mouse_speed",
    "scroll_speed",
    "clipboard_sync",
    "capture_system_keys",
    "system_keys_fullscreen_only",
    "swap_macos_modifiers",
    "shift_wheel_vertical",
    "raw_mouse",
    "pc_keyboard_function_keys",
    "pc_keyboard_number_row",
    "pc_keyboard_navigation_keys",
    "work_shortcut_mode",
    "keyboard_shortcuts",
    "controller_combos",
    "microphone",
    "mic_echo_cancel",
    "mic_noise_suppression",
    "mic_auto_gain",
    "mic_gain",
    "client_roaming",
    "roaming_metered",
    "floating_stream_button",
    "client_command_start",
    "client_command_end",
    "client_command_wait",
    "input_only_any_host",
    // No battery, and the time is the TV's own.
    "compact_overlay_device_info",
    "logs",
    "report_problem",
    // Rows without a setting of their own, named by their action.
    "mobile_bitrate",
    "restart_nightjar",
    "steamgriddb_key",
    "igdb_client_id",
    "igdb_client_secret",
    // Needs the network adapter set to 9000-byte frames, which tvOS does not let an app do.
    "jumbo_frames",
];

/// Whether an Apple TV has this row of the iPhone's: its Top Shelf shows games outside the app.
pub(super) fn shares_with_ios(apple_tv: bool, id: &str) -> bool {
    apple_tv && id == "games_outside"
}

/// Whether PyroWave is on offer. A webOS TV decodes in its video hardware, which has no PyroWave;
/// an Apple TV decodes it on its processor as an iPhone does.
pub(super) fn pyrowave_offered(tv: bool) -> bool {
    !tv || cfg!(target_os = "tvos")
}

/// The performance overlays on offer: webOS draws one, Statistics.
pub(super) fn overlay_modes(tv: bool) -> &'static [OverlayMode] {
    if tv && !cfg!(target_os = "tvos") {
        &[OverlayMode::Statistics]
    } else {
        &OverlayMode::ALL
    }
}

/// The overlay `saved` stands for where not every one is drawn ([`overlay_modes`]).
pub(super) fn overlay_mode(tv: bool, saved: OverlayMode) -> OverlayMode {
    match overlay_modes(tv) {
        [only] => *only,
        _ => saved,
    }
}

/// The sound `saved` stands for: webOS's decoder plays 5.1 for any surround.
pub(super) fn audio_channels(tv: bool, saved: AudioChannels) -> AudioChannels {
    if tv && !cfg!(target_os = "tvos") && saved != AudioChannels::Stereo {
        AudioChannels::Surround51
    } else {
        saved
    }
}

/// Rows only an Apple TV draws: no computer, phone or webOS TV has a Siri Remote.
const APPLE_TV_ONLY: &[&str] = &["siri_remote_use"];

pub(super) fn is_apple_tv_only(id: &str) -> bool {
    APPLE_TV_ONLY.contains(&id)
}

/// Rows only Nightjar Root draws, the app for rooted LG TVs. Every other app keeps their values and
/// does nothing with them.
const ROOTED_ONLY: &[&str] = &["webos_root_tune", "webos_game_mode"];

pub(super) fn is_rooted_only(id: &str) -> bool {
    ROOTED_ONLY.contains(&id)
}

/// Whether this is Nightjar Root.
pub(super) fn is_rooted_app() -> bool {
    (crate::platform_hooks::hooks().tv_root)() != TvRoot::NotThisApp
}

/// Nightjar Root's own group. Without root it says once what is missing and stays, so that the
/// switches are where the player looks for them.
pub(super) fn rooted_rows(ui: &mut Ui, s: &mut Settings, rows: &mut Rows<'_>) {
    rows.group(en("Rooted TV"));
    if (crate::platform_hooks::hooks().tv_root)() == TvRoot::Refused {
        rows.note(
            tr("Homebrew Channel with root access was not found on this TV, so these two do nothing. Everything else works as usual.").to_owned(),
            *ON_SURFACE_VARIANT,
        );
    }
    setting_row(
        ui,
        s,
        rows,
        &["webos_root_tune"],
        en("Larger receive buffer and memory protection"),
        en(
            "Gives high bitrates more room, so a burst is less likely to lose packets, and makes it less likely that the TV closes Nightjar when its memory runs low. The larger buffer stays until the TV restarts.",
        ),
        |ui, s| toggle(ui, &mut s.webos_root_tune),
    );
    setting_row(
        ui,
        s,
        rows,
        &["webos_game_mode"],
        en("TV game mode"),
        en(
            "Switches the TV to its Game picture and sound while you stream, and turns off motion smoothing and noise reduction for less delay. Your own TV settings come back when the stream ends.",
        ),
        |ui, s| toggle(ui, &mut s.webos_game_mode),
    );
}

pub(super) fn hides(id: &str) -> bool {
    hides_for(cfg!(target_os = "tvos"), id)
}

pub(super) fn hides_for(apple_tv: bool, id: &str) -> bool {
    if apple_tv {
        APPLE_TV_HIDDEN.contains(&id) || super::ios::hides(id)
    } else {
        HIDDEN.contains(&id)
    }
}

pub(super) fn hides_section(apple_tv: bool, name: &str) -> bool {
    !apple_tv && HIDDEN_SECTIONS.contains(&name)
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
    tr(
        "This may be more than the TV can decode in time. If the stream falls behind, choose a lower frame rate or resolution.",
    )
}

/// Live warning shown once per stream when the TV's decoder falls behind during playback.
pub fn decoder_falling_behind_warning() -> &'static str {
    tr(
        "The TV’s decoder is falling behind. Lower the frame rate or resolution for smoother streaming.",
    )
}

/// Note shown under Send system keys on a TV, explaining Esc/Windows forwarding and how to open
/// the Control Center when short BACK goes to the PC as Esc.
pub fn system_keys_note() -> &'static str {
    tr(
        "On a TV, Always sends Esc and the Windows key to the PC; hold BACK on the remote or press Ctrl+Alt+Shift+Tab for the Control Center.",
    )
}

/// On a TV (webOS), `MouseMode::Automatic` falls back to `MouseMode::Capture` at runtime;
/// map it consistently for display, summaries, and dependent-row notes.
pub(in crate::ui) fn effective_tv_mouse_mode(
    tv: bool,
    mode: crate::config::MouseMode,
) -> crate::config::MouseMode {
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
    fn apple_tv_shares_the_games_outside_switch_with_ios() {
        assert!(shares_with_ios(true, "games_outside"));
        assert!(!hides_for(true, "games_outside"));
        assert!(!shares_with_ios(false, "games_outside"));
        assert!(!shares_with_ios(true, "pin_lock"));
    }

    #[test]
    fn both_tvs_skip_file_import_but_only_apple_tv_offers_pin_setup() {
        for apple_tv in [false, true] {
            assert!(hides_for(apple_tv, "color_lut"));
            assert_eq!(hides_for(apple_tv, "pin_lock"), !apple_tv);
        }
        for shown in ["check_updates", "beta_releases", "check_updates_now"] {
            assert!(!APPLE_TV_HIDDEN.contains(&shown), "{shown}");
        }
        assert!(hides("color_lut"));
        assert_eq!(hides("pin_lock"), !cfg!(target_os = "tvos"));
        assert!(!hides("hdr_calibration"));
        assert!(!HIDDEN.contains(&"hdr_calibration"));
        assert!(!APPLE_TV_HIDDEN.contains(&"hdr_calibration"));
        assert!(!hides("sdr_10bit"), "TVs decode 10-bit SDR");
        assert!(
            !hides_for(false, "phase_lock"),
            "webOS TVs support display Phase Lock"
        );
        assert!(!hides("keyboard_follows_text_fields"));
        assert!(
            !HIDDEN.contains(&"hide_connection_warnings")
                && !APPLE_TV_HIDDEN.contains(&"hide_connection_warnings")
                && !hides("hide_connection_warnings"),
            "TV users can opt back into stream warnings"
        );
    }
}
