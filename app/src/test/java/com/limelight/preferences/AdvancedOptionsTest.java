package com.limelight.preferences;

import android.app.Application;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.preference.ListPreference;
import android.preference.Preference;
import android.preference.PreferenceGroup;
import android.preference.PreferenceManager;
import android.preference.PreferenceScreen;
import android.preference.SwitchPreference;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.binding.video.PyroWaveDecoderRenderer;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import org.junit.After;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.Implementation;
import org.robolectric.annotation.Implements;
import org.robolectric.shadows.ShadowDialog;

import static com.limelight.preferences.SettingsStructureTest.open;
import static com.limelight.preferences.SettingsStructureTest.resultGroup;
import static com.limelight.preferences.SettingsStructureTest.search;
import static com.limelight.preferences.SettingsStructureTest.settle;
import static com.limelight.preferences.SettingsStructureTest.shown;
import static org.junit.Assert.*;

@RunWith(org.robolectric.RobolectricTestRunner.class)
@Config(sdk = 34, qualifiers = "en", application = Application.class,
        shadows = com.limelight.PcViewLifecycleTest.NoNativeMoonBridge.class,
        instrumentedPackages = {"com.limelight.nvstream.jni", "com.limelight.binding.video"})
public class AdvancedOptionsTest {
    private static final String LEGACY_UNLOCK = "developer_options";
    /** The controls Advanced shows with its More row open. */
    private static final String[] ADVANCED_CONTROLS = {
            "video_format", "sharp_color", "checkbox_phone_performance_hints", "checkbox_vulkan_render",
            "list_direct_to_screen", "list_low_latency_release_mode", "custom_decoder_flags"
    };

    private static SharedPreferences prefs() {
        return PreferenceManager.getDefaultSharedPreferences(RuntimeEnvironment.getApplication());
    }

    @After
    public void clear() {
        prefs().edit().clear().commit();
    }

    /** Advanced and Debug sit behind More settings: these tests read their rows, as for a user who chose it. */
    @org.junit.Before
    public void openMoreSettings() {
        StreamSettings.rememberRail(org.robolectric.RuntimeEnvironment.getApplication(), true);
    }

    private static PreferenceScreen root(StreamSettings screen) {
        screen.showSection(null);
        settle(screen);
        return ((StreamSettings.RootFragment) shown(screen)).getPreferenceScreen();
    }

    private static void assertAdvancedControls(StreamSettings screen) {
        PreferenceScreen advanced = open(screen, "advanced").getPreferenceScreen();
        assertNull(advanced.findPreference(LEGACY_UNLOCK));
        for (String key : ADVANCED_CONTROLS) assertNotNull(key, advanced.findPreference(key));
    }

    @Test
    public void advancedIsAvailableWithoutAnUnlockAndAboutDoesNotUnlockAnything() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertNotNull(root(screen).findPreference("advanced"));
            assertNull(root(screen).findPreference("developer"));
            assertAdvancedControls(screen);
            assertFalse(prefs().contains(LEGACY_UNLOCK));

            Preference about = open(screen, "app").findPreference("about_app");
            about.getOnPreferenceClickListener().onPreferenceClick(about);
            AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
            TextView version = dialog.findViewById(android.R.id.message);
            assertTrue(version.getText().toString().contains(com.limelight.BuildConfig.VERSION_NAME));
            for (int tap = 0; tap < 8; tap++) assertFalse(version.performClick());
            dialog.dismiss();

