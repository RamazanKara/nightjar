package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.content.res.XmlResourceParser;
import android.preference.PreferenceManager;

import com.limelight.R;
import com.limelight.binding.video.DisplayFrameRatePolicy;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.xmlpull.v1.XmlPullParser;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.function.Function;

import static org.junit.Assert.*;

/** Settings were moved, retitled and reworded, but what users stored must keep working. */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsKeysTest {
    // Every row of the settings screens before the restructure, actions included.
    private static final String[] KEYS_BEFORE = {
            "list_resolution", "list_fps", "seekbar_bitrate_kbps", "video_format", "adaptive_quality_mode",
            "adaptive_quality_min_resolution", "adaptive_quality_min_fps", "checkbox_enable_hdr", "checkbox_vrr",
            "checkbox_yuv444", "gpu_driver", "upscaling_mode", "upscaling_sharpness", "checkbox_stretch_video",
            "host_display_location", "checkbox_virtual_display", "seekbar_virtual_display_scale",
            "keyboard_shortcuts_editor", "seekbar_deadzone", "checkbox_multi_controller", "controller_button_mapping",
            "checkbox_flip_face_buttons", "checkbox_gamepad_motion_sensors", "checkbox_gamepad_motion_fallback",
            "checkbox_vibrate_fallback", "seekbar_vibrate_fallback_strength", "checkbox_gamepad_touchpad_as_mouse",
            "checkbox_mouse_emulation", "analog_scrolling", "checkbox_touchscreen_trackpad", "seekbar_trackpad_speed",
            "seekbar_mouse_speed", "checkbox_mouse_nav_buttons", "checkbox_absolute_mouse_mode",
            "checkbox_show_onscreen_controls", "checkbox_vibrate_osc", "checkbox_only_show_L3R3", "checkbox_onscreen_own_player",
            "list_stream_menu_button_y", "list_stream_menu_button_x", "list_stream_menu_button_lb", "list_stream_menu_button_rb",
            "checkbox_show_guide_button", "seekbar_osc_opacity", "reset_osc", "checkbox_enable_perf_overlay",
            "performance_overlay_mode", "list_audio_config", "checkbox_host_audio", "checkbox_enable_mic",
            "checkbox_enable_audiofx", "checkbox_auto_reconnect",
            "checkbox_enable_pip", "list_languages", "checkbox_small_icon_mode", "help", "latency_benchmark",
            "report_problem", "about_app", "reset_all", "frame_pacing",
            "checkbox_phone_performance_hints",
            "checkbox_fractional_vsync", "checkbox_phase_lock", "checkbox_unlock_fps",
            "checkbox_reduce_refresh_rate", "checkbox_full_range", "checkbox_usb_driver", "checkbox_usb_dualsense",
            "checkbox_usb_dualsense_haptics", "checkbox_usb_bind_all",
            "checkbox_disable_warnings", "export_latency_csv", "checkbox_quick_resume", "checkbox_ui_sounds",
            com.limelight.console.HomeSettings.PREF_KEY,
            "list_virtual_display_dpi", "checkbox_mute_audio", "checkbox_mute_on_focus_loss", "checkbox_dual_screen", "list_resolution_screen2", "checkbox_darken_second_screen",
            "automatic_bitrate", "checkbox_system_keys_fullscreen_only",
    };
    // Rows that open a screen or a dialog and store nothing under their key.
    private static final Set<String> ACTIONS = new HashSet<>(Arrays.asList(
            "gpu_driver", "color_lut", "reset_vendor_key_hangs", "keyboard_shortcuts_editor", "stream_hotkeys", "radial_wheel_places", "controller_button_mapping",
            "controller_players", "controller_test", "cover_controls", "controller_stick_calibration", "gyro_mapping_profiles", "stream_profiles", "performance_overlay_customize", "reset_osc", "check_updates_now", "help", "latency_benchmark", "report_problem", "about_app", "reset_all", "export_latency_csv",
            "pin_lock",
            "backup_and_sync", "plugins",
            "game_info_steamgriddb", "game_info_igdb_client_id", "game_info_igdb_client_secret",
            "network_tests", "private_networks",
            StreamSettings.PACE_CALIBRATION_KEY,
            StreamSettings.HDR_CALIBRATION_KEY,
            StreamSettings.SHARP_COLOR_KEY, StreamSettings.CONTROLLERS_KEY,
            "simple_screen", "simple_back_to_recommended",
            "back_button",
            "controller_shortcuts_help", "controller_shortcut_combos", "controller_button_combos",
            "more_video", "more_display", "more_input", "more_audio", "more_streaming", "more_app", "more_advanced",
            "more_debug", "more_controller"));
    // Stored settings that a picker or a dialog writes without a row of their own.
    private static final Set<String> WRITTEN_BY_PICKERS = new HashSet<>(Arrays.asList(
            "checkbox_unlock_fps", AutoBitrateChoice.SETTINGS_KEY,
            "performance_overlay_mode",
            "checkbox_touchscreen_trackpad", "checkbox_stretch_video",
            "checkbox_yuv444",
            "checkbox_multi_controller", "checkbox_send_controllers",
            "checkbox_virtual_display",
            "checkbox_content_rate_frame_rate",
            "checkbox_back_opens_menu", "checkbox_back_as_guide",
            "checkbox_system_keys_fullscreen_only", "checkbox_roaming_metered", "checkbox_mute_audio",
            MouseModeChoice.PREF,
            com.limelight.console.HomeSettings.PREF_KEY));
    // Stored settings that are read outside PreferenceConfiguration.
    private static final Set<String> READ_ELSEWHERE = new HashSet<>(Arrays.asList(
            com.limelight.ui.ControlCenterFavorites.FAVORITES_KEY,
            "performance_overlay_mode",
            // Picture position: StreamSafeAreaController reads it per screen.
            com.limelight.ui.PicturePosition.PREF,
            "simple_smoothness", "simple_picture", "simple_hdr",
            "simple_vrr_opt_in", "simple_vrr_last",
            "list_stream_menu_button_y", "list_stream_menu_button_x", "list_stream_menu_button_lb", "list_stream_menu_button_rb",
            com.limelight.console.OpenPlay.SETTING,
            // Who is asked about: UsbAnswers reads it when something is plugged in.
            "checkbox_usb_ask",
            com.limelight.outside.GamesOutside.PREF,
            com.limelight.ui.AppTheme.THEME,
            com.limelight.ui.AppTheme.HIGH_CONTRAST,
            com.limelight.ui.AppTheme.HOME_ARTWORK,
            com.limelight.tips.TipBook.SETTING,
            com.limelight.binding.input.GyroDiagnosticOverlay.PREF_SHOW_DIAGNOSTICS,
            com.limelight.ui.AppTheme.UI_SCALE,
            com.limelight.ui.AppTheme.CONTROL_CENTER_SCALE,
            com.limelight.ui.AppTheme.UI_MODE,
            com.limelight.ui.Motion.REDUCE_MOTION,
            com.limelight.update.UpdatePrefs.AUTO_CHECK_PREF_STRING,
            com.limelight.update.UpdatePrefs.BETA_PREF_STRING,
            SettingsCatalogGen.WAKE_RELAY_PREF_STRING,
            SettingRules.SHOW_DEBUG,
            HostDisplayChoice.MAIN_PREF,
            com.limelight.console.HomeSettings.PREF_KEY));
    // Keys of settings that were removed. They must not come back as a setting of another meaning.
    static final Set<String> RETIRED = new HashSet<>(Arrays.asList(
            "checkbox_usb_forwarding",
            "checkbox_gl_render",
            "performance_overlay_opacity",
            "checkbox_auto_bitrate",
            "adaptive_bitrate", "checkbox_rate_change_bitrate", "keep_bitrate",
            "checkbox_trackpad_acceleration",
            "checkbox_disable_rumble", "checkbox_trackpad_acceleration_v2", "checkbox_trackpad_momentum",
            "checkbox_always_dark", "checkbox_oled_black",
            "list_osc_style",
            "checkbox_rust_engine", "rust_engine_default_on",
            "checkbox_experimental_chipset_tuning",
            "checkbox_pyrowave_preacquire", "checkbox_link_probe",
            "experimental_packed_444",
            "checkbox_receive_coalescing",
            "checkbox_tell_host_wireless",
            "checkbox_tell_host_link_speed",
            "checkbox_unbatched_input",
            "checkbox_network_priority",
            "list_decode_queue_frames",
            "checkbox_enable_sops",
            "checkbox_enable_post_stream_toast",
            "checkbox_drop_late_frames",
            "checkbox_host_frame_times",
            "checkbox_real_vrr",
            "checkbox_codec_low_latency",
            "checkbox_vendor_low_latency",
            "checkbox_codec_performance",
            "checkbox_submit_hint",
            "checkbox_codec_direct",
            "checkbox_receive_decode_priority",
            "checkbox_display_queue_recovery",
            "checkbox_covering_decoder_size",
            "checkbox_arr_fixed_timing",
            "checkbox_texture_view",
            "checkbox_gpu_max_clocks",
            "checkbox_tv_display_compatibility",
            "receive_decode_priority_default_on",
            "submit_hint_default_on",
            "codec_low_latency_corruption_off",
            "checkbox_vulkan_front_buffer",
            "checkbox_immediate_release",
            "checkbox_fast_vsync",
            "checkbox_audio_passthrough",
            "conntest_auto"));

    static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
    }

    static Map<String, String> keysInXml() throws Exception {
        Map<String, String> keys = new LinkedHashMap<>();
        try (XmlResourceParser parser = RuntimeEnvironment.getApplication().getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event == XmlPullParser.START_TAG && !"PreferenceCategory".equals(parser.getName())) {
                    String key = parser.getAttributeValue("http://schemas.android.com/apk/res/android", "key");
                    if ("plugins".equals(key)) {
                        // Only the navigation action. PluginStore reads the choice from NightjarLook.saved.
                        assertFalse(parser.getAttributeBooleanValue("http://schemas.android.com/apk/res/android", "persistent", true));
                    }
                    if (key != null) keys.put(key, parser.getName());
                }
            }
        }
        return keys;
    }

    @Before
    public void aScreenWithArr() {
        DisplayFrameRatePolicy.vrrOfferedOverride = true;
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
        DisplayFrameRatePolicy.vrrOfferedOverride = null;
    }

    @Test public void generatedCatalogRetiredAndRenamedTablesMatchTestContract() {
        assertEquals(RETIRED, new HashSet<>(Arrays.asList(SettingsCatalogGen.RETIRED_KEYS)));
        assertArrayEquals(new String[][] {{"performance_overlay_opacity", "performance_overlay_panel_opacity"},
                {"checkbox_auto_bitrate", AutoBitrateChoice.RETIRED_BUSY}}, SettingsCatalogGen.RENAMED_PREFS);
        assertEquals(com.limelight.ui.VideoScaling.STRETCH_PREF, PreferenceConfiguration.STRETCH_PREF_STRING);
    }

    @Test public void theOverlayPositionDefaultsToTopLeftAndAnUnknownValueReadsAsIt() {
        assertEquals("top_left", PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).overlayPosition);
        for (String key : RuntimeEnvironment.getApplication().getResources().getStringArray(R.array.overlay_position_values)) {
            prefs().edit().putString("performance_overlay_position", key).commit();
            assertEquals(key, PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).overlayPosition);
        }
        prefs().edit().putString("performance_overlay_position", "middle").commit();
        assertEquals("top_left", PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).overlayPosition);
    }

    @Test
    public void soundBufferChoicesDefaultToAutomaticAndAcceptEveryFixedValue() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(0, PreferenceConfiguration.readPreferences(app).soundBufferMs);
        for (String value : app.getResources().getStringArray(R.array.sound_buffer_values)) {
            prefs().edit().putString(PreferenceConfiguration.SOUND_BUFFER_PREF_STRING, value).commit();
            int expected = "auto".equals(value) ? 0 : Integer.parseInt(value);
            assertEquals(value, expected, PreferenceConfiguration.readPreferences(app).soundBufferMs);
        }
        prefs().edit().putString(PreferenceConfiguration.SOUND_BUFFER_PREF_STRING, "future").commit();
        assertEquals(0, PreferenceConfiguration.readPreferences(app).soundBufferMs);
    }

    @Test public void tapGestureActionsPersistIndependentlyAndMatchThePickerValues() {
        String[] actions = RuntimeEnvironment.getApplication().getResources()
                .getStringArray(R.array.three_finger_tap_values);
        assertArrayEquals(new String[] {"keyboard", "middle_click", "desktop_controls", "none", "pc_keyboard"}, actions);
        assertEquals(actions.length, RuntimeEnvironment.getApplication().getResources()
                .getStringArray(R.array.three_finger_tap_names).length);
        for (String three : actions) {
            for (String four : actions) {
                prefs().edit().putString("list_three_finger_tap", three)
                        .putString("list_four_finger_tap", four).commit();
                PreferenceConfiguration read = PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication());
                assertEquals(three, read.threeFingerTap);
                assertEquals(four, read.fourFingerTap);
            }
        }
    }

    @Test
    public void everyKeyInPreferencesXmlIsUniqueAndNoRetiredKeyIsBack() throws Exception {
        List<String> all = new ArrayList<>();
        try (XmlResourceParser parser = RuntimeEnvironment.getApplication().getResources().getXml(R.xml.preferences)) {
            for (int event = parser.getEventType(); event != XmlPullParser.END_DOCUMENT; event = parser.next()) {
                if (event == XmlPullParser.START_TAG) {
                    String key = parser.getAttributeValue("http://schemas.android.com/apk/res/android", "key");
                    if (key != null) all.add(key);
                }
            }
        }
        Set<String> seen = new HashSet<>();
        for (String key : all) assertTrue("Duplicate preference key: " + key, seen.add(key));
        for (String key : RETIRED) assertFalse("Retired key is back: " + key, seen.contains(key));
    }

    @Test
    public void accessibilityKeysAreSettingsWithTheirDefaults() throws Exception {
        Map<String, String> keys = keysInXml();
        for (String key : new String[] {com.limelight.ui.AppTheme.UI_SCALE, com.limelight.ui.AppTheme.CONTROL_CENTER_SCALE,
                com.limelight.ui.AppTheme.UI_MODE, com.limelight.ui.AppTheme.HIGH_CONTRAST,
                com.limelight.ui.AppTheme.HOME_ARTWORK, com.limelight.ui.Motion.REDUCE_MOTION}) {
            assertTrue("Missing: " + key, keys.containsKey(key));
        }
        assertEquals("list_ui_scale", com.limelight.ui.AppTheme.UI_SCALE);
        assertEquals("list_control_center_scale", com.limelight.ui.AppTheme.CONTROL_CENTER_SCALE);
        assertEquals("list_ui_mode", com.limelight.ui.AppTheme.UI_MODE);
        assertEquals("checkbox_high_contrast", com.limelight.ui.AppTheme.HIGH_CONTRAST);
        assertEquals("checkbox_home_artwork", com.limelight.ui.AppTheme.HOME_ARTWORK);
        assertTrue(com.limelight.ui.AppTheme.isHomeArtworkEnabled(RuntimeEnvironment.getApplication()));
        assertEquals("list_reduce_motion", com.limelight.ui.Motion.REDUCE_MOTION);
    }

    @Test
    public void everyKeyFromBeforeTheRestructureIsStillASetting() throws Exception {
        Map<String, String> keys = keysInXml();
        for (String key : KEYS_BEFORE) {
            assertTrue("Missing or renamed: " + key, keys.containsKey(StreamSettings.currentKey(key)) || WRITTEN_BY_PICKERS.contains(key));
        }
        assertEquals(KEYS_BEFORE.length, new HashSet<>(Arrays.asList(KEYS_BEFORE)).size());
    }

    /** A stored value, one other value, and what the stream configuration reads from it. */
    private static final class Read {
        final Object a, b;
        final Function<PreferenceConfiguration, Object> field;

        Read(Object a, Object b, Function<PreferenceConfiguration, Object> field) {
            this.a = a;
            this.b = b;
            this.field = field;
        }
    }

    private static Map<String, Read> reads() {
        Map<String, Read> reads = new LinkedHashMap<>();
        reads.put("list_resolution", new Read("1280x720", "1920x1080", c -> c.width));
        reads.put("list_fps", new Read("30", "60", c -> c.fps));
        reads.put("seekbar_bitrate_kbps", new Read(10000, 45500, c -> c.bitrate));
        reads.put("list_mobile_bitrate_kbps", new Read("0", "10000", c -> c.mobileBitrateLimit));
        reads.put("video_format", new Read("auto", "neverh265", c -> c.videoFormat));
        reads.put("adaptive_quality_mode", new Read("off", "motion", c -> c.adaptiveQualityMode));
        reads.put("adaptive_quality_min_resolution", new Read("720", "360", c -> c.qualityMinShortEdge));
        reads.put("adaptive_quality_min_fps", new Read("30", "60", c -> c.qualityMinFps));
        reads.put("checkbox_thermal_protection", new Read(false, true, c -> c.thermalProtection));
        reads.put(AutoBitrateChoice.SETTINGS_KEY, new Read("pc", "keep", c -> c.keepBitrate));
        reads.put("checkbox_enable_hdr", new Read(false, true, c -> c.enableHdr));
        reads.put("checkbox_hdr_max_brightness", new Read(false, true, c -> c.hdrMaxBrightness));
        reads.put("checkbox_hdr_window_color_mode", new Read(false, true, c -> c.hdrWindowColorMode));
        reads.put("checkbox_enable_sdr_10bit", new Read(false, true, c -> c.enableSdr10Bit));
        reads.put("checkbox_vrr", new Read(false, true, c -> c.vrr));
        reads.put("checkbox_content_rate_frame_rate", new Read(false, true, c -> c.contentRateFrameRate));
        reads.put("frame_pacing", new Read("balanced", "latency", c -> c.framePacing));
        reads.put("checkbox_reduce_refresh_rate", new Read(false, true, c -> c.reduceRefreshRate));
        reads.put("upscaling_mode", new Read("off", "fsr1", c -> c.upscalingMode));
        reads.put("upscaling_sharpness", new Read(50, 80, c -> c.upscalingSharpness));
        reads.put("checkbox_stretch_video", new Read(false, true, c -> c.videoScaling));
        reads.put(com.limelight.ui.VideoScaling.PREF, new Read("fit", "fill", c -> c.videoScaling));
        reads.put("video_alignment", new Read("center", "top", c -> c.videoAlignment));
        reads.put("screen_timeout_minutes", new Read("0", "10", c -> c.screenTimeoutMinutes));
        reads.put("stream_orientation", new Read("auto", "rotate", c -> c.streamOrientation));
        reads.put("checkbox_yuv444", new Read(false, true, c -> c.enableYuv444));
        reads.put("checkbox_full_range", new Read(false, true, c -> c.fullRange));
        reads.put("checkbox_virtual_display", new Read(false, true, c -> c.virtualDisplay));
        reads.put("seekbar_virtual_display_scale", new Read(100, 150, c -> c.virtualDisplayScale));
        reads.put("list_virtual_display_dpi", new Read("0", "150", c -> c.virtualDisplayDpi));
        reads.put("checkbox_multi_controller", new Read(true, false, c -> c.multiController));
        reads.put("checkbox_send_controllers", new Read(true, false, c -> c.sendControllers));
        reads.put("seekbar_deadzone", new Read(7, 12, c -> c.deadzonePercentage));
        reads.put("seekbar_stick_outer_deadzone", new Read(0, 20, c -> c.stickOuterDeadzonePercentage));
        reads.put("seekbar_trigger_deadzone", new Read(2, 10, c -> c.triggerDeadzonePercentage));
        reads.put("checkbox_flip_face_buttons", new Read(false, true, c -> c.flipFaceButtons));
        reads.put("checkbox_mouse_emulation", new Read(true, false, c -> c.mouseEmulation));
        reads.put("gamepad_radial_wheel", new Read(false, true, c -> c.gamepadRadialWheel));
        reads.put("list_gamepad_radial_wheel_button", new Read("start", "guide", c -> c.gamepadRadialWheelButton));
        reads.put("analog_scrolling", new Read("right", "left", c -> c.analogStickForScrolling));
        reads.put("checkbox_mouse_emulation_fixed_step", new Read(false, true, c -> c.mouseEmulationFixedStep));
        reads.put("seekbar_mouse_emulation_sensitivity", new Read(100, 150, c -> c.mouseEmulationSensitivity));
        reads.put("checkbox_back_as_meta", new Read(false, true, c -> c.backAsMeta));
        reads.put("checkbox_back_opens_menu", new Read(false, true, c -> c.backOpensMenu));
        reads.put("list_rumble_feel", new Read("standard", "strong", c -> c.disableRumble ? "off" : c.rumbleFeel));
        reads.put("list_gamepad_quit_combo", new Read("off", "lb_rb_a_b", c -> c.gamepadQuitCombo));
        reads.put("list_gamepad_menu_combo", new Read("start_select_lb_rb", "start_select", c -> c.gamepadMenuCombo));
        reads.put("checkbox_back_as_guide", new Read(false, true, c -> c.backAsGuide));
        reads.put("list_guide_menu_hold", new Read("0", "1500", c -> c.guideMenuHoldMs));
        reads.put("checkbox_capture_system_keys", new Read(true, false, c -> c.captureSystemKeys));
        reads.put("checkbox_system_keys_fullscreen_only", new Read(false, true, c -> c.systemKeysFullscreenOnly));
        reads.put("checkbox_right_alt_as_meta", new Read(false, true, c -> c.rightAltAsMeta));
        reads.put("list_work_shortcut_mode", new Read("smart", "remote", c -> c.workShortcutMode));
        reads.put("checkbox_keyboard_follows_text_fields", new Read(true, false, c -> c.keyboardFollowsTextFields));
        reads.put("checkbox_clipboard_sync", new Read(false, true, c -> c.clipboardSync));
        reads.put("checkbox_gamepad_touchpad_as_mouse", new Read(false, true, c -> c.gamepadTouchpadAsMouse));
        reads.put("checkbox_gamepad_motion_sensors", new Read(true, false, c -> c.gamepadMotionSensors));
        reads.put("checkbox_gamepad_motion_fallback", new Read(false, true, c -> c.gamepadMotionSensorsFallbackToDevice));
        reads.put("list_gyro_button", new Read("always", "hold_l2", c -> c.gyroButton));
        reads.put("checkbox_report_device_battery", new Read(false, true, c -> c.reportDeviceBattery));
        reads.put("checkbox_vibrate_fallback", new Read(false, true, c -> c.vibrateFallbackToDevice));
        reads.put("checkbox_vibrate_always", new Read(false, true, c -> c.vibrateAlways));
        reads.put("seekbar_vibrate_fallback_strength", new Read(100, 150, c -> c.vibrateFallbackToDeviceStrength));
        reads.put("list_steam_haptics_target", new Read("controller", "device", c -> c.steamHapticsTarget));
        reads.put("list_emulated_controller", new Read("auto", "steam", c -> c.emulatedController));
        reads.put("checkbox_usb_driver", new Read(true, false, c -> c.usbDriver));
        reads.put("checkbox_usb_bind_all", new Read(false, true, c -> c.bindAllUsb));
        reads.put("checkbox_usb_dualsense", new Read(false, true, c -> c.usbDualSense));
        reads.put("checkbox_usb_dualsense_haptics", new Read(false, true, c -> c.usbDualSenseHaptics));
        reads.put("checkbox_waveform_rumble_fallback", new Read(false, true, c -> c.waveformRumbleFallback));
        reads.put("checkbox_usb_switch_pro", new Read(false, true, c -> c.usbSwitchPro));
        reads.put("checkbox_usb_auto_forwarding", new Read(true, false, c -> c.usbAutoForwarding));
        reads.put("checkbox_touchscreen_trackpad", new Read(true, false, c -> c.touchscreenTrackpad));
        reads.put(com.limelight.binding.input.touch.TouchMode.PREF, new Read("trackpad", "local_cursor", c -> c.touchMode));
        reads.put("seekbar_trackpad_speed", new Read(100, 200, c -> c.trackpadSpeed));
        reads.put("seekbar_local_cursor_speed", new Read(100, 200, c -> c.localCursorSpeed));
        reads.put("list_trackpad_acceleration_curve", new Read("medium", "strong", c -> c.trackpadAcceleration ? c.trackpadAccelerationCurve : "off"));
        reads.put("list_trackpad_momentum_glide", new Read("off", "long", c -> c.trackpadMomentum ? c.trackpadMomentumGlide : "off"));
        reads.put("list_trackpad_area", new Read("full", "right_half", c -> c.trackpadArea));
        reads.put("list_three_finger_tap", new Read("keyboard", "middle_click", c -> c.threeFingerTap));
        reads.put("list_four_finger_tap", new Read("none", "desktop_controls", c -> c.fourFingerTap));
        reads.put("checkbox_multi_touch_finger_taps", new Read(false, true, c -> c.multiTouchFingerTaps));
        reads.put("checkbox_finger_tap_on_cancel", new Read(false, true, c -> c.fingerTapOnCancel));
        reads.put("checkbox_pinch_to_zoom", new Read(false, true, c -> c.pinchToZoom));
        reads.put("list_pc_keyboard_layout", new Read("auto", "de", c -> c.pcKeyboardLayout));
        reads.put("seekbar_pc_keyboard_size", new Read(50, 60, c -> c.pcKeyboardSize));
        reads.put("seekbar_pc_keyboard_opacity", new Read(90, 60, c -> c.pcKeyboardOpacity));
        reads.put("checkbox_pc_keyboard_function_keys", new Read(true, false, c -> c.pcKeyGroups.function));
        reads.put("checkbox_pc_keyboard_number_row", new Read(true, false, c -> c.pcKeyGroups.numbers));
        reads.put("checkbox_pc_keyboard_navigation_keys", new Read(true, false, c -> c.pcKeyGroups.navigation));
        reads.put("seekbar_mouse_speed", new Read(100, 200, c -> c.mouseSpeed));
        reads.put("seekbar_trackpad_sensitivity_x", new Read(100, -100, c -> c.trackpadSensitivityX));
        reads.put("seekbar_trackpad_sensitivity_y", new Read(100, -100, c -> c.trackpadSensitivityY));
        reads.put("seekbar_trackpad_scroll_speed", new Read(50, 100, c -> c.trackpadScrollSpeed));
        reads.put("checkbox_trackpad_swap_axis", new Read(false, true, c -> c.trackpadSwapAxis));
        reads.put("checkbox_native_touchpad", new Read(false, true, c -> c.nativeTouchpad));
        reads.put("stylus_button_primary", new Read("default", "key_ctrl_z", c -> c.stylusButtonPrimary));
        reads.put("stylus_button_secondary", new Read("default", "key_shift", c -> c.stylusButtonSecondary));
        reads.put("stylus_button_tertiary", new Read("default", "key_space", c -> c.stylusButtonTertiary));
        reads.put("stylus_button_tail", new Read("default", "control_center", c -> c.stylusButtonTail));
        reads.put("checkbox_mouse_nav_buttons", new Read(false, true, c -> c.mouseNavButtons));
        reads.put("checkbox_local_mouse_cursor", new Read(false, true, c -> c.localMouseCursor));
        reads.put("checkbox_absolute_mouse_mode", new Read(false, true, c -> c.absoluteMouseMode));
        reads.put(MouseModeChoice.PREF, new Read("captured", "automatic", c -> c.mouseMode));
        reads.put("checkbox_input_only_any_host", new Read(false, true, c -> c.inputOnlyAnyHost));
        reads.put("checkbox_show_onscreen_controls", new Read(false, true, c -> c.onscreenController));
        reads.put("checkbox_osc_below", new Read(false, true, c -> c.oscBelow));
        reads.put("checkbox_osc_auto_hide", new Read(false, true, c -> c.oscAutoHideOnController));
        reads.put("checkbox_vibrate_osc", new Read(true, false, c -> c.vibrateOsc));
        reads.put("checkbox_only_show_L3R3", new Read(false, true, c -> c.onlyL3R3));
        reads.put("checkbox_onscreen_own_player", new Read(false, true, c -> c.onscreenOwnPlayer));
        reads.put("checkbox_show_guide_button", new Read(true, false, c -> c.showGuideButton));
        reads.put("checkbox_show_touchpad_button", new Read(false, true, c -> c.showTouchpadButton));
        reads.put("checkbox_osc_steam_controls", new Read(false, true, c -> c.oscSteamControls));
        reads.put("seekbar_osc_opacity", new Read(90, 50, c -> c.oscOpacity));
        reads.put("checkbox_spatial_sound", new Read(false, true, c -> c.spatialSound));
        reads.put("checkbox_sound_as_media", new Read(false, true, c -> c.soundAsMedia));
        reads.put("checkbox_host_audio", new Read(false, true, c -> c.playHostAudio));
        reads.put("checkbox_enable_mic", new Read(false, true, c -> c.enableMic));
        reads.put("list_mic_echo_cancel", new Read("auto", "off", c -> c.micEcho));
        reads.put("checkbox_mic_noise_suppression", new Read(true, false, c -> c.micNoiseSuppression));
        reads.put("checkbox_mic_auto_gain", new Read(false, true, c -> c.micAutoGain));
        reads.put("seekbar_mic_gain", new Read(100, 150, c -> c.micGainPercent));
        reads.put("list_mic_input_device", new Read("auto", "usb", c -> c.micInputDevice));
        reads.put("checkbox_mic_allow_bluetooth", new Read(false, true, c -> c.micAllowBluetooth));
        reads.put("checkbox_mic_button", new Read(true, false, c -> c.micButton));
        reads.put("list_rtx_hdr", new Read("host", "on", c -> c.rtxHdr));
        reads.put("list_rtx_video", new Read("host", "on", c -> c.rtxVideo));
        reads.put("checkbox_floating_menu_button", new Read(false, true, c -> c.floatingMenuButton));
        reads.put("list_osc_stick_mode", new Read("floating", "fixed", c -> c.oscFloatingSticks ? "floating" : "fixed"));
        reads.put("seekbar_osc_stick_deadzone", new Read(8, 15, c -> c.oscStickDeadzone));
        reads.put("checkbox_enable_audiofx", new Read(false, true, c -> c.enableAudioFx));
        reads.put("list_audio_passthrough_format", new Read("off", "ac3", c -> c.audioPassthrough ? c.audioPassthroughCodec : -1));
        reads.put("checkbox_audio_haptics", new Read(false, true, c -> c.audioHaptics));
        reads.put("list_audio_haptics_scene", new Read("auto", "music", c -> c.audioHapticsScene));
        reads.put("list_audio_haptics_target", new Read("device", "both", c -> c.audioHapticsTarget));
        reads.put("seekbar_audio_haptics_intensity", new Read(100, 150, c -> c.audioHapticsIntensity));
        reads.put("seekbar_audio_haptics_noise_gate", new Read(15, 40, c -> c.audioHapticsNoiseGate));
        reads.put("audio_output_device", new Read("auto", "hdmi", c -> c.audioOutputDevice));
        reads.put("list_sound_buffer", new Read("auto", "20", c -> c.soundBufferMs));
        reads.put("checkbox_mute_audio", new Read(false, true, c -> c.muteAudio));
        reads.put("checkbox_mute_on_focus_loss", new Read(false, true, c -> c.muteOnFocusLoss));
        reads.put("list_during_calls", new Read("pause", "keep", c -> c.keepPlayingDuringCalls));
        reads.put("checkbox_dual_screen", new Read(false, true, c -> c.dualScreen));
        reads.put("checkbox_darken_second_screen", new Read(false, true, c -> c.darkenSecondScreen));
        reads.put("list_resolution_screen2", new Read("native", "1920x1080", c -> c.secondScreenResolution));
        reads.put("checkbox_enable_perf_overlay", new Read(false, true, c -> c.enablePerfOverlay));
        reads.put("performance_overlay_position", new Read("top_left", "bottom_right", c -> c.overlayPosition));
        reads.put("performance_overlay_size", new Read("auto", "75", c -> c.overlaySize == 0 ? "auto" : "" + c.overlaySize));
        reads.put("performance_overlay_panel_opacity", new Read(80, 60, c -> c.overlayOpacity));
        reads.put("checkbox_compact_overlay_device_info", new Read(false, true, c -> c.compactOverlayDeviceInfo));
        reads.put("checkbox_enable_pip", new Read(false, true, c -> c.enablePip));
        reads.put("checkbox_auto_reconnect", new Read(false, true, c -> c.autoReconnect));
        reads.put("checkbox_auto_quick_suspend", new Read(false, true, c -> c.autoQuickSuspend));
        reads.put("list_network_grace", new Read("0", "30", c -> c.networkGraceSeconds));
        reads.put("list_hdr_format", new Read("auto", "hdr10", c -> c.hdrFormat));
        reads.put("list_fec_choice", new Read("host", "20", c -> c.fecChoice));
        reads.put("checkbox_disable_warnings", new Read(true, false, c -> c.disableWarnings));
        reads.put("list_languages", new Read("default", "de", c -> c.language));
        reads.put("checkbox_small_icon_mode", new Read(false, true, c -> c.smallIconMode));
        reads.put("checkbox_quick_resume", new Read(false, true, c -> c.quickResume));
        reads.put("checkbox_ui_sounds", new Read(true, false, c -> c.uiSounds));
        reads.put("list_hevc_low_latency_mode", new Read("auto", "on", c -> c.hevcLowLatencyMode));
        reads.put("list_av1_low_latency_mode", new Read("auto", "off", c -> c.av1LowLatencyMode));
        reads.put("list_mtk_low_latency_mode", new Read("auto", "boost", c -> c.mtkLowLatencyMode));
        reads.put("list_low_latency_release_mode", new Read("standard", "host_timing", c -> c.lowLatencyReleaseMode));
        reads.put("custom_decoder_flags", new Read("", "low-latency=0", c -> c.customDecoderFlags));
        reads.put("checkbox_phone_performance_hints", new Read(false, true, c -> c.phonePerformanceHints));
        reads.put("list_decoder_cpu_warmup", new Read("off", "strong", c -> c.decoderCpuWarmup));
        reads.put("checkbox_fractional_vsync", new Read(true, false, c -> c.fractionalVsync));
        reads.put("checkbox_phase_lock", new Read(true, false, c -> c.phaseLock));
        reads.put("checkbox_vulkan_render", new Read(false, true, c -> c.vulkanRender));
        reads.put("list_direct_to_screen", new Read("on", "off", c -> c.directToScreen));
        reads.put("checkbox_unlock_fps", new Read(false, true, c -> c.unlockFps));
        reads.put("checkbox_client_roaming", new Read(true, false, c -> c.clientRoaming));
        reads.put("checkbox_roaming_metered", new Read(false, true, c -> c.roamingMetered));
        reads.put("jumbo_frames", new Read(false, true, c -> c.jumboFrames));
        reads.put("checkbox_wifi_keepawake", new Read(false, true, c -> c.wifiKeepAwake));
        reads.put("checkbox_internet_play", new Read(true, false, c -> c.internetPlay));
        reads.put("checkbox_wake_on_lan", new Read(true, false, c -> c.wakeOnLan));
        reads.put("checkbox_frame_warp", new Read(false, true, c -> c.frameWarp));
        reads.put("checkbox_motion_cover", new Read(false, true, c -> c.motionCover));
        reads.put("list_frame_generation", new Read("off", "chip", c -> c.frameGeneration.value));
        return reads;
    }

    private static void put(SharedPreferences.Editor editor, String key, Object value) {
        if (value instanceof Boolean) editor.putBoolean(key, (Boolean) value);
        else if (value instanceof Integer) editor.putInt(key, (Integer) value);
        else editor.putString(key, (String) value);
    }

    @Test
    public void everyStoredSettingIsReadByTheStreamConfiguration() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        prefs().edit().putBoolean("checkbox_usb_dualsense", true).commit();
        Set<String> read = new HashSet<>();
        SharedPreferences backing = prefs();
        SharedPreferences recording = (SharedPreferences) java.lang.reflect.Proxy.newProxyInstance(
                getClass().getClassLoader(), new Class<?>[] {SharedPreferences.class}, (proxy, method, args) -> {
                    if (method.getName().startsWith("get") && args != null && args.length > 0 && args[0] instanceof String) {
                        read.add((String) args[0]);
                    }
                    if (method.getName().equals("getAll") && (args == null || args.length == 0)) {
                        Map<String, Object> all = new HashMap<String, Object>(backing.getAll()) {
                            @Override public Object get(Object key) {
                                if (key instanceof String) read.add((String) key);
                                return super.get(key);
                            }
                        };
                        return all;
                    }
                    return method.invoke(backing, args);
                });
        android.content.ContextWrapper context = new android.content.ContextWrapper(app) {
            @Override public SharedPreferences getSharedPreferences(String name, int mode) {
                return name.equals(app.getPackageName() + "_preferences") ? recording : super.getSharedPreferences(name, mode);
            }
        };
        PreferenceConfiguration.readPreferences(context);

        Map<String, String> rows = keysInXml();
        assertEquals("Preference", rows.get("plugins"));
        Set<String> stored = new HashSet<>(rows.keySet());
        stored.removeAll(ACTIONS);
        stored.removeAll(READ_ELSEWHERE);
        Set<String> unread = new HashSet<>(stored);
        unread.removeAll(read);
        assertTrue("Stored settings PreferenceConfiguration no longer reads: " + unread, unread.isEmpty());
        Set<String> checked = new HashSet<>(reads().keySet());
        checked.add(PreferenceConfiguration.AUDIO_CONFIG_PREF_STRING);
        checked.removeAll(WRITTEN_BY_PICKERS);
        assertEquals("Each stored setting needs a value check below", stored, checked);
    }

    @Test
    public void everyStoredSettingStillReachesTheStreamConfiguration() {
        Application app = RuntimeEnvironment.getApplication();
        Map<String, Read> reads = reads();

        PreferenceConfiguration.readPreferences(app);
        prefs().edit().putBoolean(PreferenceConfiguration.RESOLUTION_FOLLOWS_SCREEN_PREF_STRING, false)
                .putBoolean(PreferenceConfiguration.BITRATE_USER_SET_PREF_STRING, true)
                .putBoolean("checkbox_usb_dualsense", true)
                .putBoolean("checkbox_reduce_refresh_rate", true).commit();
        for (Map.Entry<String, Read> entry : reads.entrySet()) {
            String key = entry.getKey();
            Read read = entry.getValue();
            SharedPreferences.Editor editor = prefs().edit();
            put(editor, key, read.a);
            editor.commit();
            Object first = read.field.apply(PreferenceConfiguration.readPreferences(app));
            editor = prefs().edit();
            put(editor, key, read.b);
            editor.commit();
            Object second = read.field.apply(PreferenceConfiguration.readPreferences(app));
            assertNotEquals(key + " is no longer read", first, second);
            if (!"checkbox_usb_dualsense".equals(key)) {
                editor = prefs().edit();
                put(editor, key, read.a);
                editor.commit();
            } else {
                prefs().edit().putBoolean(key, true).commit();
            }
        }
    }

    @Test
    public void trackpadSensitivityDefaultsToNormalKeepsItsSignAndStaysInRange() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(app);
        assertEquals(100, config.trackpadSensitivityX);
        assertEquals(100, config.trackpadSensitivityY);

        prefs().edit().putInt("seekbar_trackpad_sensitivity_x", -100).putInt("seekbar_trackpad_sensitivity_y", 150).commit();
        config = PreferenceConfiguration.readPreferences(app);
        assertEquals(-100, config.trackpadSensitivityX);
        assertEquals(150, config.trackpadSensitivityY);

        prefs().edit().putInt("seekbar_trackpad_sensitivity_x", -900).putInt("seekbar_trackpad_sensitivity_y", 900).commit();
        config = PreferenceConfiguration.readPreferences(app);
        assertEquals(-200, config.trackpadSensitivityX);
        assertEquals(200, config.trackpadSensitivityY);
    }

    @Test
    public void orientationIsAutomaticUntilChosen() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(com.limelight.ui.StreamOrientation.AUTO, PreferenceConfiguration.readPreferences(app).streamOrientation);
        prefs().edit().putString("stream_orientation", "portrait").commit();
        assertEquals(com.limelight.ui.StreamOrientation.PORTRAIT, PreferenceConfiguration.readPreferences(app).streamOrientation);
        prefs().edit().putString("stream_orientation", "upside_down").commit();
        assertEquals(com.limelight.ui.StreamOrientation.AUTO, PreferenceConfiguration.readPreferences(app).streamOrientation);
    }

    @Test
    public void pcKeyboardPickerListsFrenchAfterGerman() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(Arrays.asList("auto", "us", "de", "fr"),
                Arrays.asList(app.getResources().getStringArray(R.array.pc_keyboard_layout_values)));
        String[] names = app.getResources().getStringArray(R.array.pc_keyboard_layout_names);
        assertEquals(4, names.length);
        assertEquals(app.getString(R.string.pc_keyboard_layout_us), names[1]);
        assertEquals(app.getString(R.string.pc_keyboard_layout_de), names[2]);
        assertEquals(app.getString(R.string.pc_keyboard_layout_fr), names[3]);
    }

    @Test
    public void profileStoreKeysKeepTheirNames() {
        assertEquals("StreamProfiles", StreamProfiles.PREFERENCES);
        assertEquals(Arrays.asList("order", "next_id", "name.", "values.", "active", "auto", "rule.mobile",
                "rule.home_wifi", "rule.wifi", "home_wifi", "screen.", "screen_name.", "rule.external"),
                Arrays.asList(StreamProfiles.ORDER, StreamProfiles.NEXT_ID,
                StreamProfiles.NAME, StreamProfiles.VALUES, StreamProfiles.ACTIVE, StreamProfiles.AUTO,
                StreamProfiles.RULE_MOBILE, StreamProfiles.RULE_HOME_WIFI, StreamProfiles.RULE_WIFI,
                StreamProfiles.HOME_WIFI, StreamProfiles.SCREEN, StreamProfiles.SCREEN_NAME, StreamProfiles.EXTERNAL));
        assertEquals("list_mobile_bitrate_kbps", PreferenceConfiguration.MOBILE_BITRATE_PREF_STRING);
        assertEquals("pc1/uuid:game", AppStreamSettings.lookupKey("pc1", "game", 3));
        assertEquals("pc1/id:3", AppStreamSettings.lookupKey("pc1", null, 3));
    }

    @Test
    public void steamHapticsTargetDefaultsToControllerAndNormalizesUnknownValues() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals("controller", PreferenceConfiguration.readPreferences(app).steamHapticsTarget);
        for (String value : new String[] {"controller", "device", "both"}) {
            prefs().edit().putString(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING, value).commit();
            assertEquals(value, PreferenceConfiguration.readPreferences(app).steamHapticsTarget);
        }
        prefs().edit().putString(PreferenceConfiguration.STEAM_HAPTICS_TARGET_PREF_STRING, "bogus").commit();
        assertEquals("controller", PreferenceConfiguration.readPreferences(app).steamHapticsTarget);
    }

    @Test
    public void emulatedControllerDefaultsToAutoAndNormalizesAliasesAndUnknownValues() {
        Application app = RuntimeEnvironment.getApplication();
        String[] values = app.getResources().getStringArray(R.array.emulated_controller_values);
        String[] names = app.getResources().getStringArray(R.array.emulated_controller_names);
        assertArrayEquals(EmulatedControllerPolicy.ALL_VALUES, values);
        assertEquals(values.length, names.length);
        assertEquals("auto", PreferenceConfiguration.readPreferences(app).emulatedController);
        for (String value : values) {
            prefs().edit().putString(PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING, value).commit();
            assertEquals(value, PreferenceConfiguration.readPreferences(app).emulatedController);
        }
        prefs().edit().putString(PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING, "vhf_steam").commit();
        assertEquals("steam", PreferenceConfiguration.readPreferences(app).emulatedController);
        prefs().edit().putString(PreferenceConfiguration.EMULATED_CONTROLLER_PREF_STRING, "bogus").commit();
        assertEquals("auto", PreferenceConfiguration.readPreferences(app).emulatedController);
    }

    @Test
    public void disabledWakeOnLanPreventsSendingPackets() {
        Application app = RuntimeEnvironment.getApplication();
        assertTrue(com.limelight.nvstream.wol.WakeOnLanSender.isEnabled(app));

        prefs().edit().putBoolean(PreferenceConfiguration.WAKE_ON_LAN_PREF_STRING, false).commit();
        assertFalse(com.limelight.nvstream.wol.WakeOnLanSender.isEnabled(app));

        com.limelight.nvstream.http.ComputerDetails pc = new com.limelight.nvstream.http.ComputerDetails();
        pc.uuid = "pc";
        pc.macAddress = "02:3c:5a:b7:2d:6e";
        pc.localAddress = new com.limelight.nvstream.http.ComputerDetails.AddressTuple("192.168.6.20", 47989);
        assertThrows(com.limelight.nvstream.wol.WakeOnLanSender.DisabledException.class,
                () -> com.limelight.nvstream.wol.WakeOnLanSender.sendWolPacket(app, pc));
    }
}
