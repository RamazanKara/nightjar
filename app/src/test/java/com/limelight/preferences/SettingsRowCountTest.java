package com.limelight.preferences;

import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.LinkedHashSet;
import java.util.Set;
import java.util.TreeSet;

import static com.limelight.preferences.SettingsStructureTest.keys;
import static com.limelight.preferences.SettingsStructureTest.open;
import static org.robolectric.Shadows.shadowOf;

/**
 * Which rows Settings shows at the defaults with every More row open, per section the list of sections shows:
 * compared against the exact sorted set {@link #DEFAULT_ROWS} so any accidental extra or dropped row fails
 * immediately while an intentional row adds one line without integer-counter merge conflicts. A touch-screen
 * device with nothing attached that does not fold, on a chip Chipset tuning does not tune. Set NIGHTJAR_ROW_COUNTS
 * to print them by section.
 */
@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 28, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = "com.limelight.nvstream.jni")
public class SettingsRowCountTest {
    private static Context context() {
        return RuntimeEnvironment.getApplication();
    }

    @After
    public void clear() {
        PreferenceManager.getDefaultSharedPreferences(context()).edit().clear().commit();
        context().getSharedPreferences("SettingsScreenState", Context.MODE_PRIVATE).edit().clear().commit();
    }

    /** Exact sorted set of unique preference keys shown at defaults (shared quick controls counted once). */
    static final Set<String> DEFAULT_ROWS = Collections.unmodifiableSet(new TreeSet<>(Arrays.asList(
            "about_app",
            "adaptive_quality_min_fps",
            "adaptive_quality_min_resolution",
            "adaptive_quality_mode",
            "analog_scrolling",
            "audio_output_device",
            "back_button",
            "backup_and_sync",
            "check_updates_now",
            "checkbox_absolute_mouse_mode",
            "checkbox_audio_haptics",
            "checkbox_auto_quick_suspend",
            "checkbox_auto_reconnect",
            "checkbox_beta_releases",
            "checkbox_capture_system_keys",
            "checkbox_check_updates",
            "checkbox_client_roaming",
            "checkbox_clipboard_sync",
            "checkbox_darken_second_screen",
            "checkbox_disable_warnings",
            "checkbox_dual_screen",
            "checkbox_enable_audiofx",
            "checkbox_enable_mic",
            "checkbox_enable_perf_overlay",
            "checkbox_enable_sdr_10bit",
            "checkbox_finger_tap_on_cancel",
            "checkbox_flip_face_buttons",
            "checkbox_floating_menu_button",
            "checkbox_frame_warp",
            "checkbox_full_range",
            "checkbox_gamepad_touchpad_as_mouse",
            "checkbox_games_outside",
            "checkbox_high_contrast",
            "checkbox_home_artwork",
            "checkbox_host_audio",
            "checkbox_input_only_any_host",
            "checkbox_internet_play",
            "checkbox_keyboard_follows_text_fields",
            "checkbox_motion_cover",
            "checkbox_mouse_emulation",
            "checkbox_mouse_emulation_fixed_step",
            "checkbox_multi_touch_finger_taps",
            "checkbox_mute_on_focus_loss",
            "checkbox_pc_keyboard_function_keys",
            "checkbox_pc_keyboard_navigation_keys",
            "checkbox_pc_keyboard_number_row",
            "checkbox_pinch_to_zoom",
            "checkbox_quick_resume",
            "checkbox_reduce_refresh_rate",
            "checkbox_report_device_battery",
            "checkbox_show_debug_settings",
            "checkbox_show_onscreen_controls",
            "checkbox_small_icon_mode",
            "checkbox_spatial_sound",
            "checkbox_thermal_protection",
            "checkbox_ui_sounds",
            "checkbox_vibrate_fallback",
            "checkbox_wake_on_lan",
            "checkbox_waveform_rumble_fallback",
            "checkbox_wifi_keepawake",
            "color_lut",
            "control_center_favorites",
            "controller_button_combos",
            "controller_button_mapping",
            "controller_shortcut_combos",
            "controller_shortcuts_help",
            "controller_stick_calibration",
            "controller_test",
            "controllers",
            "custom_decoder_flags",
            "frame_pacing",
            "gamepad_radial_wheel",
            "gyro_mapping_profiles",
            "hdr_calibration",
            "help",
            "host_display_location",
            "keyboard_shortcuts_editor",
            "list_audio_config",
            "list_control_center_scale",
            "list_during_calls",
            "list_emulated_controller",
            "list_four_finger_tap",
            "list_fps",
            "list_frame_generation",
            "list_gamepad_menu_combo",
            "list_gamepad_quit_combo",
            "list_guide_menu_hold",
            "list_languages",
            "list_low_latency_release_mode",
            "list_mic_input_device",
            "list_network_grace",
            "list_open_on_start",
            "list_pc_keyboard_layout",
            "list_reduce_motion",
            "list_resolution",
            "list_rumble_feel",
            "list_sound_buffer",
            "list_steam_haptics_target",
            "list_stream_menu_button_lb",
            "list_stream_menu_button_rb",
            "list_stream_menu_button_x",
            "list_stream_menu_button_y",
            "list_three_finger_tap",
            "list_trackpad_acceleration_curve",
            "list_trackpad_area",
            "list_trackpad_momentum_glide",
            "list_ui_mode",
            "list_ui_scale",
            "list_virtual_display_dpi",
            "list_work_shortcut_mode",
            "picture_position",
            "pin_lock",
            "report_problem",
            "reset_all",
            "screen_timeout_minutes",
            "seekbar_bitrate_kbps",
            "seekbar_deadzone",
            "seekbar_local_cursor_speed",
            "seekbar_mouse_emulation_sensitivity",
            "seekbar_pc_keyboard_opacity",
            "seekbar_pc_keyboard_size",
            "seekbar_stick_outer_deadzone",
            "seekbar_trackpad_scroll_speed",
            "seekbar_trackpad_speed",
            "seekbar_trigger_deadzone",
            "sharp_color",
            "simple_back_to_recommended",
            "simple_picture",
            "simple_screen",
            "simple_smoothness",
            "stream_hotkeys",
            "stream_orientation",
            "stream_tips",
            "theme",
            "touch_mode",
            "upscaling_mode",
            "video_alignment",
            "video_format",
            "video_scaling"
    )));

