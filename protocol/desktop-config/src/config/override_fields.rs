//! Field-wise read, write, and diff dispatch for [`Settings`], avoiding full-struct JSON
//! round-trips in [`super::Overrides`] and per-frame UI checks.

use super::{Settings, migrate};

macro_rules! settings_fields {
    (
        $(plain $field:ident),* $(,)?
        ;
        $(bool $bool_field:ident),* $(,)?
        ;
        $(retired $retired_key:literal => $retired_field:ident),* $(,)?
    ) => {
        pub(crate) fn apply_field(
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
                "mcp_human_takeover_cooldown_ms" => {
                    out.mcp_human_takeover_cooldown_ms = migrate::mcp_cooldown_ms(value)?;
                }
                "mcp_max_actions_per_sec" => {
                    out.mcp_max_actions_per_sec = migrate::mcp_max_actions_per_sec(value)?;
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

        pub(crate) fn capture_field(settings: &Settings, key: &str) -> serde_json::Value {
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
                "mcp_human_takeover_cooldown_ms" => {
                    serde_json::to_value(settings.mcp_human_takeover_cooldown_ms).expect("setting serialize")
                }
                "mcp_max_actions_per_sec" => {
                    serde_json::to_value(settings.mcp_max_actions_per_sec).expect("setting serialize")
                }
                other => {
                    // Fallback ensures any future field added before updating this table still captures.
                    let all = serde_json::to_value(settings).expect("settings serialize");
                    all.get(other).cloned().unwrap_or(serde_json::Value::Null)
                }
            }
        }

        pub fn field_differs(a: &Settings, b: &Settings, key: &str) -> Option<bool> {
            match key {
                $(stringify!($field) => Some(a.$field != b.$field),)*
                $(stringify!($bool_field) => Some(a.$bool_field != b.$bool_field),)*
                "virtual_display_scale" => {
                    Some(a.virtual_display_scale != b.virtual_display_scale)
                }
                "virtual_display_dpi" => Some(a.virtual_display_dpi != b.virtual_display_dpi),
                "mcp_human_takeover_cooldown_ms" => {
                    Some(a.mcp_human_takeover_cooldown_ms != b.mcp_human_takeover_cooldown_ms)
                }
                "mcp_max_actions_per_sec" => {
                    Some(a.mcp_max_actions_per_sec != b.mcp_max_actions_per_sec)
                }
                $($retired_key => Some(a.$retired_field != b.$retired_field),)*
                _ => None,
            }
        }

        fn hash_key(
            settings: &Settings,
            key: &str,
            seed: u64,
            h: &mut std::collections::hash_map::DefaultHasher,
        ) {
            use std::hash::Hash;
            key.hash(h);
            match key {
                "stream_menu_buttons" => {
                    hash_stream_menu_buttons(&settings.stream_menu_buttons, seed, h);
                }
                "packet_size" => settings.packet_size.hash(h),
                $(stringify!($field) => hash_serialized(&settings.$field, h),)*
                $(stringify!($bool_field) => settings.$bool_field.hash(h),)*
                "virtual_display_scale" => settings.virtual_display_scale.hash(h),
                "virtual_display_dpi" => settings.virtual_display_dpi.hash(h),
                "mcp_human_takeover_cooldown_ms" => settings.mcp_human_takeover_cooldown_ms.hash(h),
                "mcp_max_actions_per_sec" => settings.mcp_max_actions_per_sec.hash(h),
                $($retired_key => hash_serialized(&settings.$retired_field, h),)*
                _ => {}
            }
        }

        fn hash_all(
            settings: &Settings,
            seed: u64,
            h: &mut std::collections::hash_map::DefaultHasher,
        ) {
            use std::hash::Hash;
            seed.hash(h);
            settings.packet_size.hash(h);
            $(
                if stringify!($field) == "stream_menu_buttons" {
                    hash_stream_menu_buttons(&settings.stream_menu_buttons, seed, h);
                } else {
                    hash_serialized(&settings.$field, h);
                }
            )*
            $(settings.$bool_field.hash(h);)*
            settings.virtual_display_scale.hash(h);
            settings.virtual_display_dpi.hash(h);
            settings.mcp_human_takeover_cooldown_ms.hash(h);
            settings.mcp_max_actions_per_sec.hash(h);
        }

        impl Settings {
            /// Reads a boolean setting by its JSON key without allocating or serializing the struct.
            pub fn bool_field(&self, key: &str) -> Option<bool> {
                match key {
                    $(stringify!($bool_field) => Some(self.$bool_field),)*
                    _ => None,
                }
            }

            /// Zero-allocation 128-bit digest of every field in [`Settings`] for UI dirty checks.
            pub fn digest(&self) -> (u64, u64) {
                use std::hash::Hasher;
                const SEED_A: u64 = 0x9e37_79b9_7f4a_7c15;
                const SEED_B: u64 = 0xbf58_476d_1ce4_e5b9;
                let mut a = std::collections::hash_map::DefaultHasher::new();
                let mut b = std::collections::hash_map::DefaultHasher::new();
                hash_all(self, SEED_A, &mut a);
                hash_all(self, SEED_B, &mut b);
                (a.finish(), b.finish())
            }

            /// Zero-allocation 128-bit digest of the named `keys` in [`Settings`] for row diff checks.
            pub fn keys_digest(&self, keys: &[&str]) -> (u64, u64) {
                use std::hash::{Hash, Hasher};
                const SEED_A: u64 = 0x9e37_79b9_7f4a_7c15;
                const SEED_B: u64 = 0xbf58_476d_1ce4_e5b9;
                let mut a = std::collections::hash_map::DefaultHasher::new();
                let mut b = std::collections::hash_map::DefaultHasher::new();
                SEED_A.hash(&mut a);
                SEED_B.hash(&mut b);
                for key in keys {
                    hash_key(self, key, SEED_A, &mut a);
                    hash_key(self, key, SEED_B, &mut b);
                }
                (a.finish(), b.finish())
            }
        }
    };
}

struct HashWriter<'a>(&'a mut std::collections::hash_map::DefaultHasher);

