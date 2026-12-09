//! Field-wise read, write, and diff dispatch for [`Settings`], avoiding full-struct JSON
//! round-trips in [`super::Overrides`] and per-frame UI checks.

use super::{migrate, Settings};

macro_rules! settings_fields {
    (
        $(plain $field:ident),* $(,)?
        ;
        $(bool $bool_field:ident),* $(,)?
        ;
        $(retired $retired_key:literal => $retired_field:ident),* $(,)?
    ) => {
        pub(super) fn apply_field(
            out: &mut Settings,
            key: &str,
            value: &serde_json::Value,
        ) -> Result<(), serde_json::Error> {
            match key {
                $(stringify!($field) => {
                    out.$field = serde_json::from_value(value.clone())?;
                })*
                $(stringify!($bool_field) => {
                    out.$bool_field = serde_json::from_value(value.clone())?;
                })*
                "virtual_display_scale" => {
                    out.virtual_display_scale = migrate::render_scale(value)?;
                }
                "virtual_display_dpi" => {
                    out.virtual_display_dpi = migrate::display_scale(value)?;
                }
                $($retired_key => {
                    out.$retired_field = serde_json::from_value(value.clone())?;
                })*
                // Unknown keys from a newer Nightjar stay ignored, as serde without
                // `deny_unknown_fields` does when deserializing `Settings`.
                _ => {}
            }
            Ok(())
        }

        pub(super) fn capture_field(settings: &Settings, key: &str) -> serde_json::Value {
            match key {
                $(stringify!($field) => {
                    serde_json::to_value(&settings.$field).expect("setting serialize")
                })*
                $(stringify!($bool_field) => {
                    serde_json::Value::Bool(settings.$bool_field)
                })*
                "virtual_display_scale" => {
                    serde_json::to_value(settings.virtual_display_scale).expect("setting serialize")
                }
                "virtual_display_dpi" => {
                    serde_json::to_value(settings.virtual_display_dpi).expect("setting serialize")
                }
                other => {
                    // Fallback ensures any future field added before updating this table still captures.
                    let all = serde_json::to_value(settings).expect("settings serialize");
                    all.get(other).cloned().unwrap_or(serde_json::Value::Null)
                }
            }
        }

        pub(super) fn field_differs(a: &Settings, b: &Settings, key: &str) -> Option<bool> {
            match key {
                $(stringify!($field) => Some(a.$field != b.$field),)*
                $(stringify!($bool_field) => Some(a.$bool_field != b.$bool_field),)*
                "virtual_display_scale" => {
                    Some(a.virtual_display_scale != b.virtual_display_scale)
                }
                "virtual_display_dpi" => Some(a.virtual_display_dpi != b.virtual_display_dpi),
                $($retired_key => Some(a.$retired_field != b.$retired_field),)*
                _ => None,
            }
        }

        impl Settings {
            /// Reads a boolean setting by its JSON key without allocating or serializing the struct.
            pub fn bool_field(&self, key: &str) -> Option<bool> {
                match key {
                    $(stringify!($bool_field) => Some(self.$bool_field),)*
                    _ => None,
                }
            }
        }
    };
}