            assertFalse(prefs().contains(LEGACY_UNLOCK));
            assertNull(root(screen).findPreference("developer"));
            assertAdvancedControls(screen);
        }
    }

    @Test
    public void aLegacyUnlockValueDoesNotHideControlsOrRestoreASeparateSection() {
        for (boolean legacy : new boolean[] {false, true}) {
            prefs().edit().putBoolean(LEGACY_UNLOCK, legacy).commit();
            try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
                StreamSettings screen = controller.get();
                assertNull(root(screen).findPreference("developer"));
                assertAdvancedControls(screen);
                assertEquals(legacy, prefs().getBoolean(LEGACY_UNLOCK, !legacy));
            }
        }
    }

    @Test
    public void decoderWarmupStartsOffAndIsIndependentOfPerformanceHints() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            ListPreference warmup = (ListPreference) open(screen, "advanced").findPreference("list_decoder_cpu_warmup");
            assertNotNull(warmup);
            assertArrayEquals(new String[]{"off", "light", "balanced", "strong", "sustained"}, warmup.getEntryValues());
            assertEquals(warmup.getEntryValues().length, warmup.getEntries().length);
            assertEquals("off", PreferenceConfiguration.readPreferences(screen).decoderCpuWarmup);
            prefs().edit().putBoolean("checkbox_phone_performance_hints", false).commit();
            warmup.setValue("light");
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(screen);
            assertEquals("light", config.decoderCpuWarmup);
            assertFalse(config.phonePerformanceHints);
            warmup.setValue("sustained");
            assertEquals("sustained", PreferenceConfiguration.readPreferences(screen).decoderCpuWarmup);
        }
    }

    @Test
    public void av1LowLatencyFlagsShowNextToHevcsOnlyWithAnAv1Decoder() {
        prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            StreamSettings.SettingsFragment advanced = open(screen, "advanced");
            // The fragment finds hidden rows too; the screen has only those that show.
            assertNull(advanced.getPreferenceScreen().findPreference("list_av1_low_latency_mode"));
            screen.hasAv1Decoder = true;
            assertTrue(StreamSettingsRowBindings.showKnownPcRows(advanced));
            advanced.placeRows();
            ListPreference av1 = (ListPreference) advanced.getPreferenceScreen().findPreference("list_av1_low_latency_mode");
            ListPreference hevc = (ListPreference) advanced.findPreference("list_hevc_low_latency_mode");
            assertNotNull(av1);
            assertArrayEquals(hevc.getEntryValues(), av1.getEntryValues());
            av1.setValue("off");
            assertEquals(PreferenceConfiguration.AV1_LOW_LATENCY_OFF, PreferenceConfiguration.readPreferences(screen).av1LowLatencyMode);
        }
    }

    /** Android before 10 has neither the renderer nor the hints: their rows are not shown, nor found by search. */
    @Test
    @Config(sdk = 28)
    public void rowsThisAndroidCanNeverUseAreLeftOut() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings.SettingsFragment advanced = open(controller.get(), "advanced");
            for (String key : new String[] {"checkbox_phone_performance_hints", "checkbox_vulkan_render",
                    "list_direct_to_screen"}) {
                assertNull(key, advanced.getPreferenceScreen().findPreference(key));
                assertNull(key, search(controller.get(), "Vulkan").getPreferenceScreen().findPreference(key));
            }
        }
    }

    @Test
    @Config(sdk = 28)
    public void warmupIsHiddenWithoutThermalStatusSupport() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertNull(open(controller.get(), "advanced").findPreference("list_decoder_cpu_warmup"));
        }
    }

    @Test
    @SuppressWarnings("deprecation")
    public void hdrWindowColorModeShowsOnApi34Hdr10DisplayOnly() {
        android.view.Display display = RuntimeEnvironment.getApplication()
                .getSystemService(android.view.WindowManager.class).getDefaultDisplay();
        // Non-HDR display hides it even if HDR preference is enabled.
        prefs().edit().putBoolean("checkbox_enable_hdr", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertNull(open(controller.get(), "advanced").getPreferenceScreen()
                    .findPreference("checkbox_hdr_window_color_mode"));
        }
        // HDR10 display on API 34 hides it while HDR is off, and shows it while HDR is on.
        org.robolectric.Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1600, 800, 0.005f,
                android.view.Display.HdrCapabilities.HDR_TYPE_HDR10);
        prefs().edit().putBoolean("checkbox_enable_hdr", false).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertNull(open(controller.get(), "advanced").getPreferenceScreen()
                    .findPreference("checkbox_hdr_window_color_mode"));
        }
        prefs().edit().putBoolean("checkbox_enable_hdr", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            Preference row = open(controller.get(), "advanced").getPreferenceScreen()
                    .findPreference("checkbox_hdr_window_color_mode");
            assertNotNull(row);
            assertTrue(row.getTitle().toString().contains("HDR"));
        }
    }

    @Test
    @Config(sdk = 33)
    @SuppressWarnings("deprecation")
    public void hdrWindowColorModeIsHiddenBelowApi34EvenWithHdr10Display() {
        android.view.Display display = RuntimeEnvironment.getApplication()
                .getSystemService(android.view.WindowManager.class).getDefaultDisplay();
        org.robolectric.Shadows.shadowOf(display).setDisplayHdrCapabilities(display.getDisplayId(), 1600, 800, 0.005f,
                android.view.Display.HdrCapabilities.HDR_TYPE_HDR10);
        prefs().edit().putBoolean("checkbox_enable_hdr", true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            assertNull(open(controller.get(), "advanced").getPreferenceScreen()
                    .findPreference("checkbox_hdr_window_color_mode"));
        }
    }

    @Test
    public void anOldSectionLinkOpensAdvancedAndSurvivesRecreation() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertNotNull(open(screen, "developer").findPreference("checkbox_vulkan_render"));
            assertEquals(screen.getString(R.string.settings_section_advanced),
                    screen.getTitle().toString());
            controller.recreate();
            screen = controller.get();
            settle(screen);
            assertEquals(screen.getString(R.string.settings_section_advanced),
                    screen.getTitle().toString());
            assertNotNull(((StreamSettings.SettingsFragment) shown(screen)).findPreference("checkbox_phone_performance_hints"));
        }
    }

    @Test
    public void restoringAnOldSectionAndFragmentShowsOnlyAdvanced() {
        Bundle saved = new Bundle();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            // Recreate the fragment arguments and activity state written before the section moved.
            screen.getFragmentManager().beginTransaction().replace(R.id.stream_settings,
                    StreamSettings.SettingsFragment.forSection("developer")).commit();
            settle(screen);
            controller.saveInstanceState(saved);
            saved.putString("section", "developer");
        }
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup(saved)) {
            StreamSettings screen = controller.get();
            settle(screen);
            assertEquals(screen.getString(R.string.settings_section_advanced),
                    screen.getTitle().toString());
            StreamSettings.SettingsFragment restored = (StreamSettings.SettingsFragment) shown(screen);
            PreferenceScreen advanced = restored.getPreferenceScreen();
            Preference more = advanced.findPreference("more_advanced");
            assertNotNull("Advanced ends on its More row", more);
            more.getOnPreferenceClickListener().onPreferenceClick(more);
            settle(screen);
            for (String key : ADVANCED_CONTROLS) assertNotNull(key, advanced.findPreference(key));
            assertNull(advanced.findPreference("list_resolution"));
            assertNull(advanced.findPreference("performance_overlay_mode"));
            assertNull(advanced.findPreference(LEGACY_UNLOCK));
        }
    }

    @Test
    public void advancedContainsTheControlsAndSearchRoutesThere() {
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertAdvancedControls(screen);
            assertNull(open(screen, "advanced").getPreferenceScreen().findPreference("performance_overlay_mode"));
            for (String section : new String[] {"video", "display", "input", "audio", "streaming", "app"}) {
                PreferenceScreen other = open(screen, section).getPreferenceScreen();
                for (String key : ADVANCED_CONTROLS) assertNull(section + ": " + key, other.findPreference(key));
            }
            // Vulkan rendering sits in Compatibility behind More Advanced settings, so its result names both.
            assertEquals(screen.getString(R.string.settings_section_advanced) + " · "
                            + screen.getString(R.string.settings_category_compatibility),
                    resultGroup(search(screen, "Vulkan"), "checkbox_vulkan_render").toString());
        }
    }

    // Settings whose default is right for nearly everyone sit together in Debug, the last section.
    private static final List<String> DEBUG_MAIN = Arrays.asList("list_fec_choice");
    private static final List<String> DEBUG_CONTROLS = Arrays.asList(
            "list_fec_choice",
            // Diagnostics, last, as on desktop.
            "checkbox_show_gyro_diagnostics", "latency_benchmark", "export_latency_csv");

    @Test
    public void debugIsTheLastSectionAndSearchStillFindsItsSettings() {
        // Listed on request (SettingsHideTest covers the switch).
        prefs().edit().putBoolean(SettingRules.SHOW_DEBUG, true).commit();
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            List<String> sections = new ArrayList<>(StreamSettings.SECTIONS.keySet());
            assertEquals("debug", sections.get(sections.size() - 1));
            assertEquals("Debug", screen.getString(StreamSettings.sectionTitle("debug")));
            // The overview says what each holds now that input settings left Advanced.
            assertEquals("Troubleshooting and diagnostics", root(screen).findPreference("debug").getSummary().toString());
            assertEquals("Video codec, decoding and compatibility", root(screen).findPreference("advanced").getSummary().toString());
            PreferenceScreen debugRows = open(screen, "debug").getPreferenceScreen();
            assertEquals(DEBUG_MAIN, SettingsStructureTest.keys((PreferenceGroup) debugRows.findPreference("category_debug")));
            assertNull(debugRows.findPreference("category_debug_pyrowave"));
            assertNull(debugRows.findPreference("category_debug_decoder"));
            assertEquals(DEBUG_MAIN, StreamSettings.mainKeys(screen, "debug"));
            for (String key : DEBUG_CONTROLS) {
                assertEquals(key, !DEBUG_MAIN.contains(key), StreamSettings.foldsInSection(screen, "debug", key));
            }
            for (String section : sections) {
                if (section.equals("debug")) continue;
                PreferenceScreen other = open(screen, section).getPreferenceScreen();
                for (String key : DEBUG_CONTROLS) assertNull(section + ": " + key, other.findPreference(key));
            }
            for (String key : DEBUG_CONTROLS) assertEquals(key, "debug", StreamSettings.sectionOfKey(screen, key));
            assertEquals("Debug", resultGroup(search(screen, "Error correction"), "list_fec_choice").toString());
            assertEquals("Debug · " + screen.getString(R.string.settings_category_diagnostics),
                    resultGroup(search(screen, "Gyro"), "checkbox_show_gyro_diagnostics").toString());
        }
    }

    @Test
    public void debugIsAlwaysAnOverlayChoiceOfTheOverlayPicker() {
        assertEquals(Arrays.asList("micro", "compact", "statistics", "debug"), Arrays.asList(OverlayChoice.MODES));
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            Preference overlay = open(screen, "streaming").getPreferenceScreen().findPreference("checkbox_enable_perf_overlay");
            assertEquals(screen.getString(R.string.overlay_off), overlay.getSummary().toString());
            prefs().edit().putBoolean("checkbox_enable_perf_overlay", true).putString("performance_overlay_mode", "debug").commit();
            overlay = open(screen, "streaming").getPreferenceScreen().findPreference("checkbox_enable_perf_overlay");
            assertEquals(screen.getString(R.string.overlay_debug), overlay.getSummary().toString());
        }
    }

    @Test
    public void movingTheControlsKeepsAllExistingValues() {
        Map<String, Boolean> choices = new LinkedHashMap<>();
        choices.put("checkbox_phone_performance_hints", false);
        choices.put("checkbox_vulkan_render", true);
        for (boolean legacy : new boolean[] {false, true}) {
            SharedPreferences.Editor editor = prefs().edit().putBoolean(LEGACY_UNLOCK, legacy)
                    .putBoolean("checkbox_unlock_fps", true)
                    // Do not rerun the older migration that enables the latency switches.
                    .putInt(PreferenceConfiguration.PREFS_VERSION_PREF_STRING, PreferenceConfiguration.PROFILE_NATIVE_VERSION)
                    .putString("performance_overlay_mode", "debug")
                    .putString("list_fec_choice", "20");
            for (Map.Entry<String, Boolean> entry : choices.entrySet()) editor.putBoolean(entry.getKey(), entry.getValue());
            editor.commit();
            try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
                StreamSettings screen = controller.get();
                for (String section : new String[] {"advanced", "developer"}) {
                    PreferenceScreen advanced = open(screen, section).getPreferenceScreen();
                    for (Map.Entry<String, Boolean> entry : choices.entrySet()) {
                        assertEquals(entry.getKey(), entry.getValue(),
                                ((SwitchPreference) advanced.findPreference(entry.getKey())).isChecked());
                        assertEquals(entry.getKey(), entry.getValue(), prefs().getBoolean(entry.getKey(), !entry.getValue()));
                    }
                }
                PreferenceScreen debug = open(screen, "debug").getPreferenceScreen();
                assertEquals("20", ((ListPreference) debug.findPreference("list_fec_choice")).getValue());
                PreferenceConfiguration config = PreferenceConfiguration.readPreferences(screen);
                assertFalse(config.phonePerformanceHints);
                assertTrue(config.vulkanRender);
                assertTrue(config.unlockFps);
                assertEquals("debug", prefs().getString("performance_overlay_mode", null));
            }
        }
    }

    @Test
    public void resettingSettingsLeavesAdvancedAndDebugAvailable() {
        prefs().edit().putBoolean(LEGACY_UNLOCK, true).putString("performance_overlay_mode", "debug")
                .putBoolean("checkbox_enable_perf_overlay", true)
                .putString(com.limelight.ui.AppTheme.THEME, com.limelight.ui.AppTheme.THEME_OLED_BLACK).putBoolean("checkbox_unlock_fps", true)
                .putString(com.limelight.binding.input.touch.TouchMode.PREF, "native")
                .putBoolean(com.limelight.binding.input.touch.TouchMode.NATIVE_TOUCH_PREF, true)
                .putString(com.limelight.ui.VideoScaling.PREF, "fill")
                .putBoolean(com.limelight.ui.VideoScaling.STRETCH_PREF, true)
                .putBoolean(com.limelight.binding.input.touch.TouchMode.TRACKPAD_PREF, false).commit();
        StreamSettings.resetAllSettings(RuntimeEnvironment.getApplication());
        // The pickers' own keys have no row in the XML; a reset must still clear them.
        assertFalse(prefs().contains(com.limelight.binding.input.touch.TouchMode.PREF));
        assertFalse(prefs().contains(com.limelight.ui.VideoScaling.PREF));
        // Nor do the switches older versions read, which would otherwise bring the old mode back.
        assertFalse(prefs().contains(com.limelight.binding.input.touch.TouchMode.TRACKPAD_PREF));
        assertFalse(prefs().contains(com.limelight.binding.input.touch.TouchMode.NATIVE_TOUCH_PREF));
        assertFalse(prefs().contains(com.limelight.ui.VideoScaling.STRETCH_PREF));
        assertFalse(prefs().contains("performance_overlay_mode"));
        assertFalse(prefs().contains(com.limelight.ui.AppTheme.THEME));
        assertFalse(prefs().getBoolean("checkbox_unlock_fps", false));
        assertFalse(PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).unlockFps);
        assertEquals(com.limelight.ui.VideoScaling.FIT,
                PreferenceConfiguration.readPreferences(RuntimeEnvironment.getApplication()).videoScaling);
        try (ActivityController<StreamSettings> controller = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = controller.get();
            assertNull(root(screen).findPreference("developer"));
            assertAdvancedControls(screen);
            Preference overlay = open(screen, "streaming").getPreferenceScreen().findPreference("checkbox_enable_perf_overlay");
            assertEquals(screen.getString(R.string.overlay_off), overlay.getSummary().toString());
            assertEquals(0, OverlayChoice.read(prefs()));
        }
    }
}