impl std::io::Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use std::hash::Hasher;
        self.0.write(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hash_serialized<T: serde::Serialize>(
    value: &T,
    h: &mut std::collections::hash_map::DefaultHasher,
) {
    use std::hash::Hasher;
    let _ = serde_json::to_writer(HashWriter(h), value);
    h.write_u8(0xff);
}

fn hash_stream_menu_buttons(
    buttons: &nightjar_policy::stream_menu::Buttons,
    seed: u64,
    h: &mut std::collections::hash_map::DefaultHasher,
) {
    use std::hash::{Hash, Hasher};
    buttons.len().hash(h);
    let mut acc = 0u64;
    for (k, v) in buttons {
        let mut entry = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut entry);
        k.cap().hash(&mut entry);
        v.hash(&mut entry);
        acc = acc.wrapping_add(entry.finish());
    }
    acc.hash(h);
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
    plain sound_buffer,
    plain sound_period,
    plain window_mode,
    plain video_scaling,
    plain screen_timeout_minutes,
    plain frame_pacing,
    plain overlay_mode,
    plain overlay_position,
    plain overlay_size,
    plain overlay_panel_opacity,
    plain compact_overlay_metrics,
    plain mouse_mode,
    plain mouse_speed,
    plain scroll_speed,
    plain emulated_controller,
    plain guide_hold_ms,
    plain gamepad_quit_combo,
    plain gamepad_menu_combo,
    plain stream_menu_buttons,
    plain client_command_start,
    plain client_command_end,
    plain gamepad_radial_wheel_button,
    plain radial_wheel_slots,
    plain control_center_favorites,
    plain analog_scrolling,
    plain mouse_emulation_sensitivity,
    plain deadzone,
    plain stick_outer_deadzone,
    plain trigger_deadzone,
    plain rumble_feel,
    plain siri_remote_use,
    plain gyro_button,
    plain decoder,
    plain pyrowave_decoder,
    plain native_decoding,
    plain renderer,
    plain graphics_card,
    plain display_output,
    plain amd_low_latency_decode,
    plain steam_controller_direct,
    plain mic_echo_cancel,
    plain mic_gain,
    plain mic_input_device,
    plain network_grace_ms,
    plain usb_auto,
    plain usb_ignored,
    plain settings_more_sections,
    plain second_screen_width,
    plain second_screen_height,
    plain host_display,
    plain error_correction,
    plain hdr_format,
    plain frame_generation,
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
    plain hdr_white_nits,
    plain work_shortcut_mode,
    ;
    bool hdr,
    bool hdr_screen_switch,
    bool hdr_desktop_brightness,
    bool prefer_yuv444,
    bool sdr_10bit,
    bool spatial_sound,
    bool play_audio_on_host,
    bool mute_audio,
    bool mute_on_focus_loss,
    bool audio_passthrough,
    bool windowed_launcher,
    bool align_video_top,
    bool vrr,
    bool vrr_tear_free,
    bool vsync,
    bool fractional_vsync,
    bool phase_lock,
    bool overlay,
    bool compact_overlay_device_info,
    bool mouse_nav_buttons,
    bool native_touchpad,
    bool exclusive_trackpad,
    bool right_alt_as_meta,
    bool swap_macos_modifiers,
    bool shift_wheel_vertical,
    bool raw_mouse,
    bool capture_system_keys,
    bool system_keys_fullscreen_only,
    bool controllers,
    bool multi_controller,
    bool swap_face_buttons,
    bool controller_motion,
    bool controller_audio,
    bool back_opens_menu,
    bool back_as_guide,
    bool home_button_home_screen,
    bool controller_mouse,
    bool gamepad_radial_wheel,
    bool mouse_fixed_step,
    bool gamepad_touchpad_as_mouse,
    bool background_controllers,
    bool local_steam_buttons,
    bool steam_game_layout,
    bool microphone,
    bool mic_noise_suppression,
    bool mic_auto_gain,
    bool hide_connection_warnings,
    bool client_command_wait,
    bool stream_tips,
    bool client_roaming,
    bool roaming_metered,
    bool jumbo_frames,
    bool webos_root_tune,
    bool wifi_keepawake,
    bool internet_play,
    bool wake_on_lan,
    bool usb_forwarding,
    bool usb_auto_forwarding,
    bool clipboard_sync,
    bool keyboard_follows_text_fields,
    bool pc_keyboard_function_keys,
    bool pc_keyboard_number_row,
    bool pc_keyboard_navigation_keys,
    bool dual_screen,
    bool auto_reconnect,
    bool virtual_display,
    bool full_range,
    bool frame_warp,
    bool motion_cover,
    bool console_home,
    bool webos_game_mode,
    bool quick_resume,
    bool input_only_any_host,
    bool settings_more_open,
    bool setup_card_seen,
    bool moonlight_offer_seen,
    bool control_center_opened,
    bool input_monitoring_help_hidden,
    bool native_decoders_note,
    bool balanced_pacing_notice,
    bool high_contrast,
    bool home_artwork,
    bool games_outside,
    bool duo_rail_right,
    bool show_debug_settings,
    bool check_updates,
    bool beta_releases,
    bool wake_relay,
    bool steamos_dock_vrr_recovery,
    bool amd_stable_clocks,
    bool minimize_to_tray,
    bool right_drag_camera,
    bool pointer_region_lock,
    bool disable_ui_gamepad,
    bool floating_stream_button,
    bool floating_button_stick_clicks,
    bool pinch_to_zoom,
    bool show_onscreen_controls,
    bool osc_below,
    bool osc_auto_hide,
    bool osc_only_l3_r3,
    bool osc_haptics,
    bool safe_area_fit,
    bool flip_screen,
    bool external_display,
    bool device_haptics_fallback,
    bool audio_haptics,
    bool hdr_max_brightness,
    bool gamepad_motion_fallback,
    bool mic_allow_bluetooth,
    bool ui_sounds,
    bool mcp_computer_use_enabled,
    bool mcp_troubleshooting_enabled,
    bool mcp_require_session_approval,
    ;
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bool_field_matches_every_serialized_bool_setting() {
        let defaults = Settings::default();
        let serialized = serde_json::to_value(&defaults).expect("serialize default Settings");
        let object = serialized
            .as_object()
            .expect("Settings serializes as JSON object");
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
        assert!(
            bool_count >= 50,
            "expected all boolean Settings fields, found {bool_count}"
        );
        assert_eq!(defaults.bool_field("unknown_setting_key"), None);

        let mut flipped = defaults;
        flipped.hdr = !flipped.hdr;
        flipped.wake_relay = !flipped.wake_relay;
        assert_eq!(flipped.bool_field("hdr"), Some(flipped.hdr));
        assert_eq!(flipped.bool_field("wake_relay"), Some(flipped.wake_relay));
    }

    #[test]
    fn settings_digest_and_keys_digest_detect_field_changes() {
        let base = Settings::default();
        assert_eq!(base.digest(), Settings::default().digest());
        assert_eq!(
            base.keys_digest(&["fps", "hdr"]),
            base.keys_digest(&["fps", "hdr"])
        );

        let mut modified = base.clone();
        modified.fps = 120;
        assert_ne!(modified.digest(), base.digest());
        assert_ne!(modified.keys_digest(&["fps"]), base.keys_digest(&["fps"]));
        assert_eq!(modified.keys_digest(&["hdr"]), base.keys_digest(&["hdr"]));

        let mut menu_changed = base.clone();
        menu_changed
            .stream_menu_buttons
            .insert(nightjar_policy::stream_menu::Hotkey::Y, "overlay".into());
        assert_ne!(menu_changed.digest(), base.digest());
        assert_ne!(
            menu_changed.keys_digest(&["stream_menu_buttons"]),
            base.keys_digest(&["stream_menu_buttons"])
        );

        let mut packet_changed = base.clone();
        packet_changed.packet_size = 1392;
        assert_ne!(packet_changed.digest(), base.digest());
    }
}