    @Test
    @Config(qualifiers = "en-television")
    public void tvShowsWakeRelayOnlyInTheGitHubBuild() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen screen = open(controller.get(), "streaming").getPreferenceScreen();
            org.junit.Assert.assertEquals(com.limelight.BuildConfig.WAKE_RELAY_HOST,
                    screen.findPreference(SettingsCatalogGen.WAKE_RELAY_PREF_STRING) != null);
        }
    }

    /** Google Play updates its own copy: neither update switch shows there; headset alpha hides Beta releases. */
    @Test
    public void betaReleasesShowsOnlyWhereNightjarUpdatesItself() {
        for (String installer : new String[]{null, "com.android.vending"}) {
            context().getPackageManager().setInstallerPackageName(context().getPackageName(), installer);
            boolean shown = com.limelight.update.UpdateFlow.isAvailable(context());
            org.junit.Assert.assertEquals(installer == null && com.limelight.BuildConfig.GITHUB_UPDATES, shown);
            try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
                PreferenceScreen screen = open(controller.get(), "app").getPreferenceScreen();
                org.junit.Assert.assertEquals(
                        com.limelight.update.UpdatePrefs.AUTO_CHECK_PREF_STRING + " from " + installer,
                        shown,
                        screen.findPreference(com.limelight.update.UpdatePrefs.AUTO_CHECK_PREF_STRING) != null);
                boolean betaShown = shown && !com.limelight.update.UpdateFlow.isHeadsetAlphaBuild();
                org.junit.Assert.assertEquals(
                        com.limelight.update.UpdatePrefs.BETA_PREF_STRING + " from " + installer,
                        betaShown,
                        screen.findPreference(com.limelight.update.UpdatePrefs.BETA_PREF_STRING) != null);
            }
        }
        // Explicitly verify headset alpha hides the no-op Beta releases switch while keeping auto-check.
        context().getPackageManager().setInstallerPackageName(context().getPackageName(), null);
        com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(Boolean.TRUE);
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            PreferenceScreen screen = open(controller.get(), "app").getPreferenceScreen();
            org.junit.Assert.assertEquals(com.limelight.BuildConfig.GITHUB_UPDATES,
                    screen.findPreference(com.limelight.update.UpdatePrefs.AUTO_CHECK_PREF_STRING) != null);
            org.junit.Assert.assertNull("Headset alpha must hide the Beta releases switch",
                    screen.findPreference(com.limelight.update.UpdatePrefs.BETA_PREF_STRING));
        } finally {
            com.limelight.update.UpdateFlow.setHeadsetAlphaOverrideForTest(null);
        }
    }

    @Test
    public void rowCountsAtTheDefaults() {
        boolean print = System.getenv("NIGHTJAR_ROW_COUNTS") != null;
        shadowOf(context().getPackageManager()).setSystemFeature(PackageManager.FEATURE_TOUCHSCREEN, true);
        ActivityController<StreamSettings> built = Robolectric.buildActivity(StreamSettings.class);
        built.get().devices = SettingsHideTest.NOTHING_ATTACHED;
        try (ActivityController<StreamSettings> controller = built.setup()) {
            StreamSettings screen = controller.get();
            Set<String> unique = new LinkedHashSet<>();
            for (String section : StreamSettings.SECTIONS.keySet()) {
                if (!listed(screen, section)) {
                    if (print) System.out.println("ROWS " + section + " not listed");
                    continue;
                }
                StreamSettings.SettingsFragment fragment = open(screen, section);
                List<String> rows = new ArrayList<>();
                PreferenceScreen list = fragment.getPreferenceScreen();
                for (int i = 0; i < list.getPreferenceCount(); i++) {
                    for (String key : keys((PreferenceGroup) list.getPreference(i))) {
                        if (!key.startsWith(StreamSettings.MORE_PREFIX)) rows.add(key);
                    }
                }
                unique.addAll(rows);
                if (print) System.out.println("ROWS " + section + " " + rows.size() + " " + rows);
            }
            org.junit.Assert.assertFalse(unique.contains(SettingsCatalogGen.WAKE_RELAY_PREF_STRING));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.HUD_CUSTOMIZE));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.STEAMGRIDDB));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.IGDB_ID));
            org.junit.Assert.assertFalse(unique.contains(SettingRules.IGDB_SECRET));
            org.junit.Assert.assertTrue(unique.contains(PreferenceConfiguration.MIC_INPUT_DEVICE_PREF_STRING));
            Set<String> expected = new TreeSet<>(DEFAULT_ROWS);
            if (com.limelight.update.UpdateFlow.isHeadsetAlphaBuild()) {
                expected.remove(com.limelight.update.UpdatePrefs.BETA_PREF_STRING);
            }
            Set<String> actual = new TreeSet<>(unique);
            if (print) System.out.println("ROWS total " + actual.size());
            Set<String> unexpected = new TreeSet<>(actual);
            unexpected.removeAll(expected);
            Set<String> missing = new TreeSet<>(expected);
            missing.removeAll(actual);
            org.junit.Assert.assertEquals(
                    "rows shown at the defaults changed (unexpected=" + unexpected + ", missing=" + missing + ")",
                    expected, actual);
        }
    }

    /** Whether the list of sections shows it: Debug only on request. */
    private static boolean listed(StreamSettings screen, String section) {
        return !"debug".equals(section) || screen.debugListed();
    }
}