settings_fields!(
    plain settings_version,
    plain width,
    plain height,
    plain native_scale,
    plain fps,
    plain bitrate_kbps,
    plain lower_bitrate,
    plain adaptive_quality,
    plain quality_min_short_edge,
    plain quality_min_fps,
    plain codec,
    plain audio,
    plain audio_output_device,
    plain window_mode,
    plain video_scaling,
    plain frame_pacing,
    plain overlay_mode,
    plain overlay_position,
    plain overlay_opacity,
    plain mouse_mode,
    plain mouse_speed,
    plain emulated_controller,
    plain guide_hold_ms,
    plain gamepad_quit_combo,
    plain gamepad_menu_combo,
    plain stream_menu_buttons,
    plain analog_scrolling,
    plain mouse_emulation_sensitivity,
    plain deadzone,
    plain stick_outer_deadzone,
    plain trigger_deadzone,
    plain rumble_feel,
    plain decoder,
    plain pyrowave_decoder,
    plain renderer,
    plain graphics_card,
    plain display_output,
    plain mic_echo_cancel,
    plain mic_gain,
    plain mic_input_device,
    plain network_grace_ms,
    plain usb_auto,
    plain second_screen_width,
    plain second_screen_height,
    plain host_display,
    plain error_correction,
    plain hdr_format,
    plain rtx_hdr,
    plain rtx_video,
    plain upscaling,
    plain upscale_sharpness,
    plain open_on_start,
    plain simple_smoothness,
    plain simple_picture,
    plain simple_hdr,
    plain home_layout,
    plain home_group,
    plain home_card_size,
    plain home_sort,
    plain home_order,
    plain setup_card_host,
    plain ui_zoom,
    plain control_center_scale,
    plain theme,
    plain reduce_motion,
    plain language,
    plain touch_mode,
    plain three_finger_tap,
    plain four_finger_tap,
    plain osc_opacity,
    plain osc_scale,
    plain osc_stick_mode,
    plain stream_orientation,
    plain picture_position_x,
    plain picture_position_y,
    plain audio_haptics_scene,
    plain audio_haptics_target,
    plain audio_haptics_intensity,
    plain mobile_bitrate_kbps,
    ;
    bool hdr,
    bool hdr_desktop_brightness,
    bool prefer_yuv444,
    bool sdr_10bit,
    bool play_audio_on_host,
    bool mute_audio,
    bool mute_on_focus_loss,
    bool audio_passthrough,
    bool windowed_launcher,
    bool align_video_top,
    bool vrr,
    bool vsync,
    bool fractional_vsync,
    bool overlay,
    bool compact_overlay_device_info,
    bool mouse_nav_buttons,
    bool native_touchpad,
    bool right_alt_as_meta,
    bool swap_macos_modifiers,
    bool capture_system_keys,
    bool system_keys_fullscreen_only,
    bool controllers,
    bool multi_controller,
    bool swap_face_buttons,
    bool controller_motion,
    bool controller_audio,
    bool back_opens_menu,
    bool back_as_guide,
    bool controller_mouse,
    bool mouse_fixed_step,
    bool gamepad_touchpad_as_mouse,
    bool disable_rumble,
    bool background_controllers,
    bool microphone,
    bool mic_noise_suppression,
    bool mic_auto_gain,
    bool cursor_shapes,
    bool hide_connection_warnings,
    bool client_roaming,
    bool roaming_metered,
    bool jumbo_frames,
    bool internet_play,
    bool wake_on_lan,
    bool usb_forwarding,
    bool clipboard_sync,
    bool keyboard_follows_text_fields,
    bool dual_screen,
    bool auto_reconnect,
    bool virtual_display,
    bool full_range,
    bool frame_warp,
    bool console_home,
    bool quick_resume,
    bool input_only_any_host,
    bool settings_more_open,
    bool setup_card_seen,
    bool high_contrast,
    bool show_debug_settings,
    bool check_updates,
    bool wake_relay,
    bool steamos_dock_vrr_recovery,
    bool minimize_to_tray,
    bool pointer_region_lock,
    bool disable_ui_gamepad,
    bool floating_stream_button,
    bool pinch_to_zoom,
    bool show_onscreen_controls,
    bool osc_auto_hide,
    bool osc_only_l3_r3,
    bool osc_haptics,
    bool safe_area_fit,
    bool flip_screen,
    bool device_haptics_fallback,
    bool audio_haptics,
    bool hdr_max_brightness,
    bool gamepad_motion_fallback,
    bool mic_allow_bluetooth,
    bool ui_sounds,
    ;
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_field_matches_every_serialized_bool_setting() {
        let defaults = Settings::default();
        let serialized = serde_json::to_value(&defaults).expect("serialize default Settings");
        let object = serialized.as_object().expect("Settings serializes as JSON object");
        let mut bool_count = 0;
        for (key, value) in object {
            match value.as_bool() {
                Some(expected) => {
                    bool_count += 1;
                    assert_eq!(
                        defaults.bool_field(key),
                        Some(expected),
                        "Settings::bool_field({key:?}) drifted from serde_json"
                    );
                }
                None => {
                    assert_eq!(
                        defaults.bool_field(key),
                        None,
                        "non-bool field {key:?} must not return Some from bool_field"
                    );
                }
            }
        }
        assert!(bool_count >= 50, "expected all boolean Settings fields, found {bool_count}");
        assert_eq!(defaults.bool_field("unknown_setting_key"), None);

        let mut flipped = defaults;
        flipped.hdr = !flipped.hdr;
        flipped.wake_relay = !flipped.wake_relay;
        assert_eq!(flipped.bool_field("hdr"), Some(flipped.hdr));
        assert_eq!(flipped.bool_field("wake_relay"), Some(flipped.wake_relay));
    }
}
